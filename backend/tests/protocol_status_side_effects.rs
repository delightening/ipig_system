//! 計畫狀態變更的行為基準（characterization tests）。
//!
//! 每次變更狀態，除了狀態本身還會發編號、指派委員與獸醫、建立或停用客戶，並寫活動歷程與稽核。
//! 整理 `ProtocolService::change_status_tx` 之前先把這些結果記下來；整理的 PR 不得修改這裡的預期值。
//!
//! 哪些轉移合法、簽章、雙簽與動物守門已有專檔（`api_workflow_stage_rules`、
//! `api_protocol_approve_signature_guard`、`api_protocol_closure_dual_sign`、
//! `api_protocol_close_animal_guard`、`api_admin_reject_soft_delete`），這裡不重複。

mod common;

use common::TestApp;
use erp_backend::middleware::ActorContext;
use erp_backend::models::{ChangeStatusRequest, Protocol, ProtocolStatus};
use erp_backend::services::ProtocolService;
use erp_backend::AppError;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

const ACTOR: ActorContext = ActorContext::System {
    reason: "protocol_status_side_effects_test",
};

async fn seed_user(app: &TestApp, name: &str, role: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
           VALUES ($1, $2, 'fake', $3, true, true, false)"#,
    )
    .bind(id)
    .bind(format!("effects-{}@test.local", id.simple()))
    .bind(name)
    .execute(&app.db_pool)
    .await
    .expect("insert user");
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = $2",
    )
    .bind(id)
    .bind(role)
    .execute(&app.db_pool)
    .await
    .expect("assign role");
    id
}

/// PI 與 SD 各一人的計畫；`iacuc_no` 為 `None` 表示還沒有任何編號。
async fn seed_protocol(app: &TestApp, status: ProtocolStatus, iacuc_no: Option<&str>) -> Uuid {
    let pi = seed_user(app, "主持人", "PI").await;
    let sd = seed_user(app, "負責人", "EXPERIMENT_STAFF").await;
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO protocols
             (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by, study_director_user_id)
           VALUES ($1, $2, $3, '狀態變更基準', $4, $5, $5, $6)"#,
    )
    .bind(id)
    .bind(format!("FX-{}", &id.simple().to_string()[..12]))
    .bind(iacuc_no)
    .bind(status)
    .bind(pi)
    .bind(sd)
    .execute(&app.db_pool)
    .await
    .expect("insert protocol");
    id
}

fn to(to_status: ProtocolStatus) -> ChangeStatusRequest {
    ChangeStatusRequest {
        to_status,
        remark: None,
        reviewer_ids: None,
        vet_id: None,
    }
}

async fn change(app: &TestApp, id: Uuid, req: ChangeStatusRequest) -> Result<Protocol, AppError> {
    ProtocolService::change_status(&app.db_pool, &ACTOR, id, &req).await
}

/// 一筆活動歷程：(類型, 原值, 新值, 對象名稱, 備註)
type Activity = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// 取出並清掉這份計畫目前的活動歷程，讓每一步只看到自己新增的。
/// 同一筆交易內 `created_at` 相同，所以依內容排序。
async fn take_activities(app: &TestApp, id: Uuid) -> Vec<Activity> {
    let mut rows: Vec<Activity> = sqlx::query_as(
        "DELETE FROM protocol_activities WHERE protocol_id = $1 \
         RETURNING activity_type::text, from_value, to_value, target_entity_name, remark",
    )
    .bind(id)
    .fetch_all(&app.db_pool)
    .await
    .expect("activities");
    rows.sort();
    rows
}

fn activity(
    kind: &str,
    from: Option<&str>,
    to: Option<&str>,
    target: Option<&str>,
    remark: Option<&str>,
) -> Activity {
    let own = |v: Option<&str>| v.map(str::to_string);
    (
        kind.to_string(),
        own(from),
        own(to),
        own(target),
        own(remark),
    )
}

/// 這份計畫的稽核事件，依寫入順序。稽核紀錄不可刪除，`skip` 是前面已看過的筆數。
async fn audit_events(app: &TestApp, id: Uuid, skip: usize) -> Vec<String> {
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT event_type FROM user_activity_logs \
         WHERE entity_type = 'protocol' AND entity_id = $1 ORDER BY created_at",
    )
    .bind(id)
    .fetch_all(&app.db_pool)
    .await
    .expect("audit events");
    events.into_iter().skip(skip).collect()
}

