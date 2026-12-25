//! 到期提醒：從未校正的設備、逾期稽查、訓練到期。
//!
//! 測試庫由所有整合測試共用，斷言一律只看本測試自己建立的使用者與資料。

mod common;

use chrono::{Days, NaiveDate};
use erp_backend::services::{NotificationService, QaPlanService};
use erp_backend::time::today_taiwan_naive;
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

async fn setup() -> PgPool {
    common::TestApp::spawn().await.db_pool.clone()
}

async fn seed_user(pool: &PgPool, name: &str, role: Option<&str>) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active)
           VALUES ($1, $2, 'x', $3, true, true)"#,
    )
    .bind(id)
    .bind(format!("due-{}@test.local", id.simple()))
    .bind(name)
    .execute(pool)
    .await
    .expect("insert user");
    if let Some(role) = role {
        let n = sqlx::query(
            "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = $2",
        )
        .bind(id)
        .bind(role)
        .execute(pool)
        .await
        .expect("assign role")
        .rows_affected();
        assert_eq!(n, 1, "角色 {role} 應存在");
    }
    id
}

/// 該使用者收到的某類通知內容，新到舊。
async fn contents(pool: &PgPool, user: Uuid, entity_type: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT content FROM notifications WHERE user_id = $1 AND related_entity_type = $2
         ORDER BY created_at DESC",
    )
    .bind(user)
    .bind(entity_type)
    .fetch_all(pool)
    .await
    .expect("fetch notifications")
}

/// 把既有提醒往前挪，模擬過了幾天。
async fn age_notifications(pool: &PgPool, user: Uuid, days: i32) {
    sqlx::query(
        "UPDATE notifications SET created_at = created_at - make_interval(days => $2)
         WHERE user_id = $1",
    )
    .bind(user)
    .bind(days)
    .execute(pool)
    .await
    .expect("age notifications");
}

// ── 設備 ─────────────────────────────────────────────────────

struct Eq<'a> {
    name: &'a str,
    status: &'a str,
    cal_type: Option<&'a str>,
    cal_cycle: Option<&'a str>,
    insp_cycle: Option<&'a str>,
}

async fn seed_equipment(pool: &PgPool, e: Eq<'_>) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO equipment (name, status, calibration_type, calibration_cycle, inspection_cycle)
           VALUES ($1, $2::equipment_status, $3::calibration_type,
                   $4::calibration_cycle, $5::calibration_cycle)
           RETURNING id"#,
    )
    .bind(e.name)
    .bind(e.status)
    .bind(e.cal_type)
    .bind(e.cal_cycle)
    .bind(e.insp_cycle)
    .fetch_one(pool)
    .await
    .expect("insert equipment")
}

async fn seed_calibration(pool: &PgPool, equipment: Uuid, cal_type: &str, due: NaiveDate) {
    sqlx::query(
        r#"INSERT INTO equipment_calibrations
               (equipment_id, calibration_type, calibrated_at, next_due_at)
           VALUES ($1, $2::calibration_type, $3, $4)"#,
    )
    .bind(equipment)
    .bind(cal_type)
    .bind(due - Days::new(365))
    .bind(due)
    .execute(pool)
    .await
    .expect("insert calibration");
}

#[tokio::test]
#[serial]
async fn never_calibrated_equipment_is_reported() {
    let pool = setup().await;
    // 內容只列前 10 筆，先清掉其他測試留下的設備，避免本測試的項目被截掉。
    sqlx::query("UPDATE equipment SET status = 'inactive'")
        .execute(&pool)
        .await
        .expect("retire other equipment");
    let user = seed_user(&pool, "設備員", Some("EQUIPMENT_MAINTENANCE")).await;
    let base = Eq {
        name: "",
        status: "active",
        cal_type: None,
        cal_cycle: None,
        insp_cycle: None,
    };
    let future = today_taiwan_naive() + Days::new(60);
    let past = today_taiwan_naive() - Days::new(5);

    seed_equipment(
        &pool,
        Eq {
            name: "甲從未校正",
            cal_type: Some("calibration"),
            cal_cycle: Some("annual"),
            ..base
        },
    )
    .await;
    // 校正做過、查核從未做：只報查核。
    let b = seed_equipment(
        &pool,
        Eq {
            name: "乙缺查核",
            cal_type: Some("validation"),
            cal_cycle: Some("annual"),
            insp_cycle: Some("monthly"),
            ..base
        },
    )
    .await;
    seed_calibration(&pool, b, "validation", future).await;
    let c = seed_equipment(
        &pool,
        Eq {
            name: "丙已過期",
            cal_type: Some("calibration"),
            cal_cycle: Some("annual"),
            ..base
        },
    )
    .await;
    seed_calibration(&pool, c, "calibration", past).await;
    // 以下都不該出現。
    seed_equipment(
        &pool,
        Eq {
            name: "丁無週期",
            ..base
        },
    )
    .await;
    seed_equipment(
        &pool,
        Eq {
            name: "戊已停用",
            status: "inactive",
            cal_type: Some("calibration"),
            cal_cycle: Some("annual"),
            ..base
        },
    )
    .await;
    let f = seed_equipment(
        &pool,
        Eq {
            name: "己沒選類型但做過確效",
            cal_cycle: Some("annual"),
            ..base
        },
    )
    .await;
    seed_calibration(&pool, f, "validation", future).await;

    NotificationService::new(pool.clone())
        .send_equipment_overdue_notifications()
        .await
        .expect("send");

    let got = contents(&pool, user, "equipment").await;
    assert_eq!(got.len(), 1);
    let text = &got[0];
    assert!(text.contains("共 3 項"), "{text}");
    assert!(text.contains("甲從未校正（-）校正，從未執行"), "{text}");
    assert!(text.contains("乙缺查核（-）查核，從未執行"), "{text}");
    assert!(
        text.contains(&format!("丙已過期（-）校正，到期日 {past}")),
        "{text}"
    );
}

