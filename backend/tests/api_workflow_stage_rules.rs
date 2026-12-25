//! 流程關卡規則（2026-12-24 盤點 A4、A5、A6、B5、B6、B7、B8）。
//!
//! - 補件重送只能回到要求補件的那一關；送審與重送只能走送審端點。
//! - 已提交只能進行政預審，不得跳關。
//! - 補件中的計畫未經重送直接改回審查，必填理由。
//! - 沒有計劃負責人（SD）不得進入審查；送審後仍可由執行秘書補指派。
//! - 變更申請的核准／否決不得繞過還沒決定的委員；無委員可決定時由召集人簽署。
//! - 動物不得直接改成死亡狀態、只能分配到已核准的計畫、分配後清掉預約。

mod common;

use common::TestApp;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

use erp_backend::constants::{
    ROLE_EXPERIMENT_STAFF, ROLE_IACUC_CHAIR, ROLE_IACUC_STAFF, ROLE_PI, ROLE_REVIEWER, ROLE_VET,
};
use erp_backend::services::AuthService;

const PASSWORD: &str = "StageRule$Pw1";

async fn seed_user(app: &TestApp, role: &str) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let email = format!("stage-{}@test.local", &id.simple().to_string()[..12]);
    let hash = AuthService::hash_password(PASSWORD).expect("hash password");
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
           VALUES ($1, $2, $3, $4, true, true, false)"#,
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .bind(format!("stage {role}"))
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
    (id, email)
}

async fn login(app: &TestApp, email: &str) -> String {
    app.login(email, PASSWORD).await.expect("login")
}

async fn seed_protocol(app: &TestApp, status: &str, pi: Uuid, sd: Option<Uuid>) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let unique = &id.simple().to_string()[..12];
    let iacuc_no = format!("SG-{unique}");
    sqlx::query(
        r#"INSERT INTO protocols
             (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by,
              study_director_user_id, import_pending)
           VALUES ($1, $2, $3, '關卡規則測試計畫', $4::protocol_status, $5, $5, $6, false)"#,
    )
    .bind(id)
    .bind(format!("STAGE-{unique}"))
    .bind(&iacuc_no)
    .bind(status)
    .bind(pi)
    .bind(sd)
    .execute(&app.db_pool)
    .await
    .expect("insert protocol");
    (id, iacuc_no)
}

async fn protocol_status(app: &TestApp, id: Uuid) -> String {
    sqlx::query_scalar("SELECT status::text FROM protocols WHERE id = $1")
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("query protocol status")
}

#[tokio::test]
#[serial]
async fn resubmitted_protocol_returns_to_the_stage_that_asked() {
    let app = TestApp::spawn().await;
    // 進入獸醫審查會自動指派獸醫，全新資料庫沒有獸醫帳號
    seed_user(&app, ROLE_VET).await;
    let (pi, pi_email) = seed_user(&app, ROLE_PI).await;
    let (sd, _) = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let (staff_id, staff_email) = seed_user(&app, ROLE_IACUC_STAFF).await;
    let staff = login(&app, &staff_email).await;
    let pi_token = login(&app, &pi_email).await;

    for (from, expected, skipped) in [
        ("PRE_REVIEW_REVISION_REQUIRED", "PRE_REVIEW", "VET_REVIEW"),
        ("VET_REVISION_REQUIRED", "VET_REVIEW", "PRE_REVIEW"),
    ] {
        let (id, _) = seed_protocol(&app, from, pi, Some(sd)).await;
        let url = format!("/api/v1/protocols/{id}/status");
        let content = json!({"basic": {"study_title": "補件測試", "project_type": ["1"]}});
        sqlx::query("UPDATE protocols SET working_content = $2 WHERE id = $1")
            .bind(id)
            .bind(&content)
            .execute(&app.db_pool)
            .await
            .expect("set content");

        let res = app
            .auth_post(&url, &json!({"to_status": "RESUBMITTED"}), &staff)
            .await;
        assert!(res.status().is_client_error(), "不得從狀態選單重送");
        assert_eq!(protocol_status(&app, id).await, from);

        let submit_url = format!("/api/v1/protocols/{id}/submit");
        let res = app.auth_post(&submit_url, &json!({}), &pi_token).await;
        assert!(
            res.status().is_success(),
            "{from} 應可重送，實得 {}",
            res.status()
        );
        let snapshot: Value = sqlx::query_scalar(
            "SELECT content_snapshot FROM protocol_versions WHERE protocol_id = $1",
        )
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("重送必須保存版本快照");
        assert_eq!(snapshot, content);

        let detail: Value = app
            .auth_get(&format!("/api/v1/protocols/{id}"), &staff)
            .await
            .json()
            .await
            .expect("protocol json");
        assert_eq!(detail["resubmitted_return_stage"], expected);

        for wrong in [skipped, "UNDER_REVIEW"] {
            let body = json!({"to_status": wrong, "reviewer_ids": [pi, sd, staff_id]});
            let res = app.auth_post(&url, &body, &staff).await;
            assert!(
                res.status().is_client_error(),
                "{from} 重送後不得跳到 {wrong}"
            );
            assert_eq!(protocol_status(&app, id).await, "RESUBMITTED");
        }

        let res = app
            .auth_post(&url, &json!({"to_status": expected}), &staff)
            .await;
        assert!(
            res.status().is_success(),
            "{from} 重送後應可回到 {expected}"
        );
        assert_eq!(protocol_status(&app, id).await, expected);
    }
}

