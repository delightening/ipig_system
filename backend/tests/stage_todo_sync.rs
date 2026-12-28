//! 單據、加班、計畫審查的關卡待辦：每一關只有該處理的人會在「待處理」看到，換關或結束就消失。
//!
//! 變更申請走完整流程的驗證在 `api_amendment_signoff.rs`。

use chrono::{NaiveDate, NaiveTime};
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::constants::{
    ROLE_DIRECTOR, ROLE_EXPERIMENT_STAFF, ROLE_IACUC_STAFF, ROLE_PI, ROLE_REVIEWER, ROLE_VET,
    ROLE_WAREHOUSE_MANAGER,
};
use erp_backend::middleware::{ActorContext, CurrentUser};
use erp_backend::models::CreateOvertimeRequest;
use erp_backend::services::{
    refresh_stage_todos, AuditService, DocumentService, HrService, NotificationService, StageEntity,
};

#[path = "common/test_db.rs"]
mod test_db;

async fn setup() -> PgPool {
    let pool = test_db::connect_disposable(10).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations on test db");
    AuditService::init_hmac_key(Some(
        "test-hmac-key-do-not-use-in-prod-base64-padding".to_string(),
    ));
    pool
}

async fn user_with_role(pool: &PgPool, role: &str) -> Uuid {
    let id = test_db::seed_other_user(pool, "stage-todo").await;
    let granted = sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = $2",
    )
    .bind(id)
    .bind(role)
    .execute(pool)
    .await
    .expect("grant role")
    .rows_affected();
    assert_eq!(granted, 1, "找不到角色 {role}");
    id
}

fn actor(id: Uuid, role: &str) -> ActorContext {
    ActorContext::User(CurrentUser {
        id,
        email: format!("{id}@test.local"),
        roles: vec![role.to_string()],
        permissions: vec![],
        jti: String::new(),
        exp: 0,
        impersonated_by: None,
    })
}

/// 這個人對這筆案件目前的待處理標題。
async fn todos(pool: &PgPool, user: Uuid, entity: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT title FROM notifications \
         WHERE user_id = $1 AND related_entity_id = $2 AND kind = 'action' AND priority > 0",
    )
    .bind(user)
    .bind(entity)
    .fetch_all(pool)
    .await
    .expect("query todos")
}

async fn assert_todo(pool: &PgPool, user: Uuid, entity: Uuid, text: &str) {
    let titles = todos(pool, user, entity).await;
    assert_eq!(titles.len(), 1, "「{text}」應該只有一則：{titles:?}");
    assert!(titles[0].contains(text), "應為「{text}」：{titles:?}");
}

async fn assert_no_todo(pool: &PgPool, user: Uuid, entity: Uuid, why: &str) {
    let titles = todos(pool, user, entity).await;
    assert!(titles.is_empty(), "{why}：{titles:?}");
}

async fn seed_document(pool: &PgPool, status: &str, creator: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO documents (id, doc_type, doc_no, status, doc_date, created_by) \
         VALUES ($1, 'SO', $2, $3::doc_status, CURRENT_DATE, $4)",
    )
    .bind(id)
    .bind(format!("SO-{}", &id.simple().to_string()[..12]))
    .bind(status)
    .bind(creator)
    .execute(pool)
    .await
    .expect("seed document");
    id
}

/// 銷貨單待倉管核准；作廢後待辦消失。
#[tokio::test]
#[serial]
async fn submitted_document_waits_for_warehouse_manager_until_cancelled() {
    let pool = setup().await;
    let creator = user_with_role(&pool, ROLE_WAREHOUSE_MANAGER).await;
    let manager = user_with_role(&pool, ROLE_WAREHOUSE_MANAGER).await;
    let bystander = user_with_role(&pool, ROLE_EXPERIMENT_STAFF).await;
    let doc = seed_document(&pool, "submitted", creator).await;

    refresh_stage_todos(&pool, StageEntity::Document(doc)).await;
    refresh_stage_todos(&pool, StageEntity::Document(doc)).await;
    assert_todo(&pool, manager, doc, "銷貨單待倉管核准").await;
    assert_no_todo(&pool, bystander, doc, "沒有核准權的人不應收到").await;

    DocumentService::cancel(&pool, &actor(creator, ROLE_WAREHOUSE_MANAGER), doc)
        .await
        .expect("cancel");
    assert_no_todo(&pool, manager, doc, "作廢後不應再等人").await;
}