// ── 稽查 ─────────────────────────────────────────────────────

async fn seed_schedule(pool: &PgPool, owner: Uuid, status: &str) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO qa_audit_schedules (year, title, status, created_by)
           VALUES (2026, '年度稽查', $1::qa_schedule_status, $2) RETURNING id"#,
    )
    .bind(status)
    .bind(owner)
    .fetch_one(pool)
    .await
    .expect("insert schedule")
}

async fn seed_item(
    pool: &PgPool,
    schedule: Uuid,
    title: &str,
    planned: NaiveDate,
    status: &str,
    responsible: Option<Uuid>,
) -> Uuid {
    sqlx::query_scalar(
        r#"INSERT INTO qa_schedule_items
               (schedule_id, inspection_type, title, planned_date, status, responsible_person_id)
           VALUES ($1, 'general', $2, $3, $4::qa_schedule_item_status, $5) RETURNING id"#,
    )
    .bind(schedule)
    .bind(title)
    .bind(planned)
    .bind(status)
    .bind(responsible)
    .fetch_one(pool)
    .await
    .expect("insert item")
}

async fn item_status(pool: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar("SELECT status::text FROM qa_schedule_items WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("item status")
}

#[tokio::test]
#[serial]
async fn past_audits_become_overdue_and_owners_are_reminded_weekly() {
    let pool = setup().await;
    sqlx::query("DELETE FROM qa_schedule_items")
        .execute(&pool)
        .await
        .expect("clear items");
    let today = today_taiwan_naive();
    let yesterday = today - Days::new(1);
    let owner = seed_user(&pool, "稽查負責人", None).await;
    let qa = seed_user(&pool, "品保", Some("QAU")).await;
    let outsider = seed_user(&pool, "無關同仁", None).await;

    let schedule = seed_schedule(&pool, qa, "planned").await;
    let cancelled = seed_schedule(&pool, qa, "cancelled").await;
    let past = seed_item(&pool, schedule, "過期項", yesterday, "planned", Some(owner)).await;
    let due_today = seed_item(&pool, schedule, "今天項", today, "planned", Some(owner)).await;
    let running = seed_item(&pool, schedule, "執行中", yesterday, "in_progress", None).await;
    let dropped = seed_item(&pool, cancelled, "已取消計畫", yesterday, "planned", None).await;

    let (marked, _) = QaPlanService::run_overdue_check(&pool).await.expect("run");
    assert_eq!(marked, 1);
    assert_eq!(item_status(&pool, past).await, "overdue");
    assert_eq!(item_status(&pool, due_today).await, "planned");
    assert_eq!(item_status(&pool, running).await, "in_progress");
    assert_eq!(item_status(&pool, dropped).await, "planned");

    // 狀態變更留下系統的稽核紀錄。
    let audited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_activity_logs
         WHERE entity_type = 'qa_schedule_items' AND entity_id = $1",
    )
    .bind(past)
    .fetch_one(&pool)
    .await
    .expect("audit count");
    assert_eq!(audited, 1);

    let kind = "qa_schedule_overdue";
    assert!(contents(&pool, owner, kind).await[0].contains("過期項"));
    assert_eq!(contents(&pool, qa, kind).await.len(), 1);
    assert!(contents(&pool, outsider, kind).await.is_empty());

    // 隔天再跑：沒有新逾期就不重複。
    QaPlanService::run_overdue_check(&pool).await.expect("run");
    assert_eq!(contents(&pool, owner, kind).await.len(), 1);

    // 出現新逾期項目：立即通知管理者，但沒有新項目的負責人不受影響。
    seed_item(&pool, schedule, "新逾期", yesterday, "planned", None).await;
    QaPlanService::run_overdue_check(&pool).await.expect("run");
    assert_eq!(contents(&pool, qa, kind).await.len(), 2);
    assert_eq!(contents(&pool, owner, kind).await.len(), 1);

    // 滿 7 天仍未處理：再提醒。
    age_notifications(&pool, owner, 7).await;
    QaPlanService::run_overdue_check(&pool).await.expect("run");
    assert_eq!(contents(&pool, owner, kind).await.len(), 2);

    // 完成後不再提醒。
    sqlx::query("UPDATE qa_schedule_items SET status = 'completed' WHERE id = $1")
        .bind(past)
        .execute(&pool)
        .await
        .expect("complete item");
    age_notifications(&pool, owner, 7).await;
    QaPlanService::run_overdue_check(&pool).await.expect("run");
    assert_eq!(contents(&pool, owner, kind).await.len(), 2);
}

