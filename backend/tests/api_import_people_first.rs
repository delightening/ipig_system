//! 匯入計畫時先建好主持人與聯絡人：不寄啟用信、不能登入，但計畫已掛在本人名下。

mod common;

use common::TestApp;
use serial_test::serial;
use uuid::Uuid;

use erp_backend::middleware::{ActorContext, CurrentUser};
use erp_backend::models::ImportApprovedProtocolRequest;
use erp_backend::services::protocol::contact_accounts::{ContactEntry, ContactOutcome};
use erp_backend::services::{AuthService, ProtocolService};

const SYSTEM_TEST: ActorContext = ActorContext::System {
    reason: "import_people_first",
};

fn unique() -> String {
    Uuid::new_v4().simple().to_string()[..8].to_string()
}

async fn seed_staff(app: &TestApp) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_active, must_change_password) \
         VALUES ($1, $2, 'fake', 'people staff', true, false)",
    )
    .bind(id)
    .bind(format!("people-staff-{}@test.local", unique()))
    .execute(&app.db_pool)
    .await
    .expect("insert staff");
    sqlx::query("INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = 'EXPERIMENT_STAFF'")
        .bind(id)
        .execute(&app.db_pool)
        .await
        .expect("assign role");
    id
}

fn request(sd: Uuid, pi_email: &str, contact_email: &str) -> ImportApprovedProtocolRequest {
    serde_json::from_value(serde_json::json!({
        "title": "先建人員測試",
        "pi_user_id": null,
        "study_director_user_id": sd,
        "iacuc_no": format!("PIG-{}", unique()),
        "working_content": {"basic": {
            "pi": {"name": "外部主持人", "email": pi_email, "phone": "0911222333"},
            "sponsor": {"name": "某某公司", "contact_person": "某聯絡人",
                        "contact_phone": "0922333444", "contact_email": contact_email}
        }}
    }))
    .expect("build request")
}

async fn account(app: &TestApp, email: &str) -> (Uuid, bool, String, Option<String>) {
    sqlx::query_as("SELECT id, activation_pending, display_name, phone FROM users WHERE email = $1")
        .bind(email)
        .fetch_one(&app.db_pool)
        .await
        .expect("account exists")
}

#[tokio::test]
#[serial]
async fn import_creates_people_who_cannot_log_in_yet() {
    let app = TestApp::spawn().await;
    let (importer, sd) = (seed_staff(&app).await, seed_staff(&app).await);
    let pi_email = format!("pi-{}@ext.example", unique());
    let contact_email = format!("contact-{}@ext.example", unique());

    let p = ProtocolService::import_approved(
        &app.db_pool,
        &SYSTEM_TEST,
        &request(sd, &pi_email, &contact_email),
        importer,
    )
    .await
    .expect("import");

    let (pi_id, pi_pending, _, pi_phone) = account(&app, &pi_email).await;
    let (contact_id, contact_pending, contact_name, _) = account(&app, &contact_email).await;
    assert_eq!(p.pi_user_id, pi_id, "計畫掛在主持人本人名下，不是匯入者");
    assert!(!p.pi_is_external);
    assert!(pi_pending && contact_pending);
    assert_eq!(pi_phone.as_deref(), Some("0911222333"));
    assert_eq!(contact_name, "某聯絡人");

    let members: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT user_id, role_in_protocol::text FROM user_protocols WHERE protocol_id = $1 ORDER BY 2",
    )
    .bind(p.id)
    .fetch_all(&app.db_pool)
    .await
    .expect("members");
    assert_eq!(
        members,
        vec![(contact_id, "CLIENT".into()), (pi_id, "PI".into())]
    );

    let invites: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT pi_user_id, status FROM pi_account_invites WHERE protocol_id = $1 AND sent_at IS NULL",
    )
    .bind(p.id)
    .fetch_all(&app.db_pool)
    .await
    .expect("invites");
    assert_eq!(invites.len(), 2);
    assert!(invites.iter().all(|(_, s)| s == "pending"));

    for email in [&pi_email, &contact_email] {
        assert!(
            AuthService::forgot_password(&app.db_pool, email)
                .await
                .expect("forgot")
                .is_none(),
            "尚未啟用的帳號不可用忘記密碼自行開通"
        );
        let mails: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM event_outbox WHERE payload->>'to' = $1")
                .bind(email)
                .fetch_one(&app.db_pool)
                .await
                .expect("outbox");
        assert_eq!(mails, 0, "不可寄信給尚未啟用的人");
    }
}

#[tokio::test]
#[serial]
async fn preparing_people_first_then_importing_reuses_them() {
    let app = TestApp::spawn().await;
    let (importer, sd) = (seed_staff(&app).await, seed_staff(&app).await);
    let pi_email = format!("pi-{}@ext.example", unique());
    let req = request(sd, &pi_email, &pi_email);

    let people = ProtocolService::prepare_import_people(&app.db_pool, &SYSTEM_TEST, &req)
        .await
        .expect("prepare");
    assert_eq!(people.len(), 1, "聯絡人與主持人同一信箱，只有一個帳號");
    let p = ProtocolService::import_approved(&app.db_pool, &SYSTEM_TEST, &req, importer)
        .await
        .expect("import");
    assert_eq!(p.pi_user_id, people[0].1);
}

