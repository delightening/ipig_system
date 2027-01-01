//! 各種簽核的關卡待辦：每一關只有該處理的人會在「待處理」看到，換關或結束就消失。
//!
//! 變更申請走完整流程的驗證在 `api_amendment_signoff.rs`。

use chrono::{NaiveDate, NaiveTime};
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::constants::{
    ROLE_ADMIN_LEGACY, ROLE_ADMIN_STAFF, ROLE_DIRECTOR, ROLE_EXPERIMENT_STAFF, ROLE_IACUC_CHAIR,
    ROLE_IACUC_STAFF, ROLE_PI, ROLE_REVIEWER, ROLE_VET, ROLE_WAREHOUSE_MANAGER,
};
use erp_backend::middleware::{ActorContext, CurrentUser};
use erp_backend::models::CreateOvertimeRequest;
use erp_backend::services::protocol::followup::{FollowupInput, FollowupOutcome};
use erp_backend::services::{
    refresh_stage_todos, AuditService, ControlledDocumentService, DocumentService,
    GlpComplianceService, HrService, NotificationService, ProtocolService, StageEntity,
    TrainingService,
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

async fn seed_protocol(pool: &PgPool, pi: Uuid) -> String {
    let id = Uuid::new_v4();
    let iacuc = format!("STI-{}", &id.simple().to_string()[..12]);
    sqlx::query(
        "INSERT INTO protocols (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by) \
         VALUES ($1, $2, $3, '關卡待辦測試計畫', 'APPROVED', $4, $4)",
    )
    .bind(id)
    .bind(format!("STP-{}", &id.simple().to_string()[..12]))
    .bind(&iacuc)
    .bind(pi)
    .execute(pool)
    .await
    .expect("seed protocol");
    iacuc
}

async fn seed_animal(pool: &PgPool, iacuc: &str, status: &str, creator: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO animals \
             (id, ear_tag, breed, gender, entry_date, iacuc_no, status, created_by) \
         VALUES ($1, $2, 'miniature', 'male', '2026-01-01', $3, $4::animal_status, $5)",
    )
    .bind(id)
    .bind(format!("T{}", &id.simple().to_string()[..7]))
    .bind(iacuc)
    .bind(status)
    .bind(creator)
    .execute(pool)
    .await
    .expect("seed animal");
    id
}

async fn set_transfer_status(pool: &PgPool, id: Uuid, status: &str) {
    sqlx::query("UPDATE animal_transfers SET status = $2::animal_transfer_status WHERE id = $1")
        .bind(id)
        .bind(status)
        .execute(pool)
        .await
        .expect("set transfer status");
    refresh_stage_todos(pool, StageEntity::AnimalTransfer(id)).await;
}