/// 客戶是否啟用；`None` 表示沒有這個客戶。
async fn customer_active(app: &TestApp, code: &str) -> Vec<bool> {
    sqlx::query_scalar(
        "SELECT is_active FROM partners WHERE partner_type = 'customer' AND code = $1",
    )
    .bind(code)
    .fetch_all(&app.db_pool)
    .await
    .expect("customer")
}

async fn add_comment(app: &TestApp, id: Uuid, reviewer: Uuid) {
    sqlx::query(
        "INSERT INTO review_comments (id, protocol_id, reviewer_id, content) \
         VALUES (gen_random_uuid(), $1, $2, '同意')",
    )
    .bind(id)
    .bind(reviewer)
    .execute(&app.db_pool)
    .await
    .expect("insert comment");
}

async fn add_signature(app: &TestApp, id: Uuid, signer: Uuid) {
    sqlx::query(
        "INSERT INTO electronic_signatures \
           (entity_type, entity_id, signer_id, signature_type, content_hash, signature_data, meaning) \
         VALUES ('protocol', $1, $2, 'APPROVE', 'h', 's', 'APPROVE')",
    )
    .bind(id.to_string())
    .bind(signer)
    .execute(&app.db_pool)
    .await
    .expect("insert signature");
}

/// 從已提交走到結案，逐步核對編號、指派、客戶、活動歷程與稽核。
#[tokio::test]
#[serial]
async fn every_step_from_submission_to_closure() {
    let app = TestApp::spawn().await;
    let vet = seed_user(&app, "指定獸醫", "VET").await;
    let mut reviewers = Vec::new();
    for name in ["委員甲", "委員乙", "委員丙"] {
        reviewers.push(seed_user(&app, name, "REVIEWER").await);
    }
    let id = seed_protocol(&app, ProtocolStatus::Submitted, None).await;

    // 行政預審：還沒有編號就發 APIG
    let p = change(&app, id, to(ProtocolStatus::PreReview))
        .await
        .expect("pre review");
    let apig = p.iacuc_no.expect("APIG no");
    assert!(apig.starts_with("APIG-"), "{apig}");
    assert_eq!(p.application_no, None);
    assert_eq!(
        take_activities(&app, id).await,
        [activity(
            "STATUS_CHANGED",
            Some("SUBMITTED"),
            Some("PRE_REVIEW"),
            None,
            None
        )]
    );
    assert_eq!(audit_events(&app, id, 0).await, ["PROTOCOL_STATUS_CHANGE"]);

    // 獸醫審查：指派指定的獸醫，編號不變
    let mut req = to(ProtocolStatus::VetReview);
    req.vet_id = Some(vet);
    req.remark = Some("請獸醫審查".to_string());
    let p = change(&app, id, req).await.expect("vet review");
    assert_eq!(p.iacuc_no.as_deref(), Some(apig.as_str()));
    let assigned: Vec<Uuid> =
        sqlx::query_scalar("SELECT vet_id FROM vet_review_assignments WHERE protocol_id = $1")
            .bind(id)
            .fetch_all(&app.db_pool)
            .await
            .expect("vet assignment");
    assert_eq!(assigned, [vet]);
    assert_eq!(
        take_activities(&app, id).await,
        [
            activity(
                "STATUS_CHANGED",
                Some("PRE_REVIEW"),
                Some("VET_REVIEW"),
                None,
                Some("請獸醫審查")
            ),
            activity(
                "VET_ASSIGNED",
                None,
                None,
                Some("Vet"),
                Some(&format!("Assigned vet reviewer {vet}"))
            ),
        ]
    );
    assert_eq!(
        audit_events(&app, id, 1).await,
        ["PROTOCOL_STATUS_CHANGE", "PROTOCOL_VET_ASSIGN"]
    );

    // 正式審查：指派三位委員，備註改寫成委員名單（請求帶的備註不保留）
    let send_to_reviewers = || {
        let mut req = to(ProtocolStatus::UnderReview);
        req.reviewer_ids = Some(reviewers.clone());
        req.remark = Some("這段不會留下".to_string());
        req
    };
    // 獸醫還沒送出意見（委員的意見、上一輪的獸醫意見都不算），不能送委員審查
    add_comment(&app, id, reviewers[0]).await;
    add_comment(&app, id, vet).await;
    sqlx::query("UPDATE review_comments SET created_at = now() - interval '1 day' WHERE protocol_id = $1 AND reviewer_id = $2")
        .bind(id)
        .bind(vet)
        .execute(&app.db_pool)
        .await
        .expect("previous round comment");
    assert_error(
        change(&app, id, send_to_reviewers()).await,
        "獸醫師尚未送出審查意見，不能送委員審查；沒有意見時也請獸醫師送出「無意見」",
    );
    add_comment(&app, id, vet).await;
    change(&app, id, send_to_reviewers())
        .await
        .expect("under review");
    let mut assigned: Vec<Uuid> = sqlx::query_scalar(
        "SELECT reviewer_id FROM review_assignments \
         WHERE protocol_id = $1 AND is_primary_reviewer AND review_stage = 'UNDER_REVIEW'",
    )
    .bind(id)
    .fetch_all(&app.db_pool)
    .await
    .expect("reviewers");
    assigned.sort();
    let mut expected = reviewers.clone();
    expected.sort();
    assert_eq!(assigned, expected);

    let extra: Value = sqlx::query_scalar(
        "SELECT extra_data FROM protocol_activities \
         WHERE protocol_id = $1 AND activity_type = 'REVIEWER_ASSIGNED'",
    )
    .bind(id)
    .fetch_one(&app.db_pool)
    .await
    .expect("extra data");
    let listed = extra["reviewers"].as_array().expect("reviewers");
    assert_eq!(listed.len(), 3);
    assert!(listed.contains(&json!({"id": reviewers[0], "name": "委員甲"})));

    let acts = take_activities(&app, id).await;
    assert_eq!(acts.len(), 2);
    let (kind, from, value, _, remark) = &acts[0];
    assert_eq!(
        (kind.as_str(), from.as_deref(), value.as_deref()),
        ("REVIEWER_ASSIGNED", None, Some("指派 3 位審查委員"))
    );
    assert_names(remark, "審查委員：");
    let (kind, from, value, _, remark) = &acts[1];
    assert_eq!(
        (kind.as_str(), from.as_deref(), value.as_deref()),
        ("STATUS_CHANGED", Some("VET_REVIEW"), Some("UNDER_REVIEW"))
    );
    assert_names(remark, "指派審查委員：");
    assert_eq!(
        audit_events(&app, id, 3).await,
        ["PROTOCOL_STATUS_CHANGE", "PROTOCOL_REVIEWER_ASSIGN"]
    );

    // 核准前每位委員都要表示意見；錯誤訊息只列出還沒表示的人
    add_signature(&app, id, reviewers[0]).await;
    add_comment(&app, id, reviewers[0]).await;
    add_comment(&app, id, reviewers[1]).await;
    assert_error(
        change(&app, id, to(ProtocolStatus::Approved)).await,
        "以下審查委員尚未發表意見，無法核准：委員丙",
    );
    add_comment(&app, id, reviewers[2]).await;

    // 附條件核准：換發 PIG 編號、保留申請編號、建立客戶
    let p = change(&app, id, to(ProtocolStatus::ApprovedWithConditions))
        .await
        .expect("approve with conditions");
    let pig = p.iacuc_no.expect("PIG no");
    assert!(pig.starts_with("PIG-"), "{pig}");
    assert_eq!(p.application_no.as_deref(), Some(apig.as_str()));
    assert_eq!(customer_active(&app, &pig).await, [true]);

    // 轉正式核准、暫停、恢復：編號不變，不重複建立客戶，暫停期間客戶仍啟用
    for next in [
        ProtocolStatus::Approved,
        ProtocolStatus::Suspended,
        ProtocolStatus::Approved,
    ] {
        let p = change(&app, id, to(next)).await.expect("next status");
        assert_eq!(p.iacuc_no.as_deref(), Some(pig.as_str()));
        assert_eq!(p.application_no.as_deref(), Some(apig.as_str()));
        assert_eq!(customer_active(&app, &pig).await, [true]);
    }
    let kinds: Vec<String> = take_activities(&app, id)
        .await
        .into_iter()
        .map(|a| a.0)
        .collect();
    assert_eq!(
        kinds,
        [
            "APPROVED",
            "APPROVED",
            "APPROVED_WITH_CONDITIONS",
            "SUSPENDED"
        ]
    );
    assert_eq!(
        audit_events(&app, id, 5).await,
        [
            "PROTOCOL_APPROVE_CONDITIONAL",
            "PROTOCOL_APPROVE",
            "PROTOCOL_SUSPEND",
            "PROTOCOL_APPROVE"
        ]
    );

    // 沒有雙簽的結案：系統或管理員必填理由，並另外留一筆繞過紀錄；客戶停用
    assert_error(
        change(&app, id, to(ProtocolStatus::Closed)).await,
        "繞過結案雙簽必須填寫理由（將留存於稽核紀錄）",
    );
    let mut req = to(ProtocolStatus::Closed);
    req.remark = Some(" 負責人已離職 ".to_string());
    change(&app, id, req).await.expect("close");
    assert_eq!(customer_active(&app, &pig).await, [false]);
    let extra: Value = sqlx::query_scalar(
        "SELECT extra_data FROM protocol_activities \
         WHERE protocol_id = $1 AND activity_type = 'STATUS_CHANGED'",
    )
    .bind(id)
    .fetch_one(&app.db_pool)
    .await
    .expect("override extra");
    assert_eq!(
        extra,
        json!({
            "closure_override": true, "reason": "負責人已離職",
            "had_pi_signature": false, "had_sd_signature": false
        })
    );
    assert_eq!(
        take_activities(&app, id).await,
        [
            activity(
                "CLOSED",
                Some("APPROVED"),
                Some("CLOSED"),
                None,
                Some(" 負責人已離職 ")
            ),
            activity(
                "STATUS_CHANGED",
                Some("APPROVED"),
                Some("CLOSED"),
                None,
                Some("管理員繞過結案雙簽：負責人已離職")
            ),
        ]
    );
    assert_eq!(
        audit_events(&app, id, 9).await,
        ["PROTOCOL_CLOSE_ADMIN_OVERRIDE", "PROTOCOL_CLOSE"]
    );
}