// ── 訓練 ─────────────────────────────────────────────────────

async fn seed_training(
    pool: &PgPool,
    user: Uuid,
    course: &str,
    completed: NaiveDate,
    expires: Option<NaiveDate>,
) {
    sqlx::query(
        "INSERT INTO training_records (user_id, course_name, completed_at, expires_at)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(user)
    .bind(course)
    .bind(completed)
    .bind(expires)
    .execute(pool)
    .await
    .expect("insert training");
}

#[tokio::test]
#[serial]
async fn training_expiry_reminds_trainee_and_manager_using_latest_record() {
    let pool = setup().await;
    sqlx::query("DELETE FROM training_records")
        .execute(&pool)
        .await
        .expect("clear trainings");
    let today = today_taiwan_naive();
    let ago = |d| today - Days::new(d);
    let ahead = |d| today + Days::new(d);
    let trainee = seed_user(&pool, "受訓同仁", Some("EXPERIMENT_STAFF")).await;
    let renewed = seed_user(&pool, "已續訓同仁", Some("EXPERIMENT_STAFF")).await;
    let manager = seed_user(&pool, "行政", Some("ADMIN_STAFF")).await;

    seed_training(&pool, trainee, "動物照護", ago(400), Some(ago(3))).await;
    seed_training(&pool, trainee, "手術輔助", ago(300), Some(ahead(30))).await;
    seed_training(&pool, trainee, "還早的課", ago(10), Some(ahead(31))).await;
    seed_training(&pool, trainee, "無期限課", ago(10), None).await;
    // 續訓是新增一筆，舊紀錄不該再提醒（課名大小寫與前後空白視為同一課程）。
    seed_training(&pool, renewed, "GLP 訓練", ago(400), Some(ago(30))).await;
    seed_training(&pool, renewed, " glp 訓練", ago(30), Some(ahead(300))).await;

    let svc = NotificationService::new(pool.clone());
    svc.send_training_expiry_reminders().await.expect("send");

    let kind = "training_expiry";
    let own = contents(&pool, trainee, kind).await;
    assert_eq!(own.len(), 1);
    assert!(
        own[0].contains(&format!("動物照護（{}，已到期）", ago(3))),
        "{}",
        own[0]
    );
    assert!(
        own[0].contains("手術輔助") && own[0].contains("即將到期"),
        "{}",
        own[0]
    );
    assert!(
        !own[0].contains("還早的課") && !own[0].contains("無期限課"),
        "{}",
        own[0]
    );
    assert!(contents(&pool, renewed, kind).await.is_empty());
    let all = contents(&pool, manager, kind).await;
    assert!(all[0].contains("受訓同仁：動物照護"), "{}", all[0]);

    // 7 天內不重複，滿 7 天再提醒。
    svc.send_training_expiry_reminders().await.expect("send");
    assert_eq!(contents(&pool, trainee, kind).await.len(), 1);
    age_notifications(&pool, trainee, 6).await;
    svc.send_training_expiry_reminders().await.expect("send");
    assert_eq!(contents(&pool, trainee, kind).await.len(), 1);
    age_notifications(&pool, trainee, 1).await;
    svc.send_training_expiry_reminders().await.expect("send");
    assert_eq!(contents(&pool, trainee, kind).await.len(), 2);
}
