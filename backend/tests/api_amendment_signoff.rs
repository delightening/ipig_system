//! 變更申請的獸醫審查與召集人簽核（AD-04-01 F 版圖 5.2，2026-12-25 使用者裁定照 SOP）。
//!
//! - 主要變更：分類 → 獸醫審查 → 委員審查 → 召集人簽審查同意書 → 核准。
//! - 次要變更：分類（執行秘書核可）→ 召集人簽審查同意書 → 核准。
//! - 補件重送回到要求補件的那一關；召集人退回後委員須重新審查。
//! - 每一關只有該關的角色可以處理，且會收到通知。

mod common;

use common::TestApp;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

use erp_backend::constants::{
    ROLE_IACUC_CHAIR, ROLE_IACUC_STAFF, ROLE_PI, ROLE_REVIEWER, ROLE_VET,
};
use erp_backend::services::AuthService;

const PASSWORD: &str = "Signoff$Pw1";

struct Member {
    id: Uuid,
    token: String,
}

/// 一份已核准、有三位委員的計畫，以及一筆已提交的變更申請。
struct Case {
    app: TestApp,
    pi: Member,
    staff: Member,
    vet: Member,
    chair: Member,
    reviewers: Vec<Member>,
    amendment: Uuid,
}

async fn seed_member(app: &TestApp, role: &str) -> Member {
    let id = Uuid::new_v4();
    let email = format!("signoff-{}@test.local", &id.simple().to_string()[..12]);
    let hash = AuthService::hash_password(PASSWORD).expect("hash password");
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
           VALUES ($1, $2, $3, $4, true, true, false)"#,
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .bind(format!("signoff {role}"))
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
    let token = app.login(&email, PASSWORD).await.expect("login");
    Member { id, token }
}

impl Case {
    async fn submitted() -> Self {
        let app = TestApp::spawn().await;
        let pi = seed_member(&app, ROLE_PI).await;
        let staff = seed_member(&app, ROLE_IACUC_STAFF).await;
        let vet = seed_member(&app, ROLE_VET).await;
        let chair = seed_member(&app, ROLE_IACUC_CHAIR).await;
        let mut reviewers = Vec::new();
        for _ in 0..3 {
            reviewers.push(seed_member(&app, ROLE_REVIEWER).await);
        }

        let protocol = Uuid::new_v4();
        let unique = protocol.simple().to_string()[..12].to_string();
        sqlx::query(
            r#"INSERT INTO protocols
                 (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by, import_pending)
               VALUES ($1, $2, $3, '簽核測試計畫', 'APPROVED', $4, $4, false)"#,
        )
        .bind(protocol)
        .bind(format!("SO-{unique}"))
        .bind(format!("SOI-{unique}"))
        .bind(pi.id)
        .execute(&app.db_pool)
        .await
        .expect("insert protocol");
        sqlx::query("INSERT INTO user_protocols (user_id, protocol_id, role_in_protocol) VALUES ($1, $2, 'PI')")
            .bind(pi.id)
            .bind(protocol)
            .execute(&app.db_pool)
            .await
            .expect("link PI");
        for reviewer in &reviewers {
            sqlx::query("INSERT INTO review_assignments (id, protocol_id, reviewer_id, assigned_by) VALUES ($1, $2, $3, $4)")
                .bind(Uuid::new_v4())
                .bind(protocol)
                .bind(reviewer.id)
                .bind(staff.id)
                .execute(&app.db_pool)
                .await
                .expect("assign reviewer");
        }

        let created: Value = app
            .auth_post(
                "/api/v1/amendments",
                &json!({"protocol_id": protocol, "title": "增加採血次數", "change_items": ["PROCEDURE"]}),
                &pi.token,
            )
            .await
            .json()
            .await
            .expect("amendment json");
        let amendment = created["id"]
            .as_str()
            .and_then(|id| id.parse().ok())
            .unwrap_or_else(|| panic!("建立變更申請失敗：{created}"));
        let case = Self {
            app,
            pi,
            staff,
            vet,
            chair,
            reviewers,
            amendment,
        };
        case.ok(&case.pi, "submit", json!({})).await;
        case
    }