/// 轉讓依序等獸醫、執行秘書、兩方計畫 PI、執行秘書；動物中途離場就不再等人。
#[tokio::test]
#[serial]
async fn transfer_todo_follows_each_step() {
    let pool = setup().await;
    let staff = user_with_role(&pool, ROLE_IACUC_STAFF).await;
    let vet = user_with_role(&pool, ROLE_VET).await;
    let pi = user_with_role(&pool, ROLE_PI).await;
    let other_pi = user_with_role(&pool, ROLE_PI).await;
    let iacuc = seed_protocol(&pool, pi).await;
    let to_iacuc = seed_protocol(&pool, other_pi).await;
    let animal = seed_animal(&pool, &iacuc, "completed", staff).await;
    let transfer = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO animal_transfers \
             (id, animal_id, from_iacuc_no, to_iacuc_no, initiated_by, reason) \
         VALUES ($1, $2, $3, $4, $5, '測試')",
    )
    .bind(transfer)
    .bind(animal)
    .bind(&iacuc)
    .bind(&to_iacuc)
    .bind(staff)
    .execute(&pool)
    .await
    .expect("seed transfer");

    set_transfer_status(&pool, transfer, "pending").await;
    assert_todo(&pool, vet, transfer, "待獸醫評估").await;
    assert_no_todo(&pool, staff, transfer, "輪到獸醫").await;

    set_transfer_status(&pool, transfer, "vet_evaluated").await;
    assert_todo(&pool, staff, transfer, "待指定轉入計畫").await;
    assert_no_todo(&pool, vet, transfer, "獸醫已評估").await;

    set_transfer_status(&pool, transfer, "plan_assigned").await;
    assert_todo(&pool, pi, transfer, "待計畫主持人同意").await;
    assert_no_todo(&pool, staff, transfer, "輪到 PI").await;
    assert_todo(&pool, other_pi, transfer, "待計畫主持人同意").await;

    sqlx::query("UPDATE animal_transfers SET from_pi_approved_at = now() WHERE id = $1")
        .bind(transfer)
        .execute(&pool)
        .await
        .expect("from side approved");
    refresh_stage_todos(&pool, StageEntity::AnimalTransfer(transfer)).await;
    assert_no_todo(&pool, pi, transfer, "轉出 PI 已同意").await;
    assert_todo(&pool, other_pi, transfer, "待計畫主持人同意").await;

    set_transfer_status(&pool, transfer, "pi_approved").await;
    assert_todo(&pool, staff, transfer, "待完成轉讓").await;
    assert_no_todo(&pool, other_pi, transfer, "兩方都已同意").await;

    sqlx::query("UPDATE animals SET status = 'sudden_death' WHERE id = $1")
        .bind(animal)
        .execute(&pool)
        .await
        .expect("animal died");
    NotificationService::new(pool.clone())
        .sync_open_stage_todos()
        .await
        .expect("sweep");
    assert_no_todo(&pool, staff, transfer, "動物已離場，轉讓無法完成").await;
}

async fn set_order_status(pool: &PgPool, id: Uuid, status: &str) {
    sqlx::query("UPDATE euthanasia_orders SET status = $2::euthanasia_order_status WHERE id = $1")
        .bind(id)
        .bind(status)
        .execute(pool)
        .await
        .expect("set order status");
    refresh_stage_todos(pool, StageEntity::EuthanasiaOrder(id)).await;
}

/// 安樂死單依序等 PI、指定的主席、執行人員。
#[tokio::test]
#[serial]
async fn euthanasia_todo_follows_each_step() {
    let pool = setup().await;
    let vet = user_with_role(&pool, ROLE_VET).await;
    let pi = user_with_role(&pool, ROLE_PI).await;
    let chair = user_with_role(&pool, ROLE_IACUC_CHAIR).await;
    let other_chair = user_with_role(&pool, ROLE_IACUC_CHAIR).await;
    let executor = user_with_role(&pool, ROLE_EXPERIMENT_STAFF).await;
    let iacuc = seed_protocol(&pool, pi).await;
    let animal = seed_animal(&pool, &iacuc, "in_experiment", vet).await;
    let order = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO euthanasia_orders \
             (id, animal_id, vet_user_id, pi_user_id, reason, deadline_at) \
         VALUES ($1, $2, $3, $4, '測試', now() + interval '1 day')",
    )
    .bind(order)
    .bind(animal)
    .bind(vet)
    .bind(pi)
    .execute(&pool)
    .await
    .expect("seed order");

    set_order_status(&pool, order, "pending_pi").await;
    assert_todo(&pool, pi, order, "待計畫主持人回覆").await;
    assert_no_todo(&pool, vet, order, "可撤回不算輪到開單獸醫").await;

    sqlx::query(
        "INSERT INTO euthanasia_appeals \
             (order_id, pi_user_id, reason, chair_user_id, chair_deadline_at) \
         VALUES ($1, $2, '暫緩', $3, now() + interval '1 day')",
    )
    .bind(order)
    .bind(pi)
    .bind(chair)
    .execute(&pool)
    .await
    .expect("seed appeal");
    set_order_status(&pool, order, "chair_arbitration").await;
    assert_todo(&pool, chair, order, "待裁決").await;
    assert_no_todo(&pool, other_chair, order, "只有指定的主席").await;
    assert_no_todo(&pool, pi, order, "PI 已回覆").await;

    set_order_status(&pool, order, "approved").await;
    assert_todo(&pool, executor, order, "待執行").await;
    assert_todo(&pool, vet, order, "待執行").await;
    assert_no_todo(&pool, chair, order, "已裁決").await;

    set_order_status(&pool, order, "executed").await;
    assert_no_todo(&pool, executor, order, "已執行").await;
}