/// 送審端點以外的捷徑都要擋下，且狀態與版本快照不變。
#[tokio::test]
#[serial]
async fn submission_and_review_stages_cannot_be_skipped() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let (pi, _) = seed_user(&app, ROLE_PI).await;
    let (sd, _) = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let (reviewer, _) = seed_user(&app, ROLE_REVIEWER).await;

    for (from, to) in [
        ("DRAFT", "SUBMITTED"),
        ("DRAFT", "RESUBMITTED"),
        ("REVISION_REQUIRED", "RESUBMITTED"),
        ("SUBMITTED", "VET_REVIEW"),
        ("SUBMITTED", "UNDER_REVIEW"),
        ("PRE_REVIEW", "UNDER_REVIEW"),
        ("UNDER_REVIEW", "DRAFT"),
    ] {
        let (id, _) = seed_protocol(&app, from, pi, Some(sd)).await;
        let body = json!({"to_status": to, "reviewer_ids": [pi, sd, reviewer], "remark": "捷徑"});
        let res = app
            .auth_post(&format!("/api/v1/protocols/{id}/status"), &body, &admin)
            .await;
        assert!(
            res.status().is_client_error(),
            "{from} → {to} 應被拒絕，實得 {}",
            res.status()
        );
        assert_eq!(protocol_status(&app, id).await, from);
    }
}

#[tokio::test]
#[serial]
async fn withdrawing_a_revision_request_requires_a_reason() {
    let app = TestApp::spawn().await;
    seed_user(&app, ROLE_VET).await;
    let (pi, _) = seed_user(&app, ROLE_PI).await;
    let (sd, _) = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let (_, staff_email) = seed_user(&app, ROLE_IACUC_STAFF).await;
    let staff = login(&app, &staff_email).await;

    for (from, to) in [
        ("PRE_REVIEW_REVISION_REQUIRED", "PRE_REVIEW"),
        ("VET_REVISION_REQUIRED", "VET_REVIEW"),
    ] {
        let (id, _) = seed_protocol(&app, from, pi, Some(sd)).await;
        let url = format!("/api/v1/protocols/{id}/status");
        for body in [
            json!({"to_status": to}),
            json!({"to_status": to, "remark": "  "}),
        ] {
            let res = app.auth_post(&url, &body, &staff).await;
            assert!(res.status().is_client_error(), "{from} 未填理由不得改回");
            assert_eq!(protocol_status(&app, id).await, from);
        }

        let body = json!({"to_status": to, "remark": "誤按退件"});
        let res = app.auth_post(&url, &body, &staff).await;
        assert!(
            res.status().is_success(),
            "{from} 填理由後應可改回，實得 {}",
            res.status()
        );
        let remark: Option<String> = sqlx::query_scalar(
            "SELECT remark FROM protocol_activities \
             WHERE protocol_id = $1 AND from_value = $2 AND to_value = $3",
        )
        .bind(id)
        .bind(from)
        .bind(to)
        .fetch_one(&app.db_pool)
        .await
        .expect("query activity");
        assert_eq!(remark.as_deref(), Some("誤按退件"), "理由須留在活動歷程");
    }
}