    async fn post(&self, who: &Member, action: &str, body: Value) -> (u16, Value) {
        let url = format!("/api/v1/amendments/{}/{action}", self.amendment);
        let res = self.app.auth_post(&url, &body, &who.token).await;
        let status = res.status().as_u16();
        (status, res.json().await.unwrap_or(Value::Null))
    }

    /// 預期成功，回傳新的狀態。
    async fn ok(&self, who: &Member, action: &str, body: Value) -> String {
        let (code, response) = self.post(who, action, body).await;
        assert_eq!(code, 200, "{action} 失敗：{response}");
        self.status().await
    }

    async fn refused(&self, who: &Member, action: &str, body: Value, why: &str) {
        let before = self.status().await;
        let (code, response) = self.post(who, action, body).await;
        assert!((400..500).contains(&code), "{why}：{code} {response}");
        assert_eq!(self.status().await, before, "{why}：狀態不應改變");
    }

    async fn status(&self) -> String {
        sqlx::query_scalar("SELECT status::text FROM amendments WHERE id = $1")
            .bind(self.amendment)
            .fetch_one(&self.app.db_pool)
            .await
            .expect("query status")
    }

    /// 三位委員都同意；回傳最後的狀態。
    async fn all_reviewers_approve(&self) -> String {
        for reviewer in &self.reviewers {
            self.ok(reviewer, "decision", decision("APPROVE", "同意"))
                .await;
        }
        self.status().await
    }

    async fn decided_reviewers(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(decision) FROM amendment_review_assignments WHERE amendment_id = $1",
        )
        .bind(self.amendment)
        .fetch_one(&self.app.db_pool)
        .await
        .expect("count decisions")
    }

    /// 這筆變更申請此刻在 `who` 的「待處理」裡，而且不在 `others` 的清單裡。
    async fn assert_waiting_on(&self, who: &Member, others: &[&Member]) {
        let waiting: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM notifications \
             WHERE related_entity_id = $1 AND kind = 'action' AND priority > 0",
        )
        .bind(self.amendment)
        .fetch_all(&self.app.db_pool)
        .await
        .expect("query todos");
        let count = waiting.iter().filter(|id| **id == who.id).count();
        assert_eq!(count, 1, "輪到的人應有一則待處理");
        for other in others {
            assert!(!waiting.contains(&other.id), "沒輪到的人不應有待處理");
        }
    }

    /// 通知在背景寫入，最多等 5 秒。
    async fn assert_notified(&self, who: &Member, status_text: &str) {
        for _ in 0..50 {
            let found: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM notifications \
                 WHERE user_id = $1 AND related_entity_id = $2 AND content LIKE '%' || $3 || '%')",
            )
            .bind(who.id)
            .bind(self.amendment)
            .bind(status_text)
            .fetch_one(&self.app.db_pool)
            .await
            .expect("query notifications");
            if found {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("沒有收到「{status_text}」通知");
    }
}

fn decision(decision: &str, comment: &str) -> Value {
    json!({"decision": decision, "comment": comment})
}

fn chair_sign() -> Value {
    json!({"decision": "APPROVE", "password": PASSWORD})
}