/// 訓練紀錄先找部門主管核對；沒有部門主管才找負責人。核對後消失。
#[tokio::test]
#[serial]
async fn training_record_waits_for_the_nearest_supervisor() {
    let pool = setup().await;
    let trainee = user_with_role(&pool, ROLE_EXPERIMENT_STAFF).await;
    let manager = user_with_role(&pool, ROLE_EXPERIMENT_STAFF).await;
    let director = user_with_role(&pool, ROLE_DIRECTOR).await;
    let department = Uuid::new_v4();
    let code = department.simple().to_string()[..12].to_string();
    sqlx::query("INSERT INTO departments (id, code, name, manager_id) VALUES ($1, $2, $2, $3)")
        .bind(department)
        .bind(&code)
        .bind(manager)
        .execute(&pool)
        .await
        .expect("seed department");
    let record: Uuid = sqlx::query_scalar(
        "INSERT INTO training_records (user_id, course_name, completed_at) \
         VALUES ($1, '動物操作', CURRENT_DATE) RETURNING id",
    )
    .bind(trainee)
    .fetch_one(&pool)
    .await
    .expect("seed training record");

    refresh_stage_todos(&pool, StageEntity::TrainingRecord(record)).await;
    assert_todo(&pool, director, record, "訓練紀錄待核對").await;
    assert_no_todo(&pool, trainee, record, "不可核對自己").await;

    sqlx::query("UPDATE users SET department_id = $2 WHERE id = $1")
        .bind(trainee)
        .bind(department)
        .execute(&pool)
        .await
        .expect("join department");
    refresh_stage_todos(&pool, StageEntity::TrainingRecord(record)).await;
    assert_todo(&pool, manager, record, "訓練紀錄待核對").await;
    assert_no_todo(&pool, director, record, "有部門主管時不必發給負責人").await;

    TrainingService::verify(&pool, record, &actor(manager, ROLE_EXPERIMENT_STAFF))
        .await
        .expect("verify");
    assert_no_todo(&pool, manager, record, "已核對").await;
}

/// 管制文件、變更管制與 PI 開通信：有核准權的人看得到，送件的人自己看不到，結束後消失。
#[tokio::test]
#[serial]
async fn admin_approvals_wait_for_someone_other_than_the_author() {
    let pool = setup().await;
    let author = user_with_role(&pool, ROLE_ADMIN_STAFF).await;
    let approver = user_with_role(&pool, ROLE_ADMIN_STAFF).await;
    let admin = user_with_role(&pool, ROLE_ADMIN_LEGACY).await;
    let pi = user_with_role(&pool, ROLE_PI).await;
    let tag = Uuid::new_v4().simple().to_string()[..12].to_string();

    let document: Uuid = sqlx::query_scalar(
        "INSERT INTO controlled_documents (doc_number, title, doc_type, status, owner_id) \
         VALUES ($1, '測試文件', 'sop', 'draft', $2) RETURNING id",
    )
    .bind(format!("SOP-{tag}"))
    .bind(author)
    .fetch_one(&pool)
    .await
    .expect("seed document");
    let as_author = actor(author, ROLE_ADMIN_STAFF);
    for (status, waiting) in [("under_review", true), ("draft", false)] {
        let request = serde_json::from_value(serde_json::json!({ "status": status }))
            .expect("update request");
        ControlledDocumentService::update(&pool, &as_author, document, &request)
            .await
            .expect("change document status");
        if waiting {
            assert_todo(&pool, approver, document, "管制文件待核准").await;
        } else {
            assert_no_todo(&pool, approver, document, "已退回草稿").await;
        }
        assert_no_todo(&pool, author, document, "撰寫者不可核准自己的文件").await;
    }

    let change: Uuid = sqlx::query_scalar(
        "INSERT INTO change_requests \
             (change_number, title, change_type, description, requested_by) \
         VALUES ($1, '測試變更', 'process', '說明', $2) RETURNING id",
    )
    .bind(format!("CR-{tag}"))
    .bind(author)
    .fetch_one(&pool)
    .await
    .expect("seed change request");
    for (status, waiting) in [("submitted", true), ("rejected", false)] {
        let request = serde_json::from_value(serde_json::json!({ "status": status }))
            .expect("update request");
        GlpComplianceService::update_change_request(&pool, &as_author, change, &request)
            .await
            .expect("change request status");
        if waiting {
            assert_todo(&pool, approver, change, "變更管制待核准").await;
        } else {
            assert_no_todo(&pool, approver, change, "已退件").await;
        }
        assert_no_todo(&pool, author, change, "申請人不可核准自己的申請").await;
    }

    let iacuc = seed_protocol(&pool, pi).await;
    let invite: Uuid = sqlx::query_scalar(
        "INSERT INTO pi_account_invites (protocol_id, pi_user_id, email, provisioned_by) \
         SELECT id, $2, 'pi@test.local', $3 FROM protocols WHERE iacuc_no = $1 RETURNING id",
    )
    .bind(&iacuc)
    .bind(pi)
    .bind(author)
    .fetch_one(&pool)
    .await
    .expect("seed invite");
    // 開通信先不列待辦；先前已發出的，定期對齊時要收掉
    sqlx::query(
        "INSERT INTO notifications \
             (user_id, type, title, related_entity_type, related_entity_id, kind, priority, \
              recipient_role) \
         VALUES ($1, 'system_alert', '開通信待核准', 'pi_account_invite', $2, 'action', 1, \
              'approver')",
    )
    .bind(admin)
    .bind(invite)
    .execute(&pool)
    .await
    .expect("seed old invite todo");
    assert_todo(&pool, admin, invite, "開通信待核准").await;
    NotificationService::new(pool.clone())
        .sync_open_stage_todos()
        .await
        .expect("sync");
    assert_no_todo(&pool, admin, invite, "開通信先不列待辦").await;
}