#[tokio::test]
#[serial]
async fn review_requires_study_director_and_staff_can_assign_one_after_submission() {
    let app = TestApp::spawn().await;
    // 進入獸醫審查會自動指派獸醫，全新資料庫沒有獸醫帳號
    seed_user(&app, ROLE_VET).await;
    let (pi, pi_email) = seed_user(&app, ROLE_PI).await;
    let (sd, _) = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let (sd2, _) = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let (_, staff_email) = seed_user(&app, ROLE_IACUC_STAFF).await;
    let staff = login(&app, &staff_email).await;
    let pi_token = login(&app, &pi_email).await;
    let (id, _) = seed_protocol(&app, "SUBMITTED", pi, None).await;
    let status_url = format!("/api/v1/protocols/{id}/status");
    let url = format!("/api/v1/protocols/{id}");

    let pre_review = json!({"to_status": "PRE_REVIEW"});
    let res = app.auth_post(&status_url, &pre_review, &staff).await;
    assert!(res.status().is_client_error(), "沒有 SD 不得進入行政預審");
    assert_eq!(protocol_status(&app, id).await, "SUBMITTED");

    let res = app
        .auth_get("/api/v1/protocols/assignable-users", &staff)
        .await;
    assert_eq!(res.status(), 200, "執秘須取得到人員名單才能補指派");

    let assign = json!({"study_director_user_id": sd});
    let res = app.auth_put(&url, &assign, &pi_token).await;
    assert!(res.status().is_client_error(), "PI 不得指派他人為 SD");
    let mixed = json!({"study_director_user_id": sd, "title": "偷改標題"});
    let res = app.auth_put(&url, &mixed, &staff).await;
    assert!(res.status().is_client_error(), "不得藉補指派修改內容");

    let res = app.auth_put(&url, &assign, &staff).await;
    assert!(
        res.status().is_success(),
        "執秘應可補指派 SD，實得 {}",
        res.status()
    );
    let res = app
        .auth_put(&url, &json!({"study_director_user_id": sd2}), &staff)
        .await;
    assert!(res.status().is_client_error(), "例外只適用首次指派");

    let res = app.auth_post(&status_url, &pre_review, &staff).await;
    assert!(res.status().is_success(), "指派後應可進入行政預審");
}

async fn seed_amendment(app: &TestApp, protocol_id: Uuid, by: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO amendments (id, protocol_id, amendment_no, title, status, created_by, submitted_at) \
         VALUES ($1, $2, $3, '關卡規則變更申請', 'UNDER_REVIEW'::amendment_status, $4, NOW())",
    )
    .bind(id)
    .bind(protocol_id)
    .bind(format!("AMD-{}", &id.simple().to_string()[..8]))
    .bind(by)
    .execute(&app.db_pool)
    .await
    .expect("insert amendment");
    id
}