#[tokio::test]
#[serial]
async fn major_amendment_goes_vet_then_committee_then_chair() {
    let case = Case::submitted().await;
    case.assert_waiting_on(&case.staff, &[&case.pi, &case.vet])
        .await;
    let status = case
        .ok(&case.staff, "classify", json!({"amendment_type": "MAJOR"}))
        .await;
    assert_eq!(status, "VET_REVIEW");
    case.assert_notified(&case.vet, "待獸醫審查").await;
    case.assert_waiting_on(&case.vet, &[&case.pi, &case.staff])
        .await;

    // 獸醫審查通過前不可跳關，也沒有指派委員
    case.refused(&case.staff, "start-review", json!({}), "不得略過獸醫審查")
        .await;
    case.refused(
        &case.staff,
        "vet-review",
        decision("APPROVE", ""),
        "執行秘書不可代獸醫審查",
    )
    .await;
    let assigned: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM amendment_review_assignments WHERE amendment_id = $1",
    )
    .bind(case.amendment)
    .fetch_one(&case.app.db_pool)
    .await
    .expect("count assignments");
    assert_eq!(assigned, 0);

    // 獸醫要求修訂：意見必填，重送後直接回獸醫審查
    case.refused(
        &case.vet,
        "vet-review",
        decision("REVISION", "  "),
        "要求修訂須填意見",
    )
    .await;
    let status = case
        .ok(
            &case.vet,
            "vet-review",
            decision("REVISION", "請說明採血量"),
        )
        .await;
    assert_eq!(status, "REVISION_REQUIRED");
    case.assert_notified(&case.pi, "請說明採血量").await;
    case.assert_waiting_on(&case.pi, &[&case.vet, &case.staff])
        .await;
    case.refused(
        &case.staff,
        "status",
        json!({"to_status": "RESUBMITTED"}),
        "重送只能走提交",
    )
    .await;
    assert_eq!(case.ok(&case.pi, "submit", json!({})).await, "VET_REVIEW");

    let status = case
        .ok(&case.vet, "vet-review", decision("APPROVE", "採血量合理"))
        .await;
    assert_eq!(status, "CLASSIFIED");
    case.assert_waiting_on(&case.staff, &[&case.vet]).await;
    case.refused(
        &case.reviewers[0],
        "decision",
        decision("APPROVE", "提早投票"),
        "審查開始前不可投票",
    )
    .await;
    case.ok(&case.staff, "start-review", json!({})).await;
    case.assert_notified(&case.reviewers[0], "審查中").await;
    case.assert_waiting_on(&case.reviewers[0], &[&case.staff, &case.chair])
        .await;

    assert_eq!(case.all_reviewers_approve().await, "PENDING_CHAIR");
    case.assert_notified(&case.chair, "待召集人簽核").await;
    case.assert_waiting_on(&case.chair, &[&case.reviewers[0], &case.staff])
        .await;
    case.refused(
        &case.reviewers[0],
        "decision",
        decision("REJECT", "改票"),
        "送召集人後不可改票",
    )
    .await;

    // 只有召集人能簽，而且要密碼
    case.refused(
        &case.staff,
        "chair-decision",
        chair_sign(),
        "執行秘書不可代簽",
    )
    .await;
    case.refused(
        &case.staff,
        "status",
        json!({"to_status": "APPROVED", "remark": "直接核准"}),
        "不可用狀態選單核准",
    )
    .await;
    for body in [
        json!({"decision": "APPROVE"}),
        json!({"decision": "APPROVE", "password": "wrong"}),
    ] {
        case.refused(&case.chair, "chair-decision", body, "簽署須正確密碼")
            .await;
    }
    let status = case.ok(&case.chair, "chair-decision", chair_sign()).await;
    assert_eq!(status, "APPROVED");
    let (no, signer): (String, Uuid) = sqlx::query_as(
        "SELECT a.amendment_no, s.signer_id FROM amendments a \
         JOIN electronic_signatures s ON s.id = a.approved_signature_id WHERE a.id = $1",
    )
    .bind(case.amendment)
    .fetch_one(&case.app.db_pool)
    .await
    .expect("核准必須連到簽章");
    assert!(no.ends_with("-R01"), "核准後換發 R 編號：{no}");
    assert_eq!(signer, case.chair.id);
    case.assert_notified(&case.pi, "已核准").await;
    let open: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM notifications WHERE related_entity_id = $1 AND priority > 0",
    )
    .bind(case.amendment)
    .fetch_one(&case.app.db_pool)
    .await
    .expect("count todos");
    assert_eq!(open, 0, "核准後不應再有人待處理");
}