/// 已核准的計畫過了結束日：負責人（SD）收到待辦；延期或結案後消失。
#[tokio::test]
#[serial]
async fn overdue_protocol_reminds_the_study_director_until_extended_or_closed() {
    let pool = setup().await;
    let pi = user_with_role(&pool, ROLE_PI).await;
    let sd = user_with_role(&pool, ROLE_EXPERIMENT_STAFF).await;
    let iacuc = seed_protocol(&pool, pi).await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM protocols WHERE iacuc_no = $1")
        .bind(&iacuc)
        .fetch_one(&pool)
        .await
        .expect("protocol id");
    let end_in = |days: i32| {
        sqlx::query(
            "UPDATE protocols SET study_director_user_id = $2, \
                 end_date = (now() AT TIME ZONE 'Asia/Taipei')::date + $3 WHERE id = $1",
        )
        .bind(id)
        .bind(sd)
        .bind(days)
        .execute(&pool)
    };

    end_in(0).await.expect("ends today");
    refresh_stage_todos(&pool, StageEntity::Protocol(id)).await;
    assert_no_todo(&pool, sd, id, "結束日當天還沒逾期").await;

    // 沒有人動作，只是日子過了：由定期對齊補上
    end_in(-1).await.expect("ended yesterday");
    let svc = NotificationService::new(pool.clone());
    svc.sync_open_stage_todos().await.expect("sync");
    svc.sync_open_stage_todos().await.expect("sync again");
    assert_todo(&pool, sd, id, "已到期，請結案或補延期資料").await;
    assert_no_todo(&pool, pi, id, "只提醒負責人").await;

    end_in(30).await.expect("extended");
    svc.sync_open_stage_todos().await.expect("sync");
    assert_no_todo(&pool, sd, id, "延期後不再逾期").await;

    end_in(-1).await.expect("overdue again");
    refresh_stage_todos(&pool, StageEntity::Protocol(id)).await;
    assert_todo(&pool, sd, id, "已到期").await;
    set_protocol_status(&pool, id, "CLOSED").await;
    assert_no_todo(&pool, sd, id, "結案後不再逾期").await;
}