#[tokio::test]
#[serial]
async fn amendment_cannot_be_decided_over_pending_reviewers() {
    let app = TestApp::spawn().await;
    let (pi, _) = seed_user(&app, ROLE_PI).await;
    let (reviewer, _) = seed_user(&app, ROLE_REVIEWER).await;
    let (staff_id, staff_email) = seed_user(&app, ROLE_IACUC_STAFF).await;
    let staff = login(&app, &staff_email).await;
    let (protocol_id, _) = seed_protocol(&app, "APPROVED", pi, None).await;
    let id = seed_amendment(&app, protocol_id, pi).await;
    sqlx::query(
        "INSERT INTO amendment_review_assignments (amendment_id, reviewer_id, assigned_by) VALUES ($1, $2, $3)",
    )
    .bind(id)
    .bind(reviewer)
    .bind(staff_id)
    .execute(&app.db_pool)
    .await
    .expect("assign reviewer");
    let url = format!("/api/v1/amendments/{id}/status");

    for to in ["APPROVED", "REJECTED", "ADMIN_APPROVED", "PENDING_CHAIR"] {
        let res = app
            .auth_post(
                &url,
                &json!({"to_status": to, "remark": "直接處理"}),
                &staff,
            )
            .await;
        assert!(res.status().is_client_error(), "委員未決定前不得改為 {to}");
    }

    // 委員離職後沒有人能再決定，須有出路：填理由送召集人，由召集人簽署才算核准
    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(reviewer)
        .execute(&app.db_pool)
        .await
        .expect("deactivate reviewer");
    let res = app
        .auth_post(&url, &json!({"to_status": "PENDING_CHAIR"}), &staff)
        .await;
    assert!(res.status().is_client_error(), "未填理由不得直接送召集人");
    let body = json!({"to_status": "PENDING_CHAIR", "remark": "委員已離職"});
    let res = app.auth_post(&url, &body, &staff).await;
    assert!(
        res.status().is_success(),
        "無委員可決定時應可送召集人，實得 {}",
        res.status()
    );
    let remark: Option<String> = sqlx::query_scalar(
        "SELECT remark FROM amendment_status_history WHERE amendment_id = $1 AND to_status = 'PENDING_CHAIR'",
    )
    .bind(id)
    .fetch_one(&app.db_pool)
    .await
    .expect("理由必須留在歷程");
    assert_eq!(remark.as_deref(), Some("委員已離職"));

    let (chair_id, chair_email) = seed_user(&app, ROLE_IACUC_CHAIR).await;
    let chair = login(&app, &chair_email).await;
    chair_approve(&app, id, &chair).await;
    let (status, signer): (String, Uuid) = sqlx::query_as(
        "SELECT a.status::text, s.signer_id FROM amendments a \
         JOIN electronic_signatures s ON s.id = a.approved_signature_id WHERE a.id = $1",
    )
    .bind(id)
    .fetch_one(&app.db_pool)
    .await
    .expect("核准必須連到簽章");
    assert_eq!((status.as_str(), signer), ("APPROVED", chair_id));
}

async fn chair_approve(app: &TestApp, id: Uuid, chair: &str) {
    let url = format!("/api/v1/amendments/{id}/chair-decision");
    let body = json!({"decision": "APPROVE", "password": PASSWORD});
    let res = app.auth_post(&url, &body, chair).await;
    assert!(
        res.status().is_success(),
        "召集人簽署失敗：{}",
        res.status()
    );
}

async fn seed_animal(app: &TestApp, status: &str, reserved_for: Option<Uuid>) -> Uuid {
    let id = Uuid::new_v4();
    let creator: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&app.db_pool)
        .await
        .expect("any user");
    sqlx::query(
        r#"INSERT INTO animals
             (id, ear_tag, status, breed, gender, entry_date, created_by, reserved_protocol_id)
           VALUES ($1, $2, $3::animal_status, 'miniature', 'male', '2026-01-01', $4, $5)"#,
    )
    .bind(id)
    .bind(format!("G{}", &id.simple().to_string()[..7]))
    .bind(status)
    .bind(creator)
    .bind(reserved_for)
    .execute(&app.db_pool)
    .await
    .expect("insert animal");
    id
}

#[tokio::test]
#[serial]
async fn animal_death_needs_a_record_and_completed_animal_can_die_suddenly() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let id = seed_animal(&app, "completed", None).await;

    for status in ["euthanized", "sudden_death"] {
        let res = app
            .auth_put(
                &format!("/api/v1/animals/{id}"),
                &json!({"status": status}),
                &admin,
            )
            .await;
        assert_eq!(res.status(), 400, "不得直接改為 {status}");
    }

    let res = app
        .auth_post(
            &format!("/api/v1/animals/{id}/sudden-death"),
            &json!({"discovered_at": "2026-12-20T01:00:00Z", "requires_pathology": false}),
            &admin,
        )
        .await;
    assert!(
        res.status().is_success(),
        "實驗完成仍在場內的動物應可登記猝死，實得 {}",
        res.status()
    );
}

