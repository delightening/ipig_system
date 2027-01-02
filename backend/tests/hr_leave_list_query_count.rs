//! 請假清單的查詢次數不得隨列數增加（原本每張待審假單多查 3 到 5 次）。
//!
//! 計數方式：sqlx 每次查詢都發一個 `sqlx::query` 事件，用本執行緒的 subscriber 數。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use sqlx::PgPool;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use uuid::Uuid;

use erp_backend::constants::{ROLE_ADMIN_LEGACY, ROLE_DIRECTOR};
use erp_backend::middleware::CurrentUser;
use erp_backend::models::LeaveQuery;
use erp_backend::services::HrService;

#[path = "common/test_db.rs"]
mod test_db;

/// 整頁清單允許的查詢次數（計數、清單、4 次資格資料、姓名，共 7 次）。
const MAX_QUERIES: usize = 10;

struct CountQueries(Arc<AtomicUsize>);

impl<S: tracing::Subscriber> Layer<S> for CountQueries {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() == "sqlx::query" {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
}

async fn mk_user(pool: &PgPool, department: Option<Uuid>) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_active, department_id) \
         VALUES ($1, $2, 'x', $2, true, $3)",
    )
    .bind(id)
    .bind(format!("leave-count-{id}@example.com"))
    .bind(department)
    .execute(pool)
    .await
    .expect("insert user");
    id
}

#[tokio::test]
async fn pending_leave_page_uses_a_fixed_number_of_queries() {
    let pool = test_db::connect_disposable(1).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrate");

    let manager = mk_user(&pool, None).await;
    let department = Uuid::new_v4();
    sqlx::query("INSERT INTO departments (id, code, name, manager_id) VALUES ($1, $2, $2, $3)")
        .bind(department)
        .bind(format!("D{}", &department.simple().to_string()[..8]))
        .bind(manager)
        .execute(&pool)
        .await
        .expect("insert department");

    // 50 張：每張不同申請人，單位主管關與終審關各半
    let mut ids = Vec::new();
    for n in 0..50 {
        let applicant = mk_user(&pool, Some(department)).await;
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO leave_requests (id, user_id, leave_type, start_date, end_date, \
             total_days, reason, status, submitted_at) \
             VALUES ($1, $2, 'PERSONAL', '2026-03-02', '2026-03-02', 1, 'x', $3::leave_status, NOW())",
        )
        .bind(id)
        .bind(applicant)
        .bind(if n % 2 == 0 { "PENDING_L1" } else { "PENDING_DIRECTOR" })
        .execute(&pool)
        .await
        .expect("insert leave");
        ids.push(id);
    }

    let user = CurrentUser {
        id: manager,
        email: "m@example.com".into(),
        roles: vec![ROLE_ADMIN_LEGACY.into(), ROLE_DIRECTOR.into()],
        permissions: vec![],
        jti: String::new(),
        exp: 0,
        impersonated_by: None,
    };
    let query: LeaveQuery = serde_json::from_value(serde_json::json!({
        "pending_approval": true, "per_page": 50,
    }))
    .expect("query");

    let count = Arc::new(AtomicUsize::new(0));
    let guard = tracing::subscriber::set_default(
        tracing_subscriber::registry().with(CountQueries(count.clone())),
    );
    let page = HrService::list_leaves(&pool, &query, &user)
        .await
        .expect("list leaves");
    drop(guard);
    let used = count.load(Ordering::Relaxed);

    // 每張單獨判定的結果要與整頁一致
    let mut ours = 0;
    for row in page.data.iter().filter(|r| ids.contains(&r.id)) {
        ours += 1;
        let single =
            HrService::can_user_approve_leave(&pool, row.id, &row.status, row.user_id, &user)
                .await
                .expect("single check");
        assert_eq!(row.can_approve, single, "{}", row.status);
        assert!(row.can_approve, "{} 應可由這位使用者審核", row.status);
    }

    sqlx::query("DELETE FROM leave_requests WHERE id = ANY($1)")
        .bind(&ids)
        .execute(&pool)
        .await
        .expect("cleanup");

    assert_eq!(ours, 50, "50 張都要在第一頁");
    println!("一頁 50 張待審假單用了 {used} 次查詢");
    assert!(used > 0, "沒有數到任何查詢，計數方式失效");
    assert!(
        used <= MAX_QUERIES,
        "一頁用了 {used} 次查詢，上限 {MAX_QUERIES}"
    );
}