#[tokio::test]
#[serial]
async fn chair_return_makes_committee_review_again() {
    let case = Case::submitted().await;
    case.ok(&case.staff, "classify", json!({"amendment_type": "MAJOR"}))
        .await;
    case.ok(&case.vet, "vet-review", decision("APPROVE", ""))
        .await;
    case.ok(&case.staff, "start-review", json!({})).await;
    case.all_reviewers_approve().await;

    case.refused(
        &case.chair,
        "chair-decision",
        decision("RETURN", ""),
        "退回須填原因",
    )
    .await;
    let status = case
        .ok(
            &case.chair,
            "chair-decision",
            decision("RETURN", "動物數不符"),
        )
        .await;
    assert_eq!(status, "REVISION_REQUIRED");
    assert_eq!(case.decided_reviewers().await, 0, "委員須重新審查");
    let previous: Value = sqlx::query_scalar(
        "SELECT before_data FROM user_activity_logs \
         WHERE entity_id = $1 AND event_type = 'AMENDMENT_CHAIR_RETURN'",
    )
    .bind(case.amendment)
    .fetch_one(&case.app.db_pool)
    .await
    .expect("前一輪決定必須留在稽核");
    assert_eq!(previous["decisions"].as_array().map(Vec::len), Some(3));

    // 委員審查過的補件由執行秘書確認後重開委員審查，不必再跑獸醫
    assert_eq!(case.ok(&case.pi, "submit", json!({})).await, "RESUBMITTED");
    case.ok(&case.staff, "status", json!({"to_status": "UNDER_REVIEW"}))
        .await;
    assert_eq!(case.all_reviewers_approve().await, "PENDING_CHAIR");
    let status = case.ok(&case.chair, "chair-decision", chair_sign()).await;
    assert_eq!(status, "APPROVED");
}

#[tokio::test]
#[serial]
async fn minor_amendment_needs_chair_signature_without_vet_or_committee() {
    let case = Case::submitted().await;
    let minor = json!({"amendment_type": "MINOR", "remark": "更正錯字"});
    let status = case.ok(&case.staff, "classify", minor.clone()).await;
    assert_eq!(status, "PENDING_CHAIR");
    case.refused(
        &case.vet,
        "vet-review",
        decision("APPROVE", ""),
        "次要變更不經獸醫",
    )
    .await;

    case.ok(
        &case.chair,
        "chair-decision",
        decision("RETURN", "附件缺漏"),
    )
    .await;
    assert_eq!(case.ok(&case.pi, "submit", json!({})).await, "RESUBMITTED");
    case.refused(
        &case.staff,
        "status",
        json!({"to_status": "UNDER_REVIEW"}),
        "次要變更不送委員",
    )
    .await;
    case.ok(&case.staff, "classify", minor).await;
    let status = case.ok(&case.chair, "chair-decision", chair_sign()).await;
    assert_eq!(status, "ADMIN_APPROVED");
    let no: String = sqlx::query_scalar("SELECT amendment_no FROM amendments WHERE id = $1")
        .bind(case.amendment)
        .fetch_one(&case.app.db_pool)
        .await
        .expect("amendment no");
    assert!(no.ends_with("-C01"), "次要變更不佔 R 編號：{no}");
    case.assert_notified(&case.pi, "已核准（次要變更）").await;
}

/// 列表上的「卡在誰」要指出獸醫與召集人。
#[tokio::test]
#[serial]
async fn pending_owner_names_vet_and_chair() {
    let case = Case::submitted().await;
    let stage = || async {
        let list: Value = case
            .app
            .auth_get("/api/v1/amendments", &case.staff.token)
            .await
            .json()
            .await
            .expect("list json");
        list.as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|r| r["id"] == case.amendment.to_string())
                    .map(|r| r["pending_owner"]["stage"].clone())
            })
            .expect("列表應包含這筆變更")
    };
    case.ok(&case.staff, "classify", json!({"amendment_type": "MAJOR"}))
        .await;
    assert_eq!(stage().await, "aup_amendment_vet_review");
    case.ok(&case.vet, "vet-review", decision("APPROVE", ""))
        .await;
    case.ok(&case.staff, "start-review", json!({})).await;
    case.all_reviewers_approve().await;
    assert_eq!(stage().await, "aup_amendment_chair_sign");
}