#[tokio::test]
#[serial]
async fn animal_is_assigned_only_to_approved_protocol_and_reservation_is_cleared() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let (pi, _) = seed_user(&app, ROLE_PI).await;
    let (approved_id, approved) = seed_protocol(&app, "APPROVED", pi, None).await;
    let (_, in_review) = seed_protocol(&app, "UNDER_REVIEW", pi, None).await;
    let id = seed_animal(&app, "unassigned", Some(approved_id)).await;
    let url = format!("/api/v1/animals/{id}");

    for bad in [in_review.as_str(), "NO-SUCH-PLAN"] {
        let body = json!({"status": "in_experiment", "iacuc_no": bad});
        let res = app.auth_put(&url, &body, &admin).await;
        assert_eq!(res.status(), 400, "不得分配到 {bad}");
        let res = app
            .auth_post(
                "/api/v1/animals/batch/assign",
                &json!({"animal_ids": [id], "iacuc_no": bad}),
                &admin,
            )
            .await;
        assert_eq!(res.status(), 400, "批次分配也不得分配到 {bad}");
    }

    let body = json!({"status": "in_experiment", "iacuc_no": approved});
    let res = app.auth_put(&url, &body, &admin).await;
    assert!(res.status().is_success(), "實得 {}", res.status());
    let reserved: Option<Uuid> =
        sqlx::query_scalar("SELECT reserved_protocol_id FROM animals WHERE id = $1")
            .bind(id)
            .fetch_one(&app.db_pool)
            .await
            .expect("query reservation");
    assert_eq!(reserved, None, "分配後不得留下舊預約");
}

/// TU-03-19 §6.1.3：獸醫評為不適合時轉讓即結束，不得再指定新計畫；之後可重新發起。
#[tokio::test]
#[serial]
async fn unfit_evaluation_ends_transfer() {
    let app = TestApp::spawn().await;
    let (pi, _) = seed_user(&app, ROLE_PI).await;
    let (_, staff_email) = seed_user(&app, ROLE_IACUC_STAFF).await;
    let (_, vet_email) = seed_user(&app, ROLE_VET).await;
    let staff = login(&app, &staff_email).await;
    let vet = login(&app, &vet_email).await;
    let (_, from_iacuc) = seed_protocol(&app, "APPROVED", pi, None).await;
    let (_, to_iacuc) = seed_protocol(&app, "APPROVED", pi, None).await;
    let animal_id = seed_animal(&app, "completed", None).await;
    sqlx::query("UPDATE animals SET iacuc_no = $2 WHERE id = $1")
        .bind(animal_id)
        .bind(&from_iacuc)
        .execute(&app.db_pool)
        .await
        .expect("set iacuc_no");
    let initiate_url = format!("/api/v1/animals/{animal_id}/transfers");
    let initiate = json!({"reason": "移轉至後續試驗", "transfer_type": "internal"});
    let transfer: Value = app
        .auth_post(&initiate_url, &initiate, &staff)
        .await
        .json()
        .await
        .expect("transfer json");
    let id = transfer["id"].as_str().expect("transfer id").to_string();

    let evaluated: Value = app
        .auth_post(
            &format!("/api/v1/transfers/{id}/vet-evaluate"),
            &json!({"health_status": "跛行", "is_fit_for_transfer": false}),
            &vet,
        )
        .await
        .json()
        .await
        .expect("evaluate json");
    assert_eq!(evaluated["status"], "rejected");
    assert_eq!(evaluated["rejected_reason"], "獸醫評估不適合轉讓：跛行");

    let assign = json!({"to_iacuc_no": to_iacuc});
    let assign_url = format!("/api/v1/transfers/{id}/assign-plan");
    let res = app.auth_put(&assign_url, &assign, &staff).await;
    assert_eq!(res.status(), 400);

    // 修正前留下的「已評估但不適合」舊資料也不得續行
    sqlx::query("UPDATE animal_transfers SET status = 'vet_evaluated' WHERE id = $1::uuid")
        .bind(&id)
        .execute(&app.db_pool)
        .await
        .expect("restore legacy status");
    let res = app.auth_put(&assign_url, &assign, &staff).await;
    assert_eq!(res.status(), 400, "舊資料評為不適合者不得指定新計畫");
    sqlx::query("UPDATE animal_transfers SET status = 'rejected' WHERE id = $1::uuid")
        .bind(&id)
        .execute(&app.db_pool)
        .await
        .expect("reset status");

    let res = app.auth_post(&initiate_url, &initiate, &staff).await;
    assert!(res.status().is_success(), "結束後應可重新發起轉讓");
}