/// 同一張單據上的採購未入庫提醒不是核准待辦，換關時不能一起清掉。
#[tokio::test]
#[serial]
async fn receipt_reminder_on_the_same_document_is_left_alone() {
    let pool = setup().await;
    let manager = user_with_role(&pool, ROLE_WAREHOUSE_MANAGER).await;
    let doc = seed_document(&pool, "approved", manager).await;
    sqlx::query(
        "INSERT INTO notifications \
             (id, user_id, type, title, related_entity_type, related_entity_id, priority, kind) \
         VALUES ($1, $2, 'document_approval', '採購單未入庫', 'document', $3, 1, 'action')",
    )
    .bind(Uuid::new_v4())
    .bind(manager)
    .bind(doc)
    .execute(&pool)
    .await
    .expect("seed receipt reminder");

    refresh_stage_todos(&pool, StageEntity::Document(doc)).await;
    assert_todo(&pool, manager, doc, "未入庫").await;
}

/// 加班送出後負責人看得到，申請人自己看不到；核准後消失。
#[tokio::test]
#[serial]
async fn overtime_waits_for_the_director_until_approved() {
    let pool = setup().await;
    let applicant = user_with_role(&pool, ROLE_DIRECTOR).await;
    let director = user_with_role(&pool, ROLE_DIRECTOR).await;
    let as_applicant = actor(applicant, ROLE_DIRECTOR);
    let request = CreateOvertimeRequest {
        overtime_date: NaiveDate::from_ymd_opt(2026, 7, 14).expect("date"),
        start_time: NaiveTime::from_hms_opt(18, 0, 0).expect("time"),
        end_time: NaiveTime::from_hms_opt(20, 0, 0).expect("time"),
        overtime_type: "A".to_string(),
        work_kind: None,
        reason: "關卡待辦測試".to_string(),
    };
    let id = HrService::create_overtime(&pool, &as_applicant, &request)
        .await
        .expect("create")
        .id;
    assert_no_todo(&pool, director, id, "草稿不等人").await;

    HrService::submit_overtime(&pool, &as_applicant, id)
        .await
        .expect("submit");
    assert_todo(&pool, director, id, "加班申請待審核").await;
    assert_no_todo(&pool, applicant, id, "不可審核自己的加班").await;

    HrService::approve_overtime(&pool, &actor(director, ROLE_DIRECTOR), id, "admin")
        .await
        .expect("approve");
    assert_no_todo(&pool, director, id, "核准後不應再等人").await;
}

async fn set_protocol_status(pool: &PgPool, id: Uuid, status: &str) {
    sqlx::query("UPDATE protocols SET status = $2::protocol_status WHERE id = $1")
        .bind(id)
        .bind(status)
        .execute(pool)
        .await
        .expect("set status");
    refresh_stage_todos(pool, StageEntity::Protocol(id)).await;
}