#[tokio::test]
#[serial]
async fn followups_reach_the_study_director_until_every_item_is_done() {
    let pool = setup().await;
    let pi = user_with_role(&pool, ROLE_PI).await;
    let sd = user_with_role(&pool, ROLE_EXPERIMENT_STAFF).await;
    let admin = user_with_role(&pool, ROLE_ADMIN_LEGACY).await;
    let iacuc = seed_protocol(&pool, pi).await;
    let item = |no: &str, content: &str| FollowupInput {
        iacuc_no: no.to_string(),
        content: content.to_string(),
    };
    let admin = actor(admin, ROLE_ADMIN_LEGACY);
    let today = erp_backend::time::today_taiwan_naive();
    let due = today + chrono::Duration::days(20);
    let later = due + chrono::Duration::days(5);

    let no_sd =
        ProtocolService::create_followups(&pool, &admin, due, &[item(&iacuc, "補延期信件")])
            .await
            .expect("no sd");
    assert_eq!(no_sd[0].outcome, FollowupOutcome::NoDirector);

    let id: Uuid = sqlx::query_scalar(
        "UPDATE protocols SET study_director_user_id = $2 WHERE iacuc_no = $1 RETURNING id",
    )
    .bind(&iacuc)
    .bind(sd)
    .fetch_one(&pool)
    .await
    .expect("assign sd");

    let results = ProtocolService::create_followups(
        &pool,
        &admin,
        due,
        &[
            item(&iacuc, "補延期信件"),
            item(&iacuc.to_lowercase(), " 更新結束日 "),
            item(&iacuc, "補延期信件"),
            item("PIG-NOPE", "x"),
        ],
    )
    .await
    .expect("create");
    let outcomes: Vec<_> = results.iter().map(|r| r.outcome).collect();
    assert_eq!(
        outcomes,
        [
            FollowupOutcome::Created,
            FollowupOutcome::Created,
            FollowupOutcome::Duplicate,
            FollowupOutcome::NotFound
        ]
    );
    assert_todo(
        &pool,
        sd,
        id,
        &format!("計畫有 2 項資料待更新（期限 {due}）"),
    )
    .await;

    let past = today - chrono::Duration::days(1);
    assert!(
        ProtocolService::create_followups(&pool, &admin, past, &[item(&iacuc, "y")])
            .await
            .is_err(),
        "期限不能早於今天"
    );
    let moved =
        ProtocolService::create_followups(&pool, &admin, later, &[item(&iacuc, "更新結束日")])
            .await
            .expect("change due");
    assert_eq!(moved[0].outcome, FollowupOutcome::DueChanged);
    assert_no_todo(&pool, pi, id, "只給負責人").await;

    let sd_actor = actor(sd, ROLE_EXPERIMENT_STAFF);
    let pi_actor = actor(pi, ROLE_PI);
    let sd_user = sd_actor.require_user().expect("sd").clone();
    let pi_user = pi_actor.require_user().expect("pi").clone();
    let open = ProtocolService::open_followups(&pool, &sd_user, id)
        .await
        .expect("open");
    assert_eq!(open.len(), 2);
    assert!(ProtocolService::open_followups(&pool, &pi_user, id)
        .await
        .expect("pi sees none")
        .is_empty());
    assert!(
        ProtocolService::complete_followup(&pool, &pi_actor, open[0].id)
            .await
            .is_err()
    );

    ProtocolService::complete_followup(&pool, &sd_actor, open[0].id)
        .await
        .expect("complete first");
    assert_todo(&pool, sd, id, "計畫有 1 項資料待更新").await;
    assert_todo(&pool, sd, id, &format!("（期限 {later}）")).await;
    // 期限過了，排程對齊時待辦改標逾期
    sqlx::query("UPDATE protocol_followups SET due_on = $2 WHERE id = $1")
        .bind(open[1].id)
        .bind(past)
        .execute(&pool)
        .await
        .expect("age");
    let svc = NotificationService::new(pool.clone());
    svc.sync_open_stage_todos().await.expect("sync");
    assert_todo(&pool, sd, id, &format!("（已逾期，期限 {past}）")).await;
    for _ in 0..2 {
        ProtocolService::complete_followup(&pool, &sd_actor, open[1].id)
            .await
            .expect("complete twice is fine");
    }
    assert_no_todo(&pool, sd, id, "全部完成").await;
}