/// A7：變更核准後須先由執行秘書套用到計畫書（存成新版本），才能標記為生效。
#[tokio::test]
#[serial]
async fn approved_amendment_must_be_applied_before_effective() {
    let app = TestApp::spawn().await;
    let (pi, pi_email) = seed_user(&app, ROLE_PI).await;
    let (_, staff_email) = seed_user(&app, ROLE_IACUC_STAFF).await;
    let staff = login(&app, &staff_email).await;
    let pi_token = login(&app, &pi_email).await;
    let (protocol_id, _) = seed_protocol(&app, "APPROVED", pi, None).await;
    let id = seed_amendment(&app, protocol_id, pi).await;
    let apply_url = format!("/api/v1/amendments/{id}/apply");
    let effective_url = format!("/api/v1/amendments/{id}/effective");
    let content = json!({"basic": {"is_glp": false}, "purpose": {"significance": "變更後"}});
    let apply =
        |content: &Value, version: i32| json!({"working_content": content, "version": version});

    let res = app.auth_post(&apply_url, &apply(&content, 1), &staff).await;
    assert!(res.status().is_client_error(), "審查中的變更不得套用");
    sqlx::query("UPDATE amendments SET status = 'ADMIN_APPROVED' WHERE id = $1")
        .bind(id)
        .execute(&app.db_pool)
        .await
        .expect("approve amendment");
    let version: i32 = sqlx::query_scalar("SELECT version FROM protocols WHERE id = $1")
        .bind(protocol_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("protocol version");

    let res = app
        .auth_get("/api/v1/hr/staff?include_external=true", &staff)
        .await;
    assert_eq!(res.status(), 200, "執秘改計畫人員時須取得到同仁名單");
    let res = app.auth_post(&effective_url, &json!({}), &staff).await;
    assert!(res.status().is_client_error(), "未套用不得標記生效");
    let res = app
        .auth_post(&apply_url, &apply(&content, version), &pi_token)
        .await;
    assert_eq!(res.status(), 403, "PI 不得套用");
    let res = app
        .auth_post(&apply_url, &apply(&content, version + 1), &staff)
        .await;
    assert_eq!(res.status(), 409, "計畫書已被改過時不得覆蓋");
    let glp = json!({"basic": {"is_glp": true}});
    let res = app
        .auth_post(&apply_url, &apply(&glp, version), &staff)
        .await;
    assert!(res.status().is_client_error(), "不得藉套用改變 GLP 屬性");

    let res = app
        .auth_post(&apply_url, &apply(&content, version), &staff)
        .await;
    assert!(res.status().is_success(), "套用失敗：{}", res.status());
    let (stored, snapshot): (Value, Value) = sqlx::query_as(
        "SELECT p.working_content, v.content_snapshot FROM protocols p \
         JOIN protocol_versions v ON v.protocol_id = p.id WHERE v.amendment_id = $1",
    )
    .bind(id)
    .fetch_one(&app.db_pool)
    .await
    .expect("applied version");
    assert_eq!((&stored, &snapshot), (&content, &content));

    let mut same = apply(&content, version + 1);
    let res = app.auth_post(&apply_url, &same, &staff).await;
    assert!(res.status().is_client_error(), "內容沒變須說明原因");
    same["remark"] = json!("不影響計畫書內容");
    let res = app.auth_post(&apply_url, &same, &staff).await;
    assert!(res.status().is_success(), "填寫說明後應可套用");

    let audits: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_activity_logs WHERE entity_id = $1 AND event_type = 'AMENDMENT_APPLY'",
    )
    .bind(protocol_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("count audit");
    assert_eq!(audits, 2);

    let res = app.auth_post(&effective_url, &json!({}), &staff).await;
    assert!(res.status().is_success(), "套用後應可標記生效");
    let res = app
        .auth_post(&apply_url, &apply(&json!({}), version + 2), &staff)
        .await;
    assert!(res.status().is_client_error(), "生效後不得再套用");
}

/// 核准換發 PIG 編號後，原本的申請編號仍查得到，且不會再發給下一份申請。
#[tokio::test]
#[serial]
async fn approval_keeps_application_number_and_never_reissues_it() {
    let app = TestApp::spawn().await;
    let (pi, _) = seed_user(&app, ROLE_PI).await;
    let (staff_id, staff_email) = seed_user(&app, ROLE_IACUC_STAFF).await;
    let staff = login(&app, &staff_email).await;

    // 由系統發號：直接送審中的計畫在讀取時會補發 APIG 編號
    let (id, _) = seed_protocol(&app, "SUBMITTED", pi, Some(staff_id)).await;
    let read = |id: Uuid| format!("/api/v1/protocols/{id}");
    let body: Value = app
        .auth_get(&read(id), &staff)
        .await
        .json()
        .await
        .expect("protocol json");
    let apig = body["protocol"]["iacuc_no"]
        .as_str()
        .expect("APIG no")
        .to_string();
    assert!(apig.starts_with("APIG-"), "送審應有申請編號：{apig}");

    sqlx::query("UPDATE protocols SET status = 'UNDER_REVIEW' WHERE id = $1")
        .bind(id)
        .execute(&app.db_pool)
        .await
        .expect("move to review");
    sqlx::query(
        "INSERT INTO review_assignments (id, protocol_id, reviewer_id, assigned_by, is_primary_reviewer) \
         VALUES (gen_random_uuid(), $1, $2, $2, true)",
    )
    .bind(id)
    .bind(staff_id)
    .execute(&app.db_pool)
    .await
    .expect("assign reviewer");
    sqlx::query(
        "INSERT INTO review_comments (id, protocol_id, reviewer_id, content) \
         VALUES (gen_random_uuid(), $1, $2, '同意')",
    )
    .bind(id)
    .bind(staff_id)
    .execute(&app.db_pool)
    .await
    .expect("insert comment");
    sqlx::query(
        "INSERT INTO electronic_signatures \
           (entity_type, entity_id, signer_id, signature_type, content_hash, signature_data, meaning) \
         VALUES ('protocol', $1, $2, 'APPROVE', 'h', 's', 'APPROVE')",
    )
    .bind(id.to_string())
    .bind(staff_id)
    .execute(&app.db_pool)
    .await
    .expect("insert signature");

    let res = app
        .auth_post(
            &format!("/api/v1/protocols/{id}/status"),
            &json!({"to_status": "APPROVED"}),
            &staff,
        )
        .await;
    let status = res.status();
    assert!(
        status.is_success(),
        "核准失敗：{status} {:?}",
        res.text().await
    );
    let (iacuc_no, application_no): (String, Option<String>) =
        sqlx::query_as("SELECT iacuc_no, application_no FROM protocols WHERE id = $1")
            .bind(id)
            .fetch_one(&app.db_pool)
            .await
            .expect("approved numbers");
    assert!(iacuc_no.starts_with("PIG-"), "核准應換發核准號：{iacuc_no}");
    assert_eq!(application_no.as_deref(), Some(apig.as_str()));

    let (next, _) = seed_protocol(&app, "SUBMITTED", pi, Some(staff_id)).await;
    let body: Value = app
        .auth_get(&read(next), &staff)
        .await
        .json()
        .await
        .expect("protocol json");
    let next_no = body["protocol"]["iacuc_no"].as_str().expect("APIG no");
    assert!(next_no > apig.as_str(), "申請編號不得重複使用：{next_no}");

    // migration 031：舊資料依稽核紀錄補回被蓋掉的申請編號
    sqlx::query("UPDATE protocols SET application_no = NULL WHERE id = $1")
        .bind(id)
        .execute(&app.db_pool)
        .await
        .expect("simulate old data");
    sqlx::raw_sql(include_str!(
        "../migrations/031_backfill_application_no.sql"
    ))
    .execute(&app.db_pool)
    .await
    .expect("run backfill");
    let restored: Option<String> =
        sqlx::query_scalar("SELECT application_no FROM protocols WHERE id = $1")
            .bind(id)
            .fetch_one(&app.db_pool)
            .await
            .expect("restored number");
    assert_eq!(restored.as_deref(), Some(apig.as_str()));
}

async fn amendment_row(app: &TestApp, id: Uuid) -> (String, String, String, i32) {
    sqlx::query_as(
        "SELECT status::text, amendment_type::text, amendment_no, revision_number FROM amendments WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&app.db_pool)
    .await
    .expect("query amendment")
}

/// AD-04-01 §6.2：次要變更不佔 R 編號、主要變更核准後編 R1 到 R3、重大變更須重新申請。
#[tokio::test]
#[serial]
async fn amendment_classes_and_numbers_follow_the_sop() {
    let app = TestApp::spawn().await;
    let (pi, _) = seed_user(&app, ROLE_PI).await;
    let (_, staff_email) = seed_user(&app, ROLE_IACUC_STAFF).await;
    let staff = login(&app, &staff_email).await;
    let (_, vet_email) = seed_user(&app, ROLE_VET).await;
    let vet = login(&app, &vet_email).await;
    let (_, chair_email) = seed_user(&app, ROLE_IACUC_CHAIR).await;
    let chair = login(&app, &chair_email).await;
    let (protocol_id, iacuc_no) = seed_protocol(&app, "APPROVED", pi, None).await;

    let mut ids = Vec::new();
    for n in 1..=6 {
        let id = seed_amendment(&app, protocol_id, pi).await;
        sqlx::query(
            "UPDATE amendments SET status = 'SUBMITTED', revision_number = 0, amendment_no = $2 WHERE id = $1",
        )
        .bind(id)
        .bind(format!("{iacuc_no}-C{n:02}"))
        .execute(&app.db_pool)
        .await
        .expect("prepare amendment");
        ids.push(id);
    }
    let classify = |id: Uuid, body: Value| {
        let (app, staff) = (&app, &staff);
        async move {
            let url = format!("/api/v1/amendments/{id}/classify");
            app.auth_post(&url, &body, staff).await.status()
        }
    };
    let change = |id: Uuid, to: &'static str| {
        let (app, staff) = (&app, &staff);
        async move {
            let url = format!("/api/v1/amendments/{id}/status");
            let body = json!({"to_status": to, "remark": "沒有委員可決定"});
            app.auth_post(&url, &body, staff).await.status()
        }
    };

    assert!(
        change(ids[0], "CLASSIFIED").await.is_client_error(),
        "不得略過分類"
    );
    assert!(classify(ids[0], json!({"amendment_type": "MINOR"}))
        .await
        .is_success());
    chair_approve(&app, ids[0], &chair).await;
    let (status, _, no, revision) = amendment_row(&app, ids[0]).await;
    assert_eq!((status.as_str(), revision), ("ADMIN_APPROVED", 0));
    assert_eq!(no, format!("{iacuc_no}-C01"), "次要變更不佔 R 編號");

    // 第一筆主要變更被否決，不佔號也不計次；接著三筆依序為 R01 到 R03
    for (index, to, expected) in [
        (1, "REJECTED", "C02"),
        (2, "PENDING_CHAIR", "R01"),
        (3, "PENDING_CHAIR", "R02"),
        (4, "PENDING_CHAIR", "R03"),
    ] {
        let id = ids[index];
        let status = classify(id, json!({"amendment_type": "MAJOR"})).await;
        assert!(status.is_success(), "分類為主要變更失敗：{status}");
        assert!(
            change(id, "UNDER_REVIEW").await.is_client_error(),
            "不得略過獸醫審查"
        );
        let url = format!("/api/v1/amendments/{id}/vet-review");
        let res = app
            .auth_post(&url, &json!({"decision": "APPROVE"}), &vet)
            .await;
        assert!(res.status().is_success(), "獸醫審查失敗：{}", res.status());
        assert!(change(id, "UNDER_REVIEW").await.is_success());
        assert!(change(id, to).await.is_success());
        if to == "PENDING_CHAIR" {
            chair_approve(&app, id, &chair).await;
        }
        assert_eq!(
            amendment_row(&app, id).await.2,
            format!("{iacuc_no}-{expected}")
        );
    }

    let last = ids[5];
    let status = classify(last, json!({"amendment_type": "MAJOR"})).await;
    assert!(status.is_client_error(), "第四次主要變更須提新申請案");
    let status = classify(last, json!({"amendment_type": "REAPPLY"})).await;
    assert!(status.is_client_error(), "重大變更須填原因");
    assert_eq!(amendment_row(&app, last).await.0, "SUBMITTED");

    let body = json!({"amendment_type": "REAPPLY", "remark": "研究目的變更"});
    assert!(classify(last, body).await.is_success());
    let (status, kind, no, revision) = amendment_row(&app, last).await;
    assert_eq!((status.as_str(), kind.as_str()), ("REJECTED", "REAPPLY"));
    assert_eq!((no, revision), (format!("{iacuc_no}-C06"), 0));
}