#[tokio::test]
#[serial]
async fn delegate_can_act_while_pi_is_not_activated() {
    let app = TestApp::spawn().await;
    let (importer, sd, delegate) = (
        seed_staff(&app).await,
        seed_staff(&app).await,
        seed_staff(&app).await,
    );
    let pi_email = format!("pi-{}@ext.example", unique());
    let p = ProtocolService::import_approved(
        &app.db_pool,
        &SYSTEM_TEST,
        &request(sd, &pi_email, &pi_email),
        importer,
    )
    .await
    .expect("import");

    let actor = ActorContext::User(CurrentUser {
        id: sd,
        email: "sd@test.local".into(),
        roles: vec!["EXPERIMENT_STAFF".into()],
        permissions: vec![],
        jti: String::new(),
        exp: 0,
        impersonated_by: None,
    });
    ProtocolService::authorize_pi_delegate(&app.db_pool, &actor, p.id, delegate, None, None)
        .await
        .expect("主持人還不能登入時，SD 可核准代理人");
    ProtocolService::revoke_pi_delegate(&app.db_pool, &actor, p.id, None)
        .await
        .expect("revoke");

    sqlx::query("UPDATE users SET activation_pending = false WHERE id = $1")
        .bind(p.pi_user_id)
        .execute(&app.db_pool)
        .await
        .expect("activate");
    ProtocolService::authorize_pi_delegate(&app.db_pool, &actor, p.id, delegate, None, None)
        .await
        .expect_err("主持人能登入後就由本人處理");
}

#[tokio::test]
#[serial]
async fn staff_email_blocks_pi_but_only_skips_contact() {
    let app = TestApp::spawn().await;
    let (importer, sd) = (seed_staff(&app).await, seed_staff(&app).await);
    let staff_email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(importer)
        .fetch_one(&app.db_pool)
        .await
        .expect("staff email");

    let blocked = request(sd, &staff_email, "");
    ProtocolService::import_approved(&app.db_pool, &SYSTEM_TEST, &blocked, importer)
        .await
        .expect_err("主持人信箱屬於員工時不可自動掛上");
    let imported: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM protocols WHERE iacuc_no = $1")
        .bind(&blocked.iacuc_no)
        .fetch_one(&app.db_pool)
        .await
        .expect("count");
    assert_eq!(imported, 0, "人員建立失敗時計畫不得匯入");

    let pi_email = format!("pi-{}@ext.example", unique());
    let p = ProtocolService::import_approved(
        &app.db_pool,
        &SYSTEM_TEST,
        &request(sd, &pi_email, &staff_email),
        importer,
    )
    .await
    .expect("聯絡人是員工時照常匯入");
    let staff_is_member: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM user_protocols WHERE protocol_id = $1 AND user_id = $2)",
    )
    .bind(p.id)
    .bind(importer)
    .fetch_one(&app.db_pool)
    .await
    .expect("member");
    assert!(!staff_is_member, "員工不因聯絡人身分取得額外權限");
}

#[tokio::test]
#[serial]
async fn contacts_can_be_added_to_already_imported_plans() {
    let app = TestApp::spawn().await;
    let (importer, sd) = (seed_staff(&app).await, seed_staff(&app).await);
    let mut plans = Vec::new();
    for _ in 0..2 {
        let pi_email = format!("pi-{}@ext.example", unique());
        let req = request(sd, &pi_email, "");
        ProtocolService::import_approved(&app.db_pool, &SYSTEM_TEST, &req, importer)
            .await
            .expect("import");
        plans.push(req.iacuc_no);
    }
    let email = format!("contact-{}@ext.example", unique());
    let entries = |plans: &[String]| -> Vec<ContactEntry> {
        plans
            .iter()
            .map(|no| {
                serde_json::from_value(serde_json::json!({
                    "iacuc_no": no, "name": "補建聯絡人", "email": email, "phone": "0933"
                }))
                .expect("entry")
            })
            .collect()
    };
    let expected = vec![ContactOutcome::Created, ContactOutcome::Linked];

    // 有一列找不到計畫：整份不寫
    let mut bad = plans.clone();
    bad.push("PIG-不存在".into());
    ProtocolService::add_contact_accounts(&app.db_pool, &SYSTEM_TEST, entries(&bad))
        .await
        .expect_err("找不到計畫");

    // 預覽不寫入，且結果與寫入時一致
    let preview = ProtocolService::preview_contact_accounts(&app.db_pool, entries(&plans))
        .await
        .expect("preview");
    assert_eq!(preview, expected);
    let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE email = $1")
        .bind(&email)
        .fetch_one(&app.db_pool)
        .await
        .expect("count");
    assert_eq!(before, 0, "失敗的名單與預覽都不留下帳號");

    let applied =
        ProtocolService::add_contact_accounts(&app.db_pool, &SYSTEM_TEST, entries(&plans))
            .await
            .expect("apply");
    assert_eq!(applied, expected);
    let (id, pending, name, _) = account(&app, &email).await;
    assert!(pending, "啟用前不能登入");
    assert_eq!(name, "補建聯絡人");
    let (links, invites, mails): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM user_protocols WHERE user_id = $1 AND role_in_protocol = 'CLIENT'), \
                (SELECT COUNT(*) FROM pi_account_invites WHERE pi_user_id = $1 AND status = 'pending'), \
                (SELECT COUNT(*) FROM event_outbox WHERE payload->>'to' = $2)",
    )
    .bind(id)
    .bind(&email)
    .fetch_one(&app.db_pool)
    .await
    .expect("counts");
    assert_eq!((links, invites, mails), (2, 2, 0));

    let again = ProtocolService::add_contact_accounts(&app.db_pool, &SYSTEM_TEST, entries(&plans))
        .await
        .expect("rerun");
    assert_eq!(again, vec![ContactOutcome::AlreadyMember; 2], "可重跑");
}
