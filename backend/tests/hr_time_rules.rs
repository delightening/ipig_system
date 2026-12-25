// 出勤與請假的時間規則：跨夜加班、跨夜下班卡、請假時數不含週末。

use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::middleware::{ActorContext, CurrentUser};
use erp_backend::models::{CreateLeaveRequest, CreateOvertimeRequest, UpdateLeaveRequest};
use erp_backend::services::{AuditService, HrService};
use erp_backend::time::today_taiwan_naive;

#[path = "common/test_db.rs"]
mod test_db;

async fn pool() -> PgPool {
    let pool = test_db::connect_disposable(5).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations");
    AuditService::init_hmac_key(Some(
        "test-hmac-key-do-not-use-in-prod-base64-padding".to_string(),
    ));
    pool
}

async fn mk_user(pool: &PgPool) -> (Uuid, ActorContext) {
    let id = Uuid::new_v4();
    let email = format!("{id}@t.com");
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_active) \
         VALUES ($1, $2, 'x', $2, true)",
    )
    .bind(id)
    .bind(&email)
    .execute(pool)
    .await
    .expect("insert user");
    let actor = ActorContext::User(CurrentUser {
        id,
        email,
        roles: vec![],
        permissions: vec![],
        jti: String::new(),
        exp: 0,
        impersonated_by: None,
    });
    (id, actor)
}

async fn clocked_in(pool: &PgPool, user_id: Uuid, work_date: NaiveDate, at: DateTime<Utc>) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO attendance_records (user_id, work_date, clock_in_time) \
         VALUES ($1, $2, $3) RETURNING id",
    )
    .bind(user_id)
    .bind(work_date)
    .bind(at)
    .fetch_one(pool)
    .await
    .expect("insert attendance")
}

#[tokio::test]
async fn clock_out_closes_yesterdays_open_shift() {
    let pool = pool().await;
    let (user, actor) = mk_user(&pool).await;
    let yesterday = today_taiwan_naive() - Duration::days(1);
    let id = clocked_in(&pool, user, yesterday, Utc::now() - Duration::hours(5)).await;

    let closed = HrService::clock_out(&pool, &actor, None, None, None, None)
        .await
        .expect("跨夜應可打下班卡");
    assert_eq!((closed.id, closed.work_date), (id, yesterday));
    assert!(closed.clock_out_time.is_some());

    // 已下班的紀錄不能被第二次打卡覆寫
    assert!(HrService::clock_out(&pool, &actor, None, None, None, None)
        .await
        .is_err());
}

#[tokio::test]
async fn clock_out_prefers_today_and_ignores_stale_shift() {
    let pool = pool().await;
    let today = today_taiwan_naive();
    let yesterday = today - Duration::days(1);

    let (user, actor) = mk_user(&pool).await;
    clocked_in(&pool, user, yesterday, Utc::now() - Duration::hours(20)).await;
    let todays = clocked_in(&pool, user, today, Utc::now() - Duration::minutes(5)).await;
    let closed = HrService::clock_out(&pool, &actor, None, None, None, None)
        .await
        .expect("clock out today");
    assert_eq!(closed.id, todays, "今天已上班就算今天的下班");

    let (stale, stale_actor) = mk_user(&pool).await;
    clocked_in(&pool, stale, yesterday, Utc::now() - Duration::hours(25)).await;
    assert!(
        HrService::clock_out(&pool, &stale_actor, None, None, None, None)
            .await
            .is_err(),
        "超過 24 小時要走補卡"
    );
}

#[tokio::test]
async fn overnight_overtime_ends_next_day() {
    let pool = pool().await;
    let (_, actor) = mk_user(&pool).await;
    let date = NaiveDate::from_ymd_opt(2026, 7, 3).expect("valid date");
    let created = HrService::create_overtime(
        &pool,
        &actor,
        &CreateOvertimeRequest {
            overtime_date: date,
            start_time: NaiveTime::from_hms_opt(22, 0, 0).expect("valid time"),
            end_time: NaiveTime::from_hms_opt(1, 30, 0).expect("valid time"),
            overtime_type: "A".into(),
            work_kind: None,
            reason: "跨夜".into(),
        },
    )
    .await
    .expect("create overnight overtime");
    assert_eq!(created.overtime_date, date);
    assert_eq!(created.end_time.date_naive(), date + Duration::days(1));
    assert_eq!(
        created.end_time - created.start_time,
        Duration::minutes(210)
    );
}

#[tokio::test]
async fn leave_hours_exclude_weekend() {
    let pool = pool().await;
    let (_, actor) = mk_user(&pool).await;
    let (proxy, _) = mk_user(&pool).await;
    // 2026-07-03（五）到 07-06（一）：曆日 4 天，上班日 2 天
    let mut payload = CreateLeaveRequest {
        leave_type: "ANNUAL".into(),
        start_date: NaiveDate::from_ymd_opt(2026, 7, 3).expect("valid date"),
        end_date: NaiveDate::from_ymd_opt(2026, 7, 6).expect("valid date"),
        start_time: None,
        end_time: None,
        total_days: 4.0,
        total_hours: Some(32.0),
        reason: None,
        supporting_documents: None,
        is_urgent: None,
        is_retroactive: None,
        proxy_user_id: Some(proxy),
    };
    assert!(HrService::create_leave(&pool, &actor, &payload)
        .await
        .is_err());
    payload.total_hours = Some(16.0);
    let leave = HrService::create_leave(&pool, &actor, &payload)
        .await
        .expect("two working days");

    // 只縮短日期、沒改時數時也要擋
    let shorten = |hours| UpdateLeaveRequest {
        start_date: None,
        end_date: Some(payload.start_date),
        start_time: None,
        end_time: None,
        total_days: None,
        total_hours: hours,
        reason: None,
        proxy_user_id: None,
    };
    assert!(
        HrService::update_leave(&pool, &actor, leave.id, &shorten(None))
            .await
            .is_err()
    );
    let updated = HrService::update_leave(&pool, &actor, leave.id, &shorten(Some(8.0)))
        .await
        .expect("one working day");
    assert_eq!(updated.total_days, 1.into(), "天數要跟著時數更新");

    // 舊草稿把週末算進去，送審時擋下
    sqlx::query("UPDATE leave_requests SET total_hours = 24, total_days = 3 WHERE id = $1")
        .bind(leave.id)
        .execute(&pool)
        .await
        .expect("legacy draft");
    assert!(HrService::submit_leave(&pool, &actor, leave.id)
        .await
        .is_err());
}