/// 計畫審查每一關換人；完成自己那份的人立即消失，全部完成後回到執行秘書。
#[tokio::test]
#[serial]
async fn protocol_todo_follows_the_review_stage() {
    let pool = setup().await;
    let pi = user_with_role(&pool, ROLE_PI).await;
    let staff = user_with_role(&pool, ROLE_IACUC_STAFF).await;
    let vet = user_with_role(&pool, ROLE_VET).await;
    let other_vet = user_with_role(&pool, ROLE_VET).await;
    let reviewers = [
        user_with_role(&pool, ROLE_REVIEWER).await,
        user_with_role(&pool, ROLE_REVIEWER).await,
    ];
    let protocol = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO protocols (id, protocol_no, title, pi_user_id, created_by, status) \
         VALUES ($1, $2, '關卡待辦測試計畫', $3, $3, 'DRAFT')",
    )
    .bind(protocol)
    .bind(format!("ST-{}", &protocol.simple().to_string()[..12]))
    .bind(pi)
    .execute(&pool)
    .await
    .expect("seed protocol");

    set_protocol_status(&pool, protocol, "SUBMITTED").await;
    assert_todo(&pool, staff, protocol, "待行政受理").await;
    // 下一關仍是同一批人，舊待辦要換成新的那一則
    set_protocol_status(&pool, protocol, "PRE_REVIEW").await;
    assert_todo(&pool, staff, protocol, "待行政預審").await;

    set_protocol_status(&pool, protocol, "PRE_REVIEW_REVISION_REQUIRED").await;
    assert_todo(&pool, pi, protocol, "需補件後重送").await;
    assert_no_todo(&pool, staff, protocol, "補件中輪到 PI").await;

    sqlx::query("INSERT INTO vet_review_assignments (protocol_id, vet_id) VALUES ($1, $2)")
        .bind(protocol)
        .bind(vet)
        .execute(&pool)
        .await
        .expect("assign vet");
    set_protocol_status(&pool, protocol, "VET_REVIEW").await;
    assert_todo(&pool, vet, protocol, "待獸醫審查").await;
    assert_no_todo(&pool, pi, protocol, "重送後不再等 PI").await;
    assert_no_todo(&pool, other_vet, protocol, "只有被指派的獸醫").await;
    sqlx::query("UPDATE vet_review_assignments SET completed_at = now() WHERE protocol_id = $1")
        .bind(protocol)
        .execute(&pool)
        .await
        .expect("complete vet review");
    refresh_stage_todos(&pool, StageEntity::Protocol(protocol)).await;
    assert_no_todo(&pool, vet, protocol, "獸醫已完成").await;
    assert_todo(&pool, staff, protocol, "獸醫審查已完成").await;

    for reviewer in reviewers {
        sqlx::query(
            "INSERT INTO review_assignments \
                 (id, protocol_id, reviewer_id, assigned_by, is_primary_reviewer) \
             VALUES ($1, $2, $3, $4, true)",
        )
        .bind(Uuid::new_v4())
        .bind(protocol)
        .bind(reviewer)
        .bind(staff)
        .execute(&pool)
        .await
        .expect("assign reviewer");
    }
    set_protocol_status(&pool, protocol, "UNDER_REVIEW").await;
    assert_no_todo(&pool, staff, protocol, "輪到委員").await;
    for (done, reviewer) in reviewers.into_iter().enumerate() {
        assert_todo(&pool, reviewer, protocol, "待委員審查").await;
        sqlx::query(
            "INSERT INTO review_comments (id, protocol_id, reviewer_id, content) \
             VALUES ($1, $2, $3, '無意見')",
        )
        .bind(Uuid::new_v4())
        .bind(protocol)
        .bind(reviewer)
        .execute(&pool)
        .await
        .expect("comment");
        refresh_stage_todos(&pool, StageEntity::Protocol(protocol)).await;
        assert_no_todo(&pool, reviewer, protocol, "已發表意見").await;
        if done == 0 {
            assert_no_todo(&pool, staff, protocol, "還有委員未審").await;
        }
    }
    assert_todo(&pool, staff, protocol, "委員意見已齊").await;

    set_protocol_status(&pool, protocol, "APPROVED").await;
    assert_no_todo(&pool, staff, protocol, "核准後不應再等人").await;
}

/// 定時對齊：補上早就在等的案件，也清掉已經結束卻還掛著的待辦，重跑不會重複。
#[tokio::test]
#[serial]
async fn sweep_backfills_and_clears_without_duplicates() {
    let pool = setup().await;
    let creator = user_with_role(&pool, ROLE_EXPERIMENT_STAFF).await;
    let manager = user_with_role(&pool, ROLE_WAREHOUSE_MANAGER).await;
    let doc = seed_document(&pool, "submitted", creator).await;
    let svc = NotificationService::new(pool.clone());

    svc.sync_open_stage_todos().await.expect("first sweep");
    svc.sync_open_stage_todos().await.expect("second sweep");
    assert_todo(&pool, manager, doc, "待倉管核准").await;

    sqlx::query("UPDATE documents SET status = 'cancelled' WHERE id = $1")
        .bind(doc)
        .execute(&pool)
        .await
        .expect("cancel behind the service");
    svc.sync_open_stage_todos().await.expect("third sweep");
    assert_no_todo(&pool, manager, doc, "已作廢").await;
}