/// 委員名單由資料庫查出，順序不固定，只核對開頭與三個姓名。
fn assert_names(remark: &Option<String>, prefix: &str) {
    let list = remark
        .as_deref()
        .and_then(|r| r.strip_prefix(prefix))
        .expect("委員名單");
    let mut names: Vec<&str> = list.split('、').collect();
    names.sort_unstable();
    let mut expected = ["委員甲", "委員乙", "委員丙"];
    expected.sort_unstable();
    assert_eq!(names, expected);
}

fn assert_error(result: Result<Protocol, AppError>, message: &str) {
    match result {
        Err(AppError::BusinessRule(m) | AppError::Validation(m)) => assert_eq!(m, message),
        other => panic!("應為「{message}」，實得 {other:?}"),
    }
}

/// 條件不足時的訊息與先後順序；被擋下的請求不留下任何痕跡。
#[tokio::test]
#[serial]
async fn rejected_changes_report_the_first_missing_condition_and_leave_no_trace() {
    use ProtocolStatus::*;
    let app = TestApp::spawn().await;
    let a = seed_user(&app, "委員甲", "REVIEWER").await;
    let b = seed_user(&app, "委員乙", "REVIEWER").await;
    let c = seed_user(&app, "委員丙", "REVIEWER").await;
    const THREE: &str = "必須選擇 3 位不同的審查委員";
    const NEEDS_SD: &str = "進入審查前必須指派計劃負責人（Study Director）";

    let under_review = |ids: Option<Vec<Uuid>>| ChangeStatusRequest {
        reviewer_ids: ids,
        ..to(UnderReview)
    };
    let not_a_vet = || ChangeStatusRequest {
        vet_id: Some(a),
        ..to(VetReview)
    };
    // (來源, 請求, 有沒有 SD, 訊息)
    let cases = [
        (VetReview, under_review(None), false, "必須選擇審查委員"),
        (VetReview, under_review(Some(vec![a, b])), false, THREE),
        (VetReview, under_review(Some(vec![a, b, b])), true, THREE),
        (
            VetReview,
            under_review(Some(vec![a, b, c])),
            false,
            NEEDS_SD,
        ),
        (PreReview, not_a_vet(), false, NEEDS_SD),
        (PreReview, not_a_vet(), true, "指定的使用者不具有獸醫師角色"),
        (
            UnderReview,
            to(Approved),
            true,
            "尚未指派審查委員，無法核准",
        ),
        (Deferred, to(Closed), true, "延後審議的計畫結案必須填寫理由"),
    ];
    for (from, req, has_sd, message) in cases {
        let id = seed_protocol(&app, from, Some(&format!("FX-{}", Uuid::new_v4().simple()))).await;
        if !has_sd {
            sqlx::query("UPDATE protocols SET study_director_user_id = NULL WHERE id = $1")
                .bind(id)
                .execute(&app.db_pool)
                .await
                .expect("remove SD");
        }
        assert_error(change(&app, id, req).await, message);

        let status: ProtocolStatus =
            sqlx::query_scalar("SELECT status FROM protocols WHERE id = $1")
                .bind(id)
                .fetch_one(&app.db_pool)
                .await
                .expect("status");
        assert_eq!(status, from, "{message}");
        assert!(take_activities(&app, id).await.is_empty(), "{message}");
        assert!(audit_events(&app, id, 0).await.is_empty(), "{message}");
    }
}

/// 核准時無法建立客戶就不能核准：要回錯，且狀態與紀錄都維持原樣。
///
/// 只記警告的話，資料庫錯誤會讓整筆交易作廢，畫面卻顯示核准成功；代碼被供應商占用時
/// 則會核准成功但沒有客戶。
#[tokio::test]
#[serial]
async fn approval_fails_visibly_when_customer_cannot_be_created() {
    let app = TestApp::spawn().await;
    let pig = format!("PIG-{}", &Uuid::new_v4().simple().to_string()[..8]);
    let id = seed_protocol(&app, ProtocolStatus::VetReview, Some(&pig)).await;
    let mut reviewers = Vec::new();
    for name in ["委員甲", "委員乙", "委員丙"] {
        reviewers.push(seed_user(&app, name, "REVIEWER").await);
    }
    let mut req = to(ProtocolStatus::UnderReview);
    req.reviewer_ids = Some(reviewers.clone());
    let vet = seed_user(&app, "獸醫", "VET").await;
    add_comment(&app, id, vet).await;
    change(&app, id, req).await.expect("under review");
    for reviewer in &reviewers {
        add_comment(&app, id, *reviewer).await;
    }
    add_signature(&app, id, reviewers[0]).await;
    take_activities(&app, id).await;
    let audits = audit_events(&app, id, 0).await.len();

    // 資料庫錯誤：用只針對這個代碼的 trigger 模擬
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "CREATE FUNCTION test_reject_partner() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN RAISE EXCEPTION 'simulated failure'; END $$; \
         CREATE TRIGGER test_reject_partner BEFORE INSERT ON partners \
         FOR EACH ROW WHEN (NEW.code = '{pig}') EXECUTE FUNCTION test_reject_partner();"
    )))
    .execute(&app.db_pool)
    .await
    .expect("create trigger");
    let result = change(&app, id, to(ProtocolStatus::Approved)).await;
    sqlx::raw_sql(
        "DROP TRIGGER test_reject_partner ON partners; DROP FUNCTION test_reject_partner();",
    )
    .execute(&app.db_pool)
    .await
    .expect("drop trigger");
    assert_unchanged(&app, id, audits).await;
    assert!(
        matches!(result, Err(AppError::Database(_))),
        "資料庫錯誤必須回給使用者，實得：{:?}",
        result.map(|p| p.status)
    );

    // 代碼已被供應商使用
    sqlx::query(
        "INSERT INTO partners (id, partner_type, code, name) \
         VALUES (gen_random_uuid(), 'supplier', $1, '占用代碼的供應商')",
    )
    .bind(&pig)
    .execute(&app.db_pool)
    .await
    .expect("insert supplier");
    assert_error(
        change(&app, id, to(ProtocolStatus::Approved)).await,
        &format!("無法建立計畫客戶：代碼「{pig}」已被其他往來對象使用，請先更正該筆資料"),
    );
    assert_unchanged(&app, id, audits).await;
}

async fn assert_unchanged(app: &TestApp, id: Uuid, audits: usize) {
    let status: ProtocolStatus = sqlx::query_scalar("SELECT status FROM protocols WHERE id = $1")
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("status");
    assert_eq!(status, ProtocolStatus::UnderReview);
    assert_eq!(take_activities(app, id).await, []);
    assert_eq!(audit_events(app, id, audits).await, Vec::<String>::new());
}
