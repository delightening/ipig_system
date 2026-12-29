//! 緊急給藥追認：獸醫可追認或退回，登錄人收到結果，改過內容要重新追認。

mod common;

use common::{create_animal_with_free_ear_tag, ensure_fixture_pen, TestApp};
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

struct Setup {
    app: TestApp,
    staff: String,
    vet: String,
    animal_id: String,
}

async fn setup() -> Setup {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    ensure_fixture_pen(&app.db_pool).await;
    let animal = create_animal_with_free_ear_tag(&app, &admin, |ear_tag| {
        json!({
            "ear_tag": ear_tag,
            "breed": "minipig",
            "gender": "female",
            "entry_date": "2026-01-15",
            "birth_date": "2025-06-15",
            "entry_weight": 25.0,
            "pen_location": "A-01",
            "force_create": true,
        })
    })
    .await;
    let staff = app
        .login_new_user_with_role("emgstaff", "EXPERIMENT_STAFF")
        .await;
    let vet = app.login_new_user_with_role("emgvet", "VET").await;
    let animal_id = animal["id"].as_str().expect("animal id").to_string();
    Setup {
        app,
        staff,
        vet,
        animal_id,
    }
}

impl Setup {
    async fn record(&self, token: &str, is_emergency: bool) -> String {
        let res = self
            .app
            .auth_post(
                &format!("/api/v1/animals/{}/observations", self.animal_id),
                &json!({
                    "event_date": "2026-12-28",
                    "record_type": "abnormal",
                    "content": "給藥",
                    "no_medication_needed": false,
                    "is_emergency": is_emergency,
                    "emergency_reason": is_emergency.then_some("休克"),
                }),
                token,
            )
            .await;
        assert_eq!(res.status().as_u16(), 200);
        let body: Value = TestApp::json(res).await;
        body["id"].as_str().expect("observation id").to_string()
    }

    async fn review(&self, id: &str, token: &str, body: Value) -> u16 {
        self.app
            .auth_post(
                &format!("/api/v1/observations/{id}/emergency-review"),
                &body,
                token,
            )
            .await
            .status()
            .as_u16()
    }

    /// 從列表端點（畫面的資料來源）讀回該筆紀錄。
    async fn listed(&self, id: &str) -> Value {
        let res = self
            .app
            .auth_get(
                &format!("/api/v1/animals/{}/observations", self.animal_id),
                &self.vet,
            )
            .await;
        assert_eq!(res.status().as_u16(), 200);
        let list: Vec<Value> = TestApp::json(res).await;
        list.into_iter()
            .find(|o| o["id"] == id)
            .expect("record listed")
    }

    async fn count(&self, sql: &'static str, id: &str) -> i64 {
        sqlx::query_scalar(sql)
            .bind(id.parse::<Uuid>().expect("uuid"))
            .fetch_one(&self.app.db_pool)
            .await
            .expect("count")
    }
}

const OPEN_TODOS: &str = "SELECT COUNT(*) FROM notifications n \
     JOIN users u ON u.id = n.user_id AND u.display_name = 'test emgvet' \
     WHERE n.related_entity_id = $1 AND n.kind = 'action' AND n.priority > 0";

const RECORDER_TODOS: &str = "SELECT COUNT(*) FROM notifications n \
     JOIN animal_observations o ON o.id = n.related_entity_id AND o.created_by = n.user_id \
     WHERE o.id = $1 AND n.priority > 0";

const RESULT_NOTICES: &str =
    "SELECT COUNT(*) FROM notifications n JOIN animal_observations o ON o.created_by = n.user_id \
     WHERE o.id = $1 AND n.title LIKE '%緊急給藥已%'";

#[tokio::test]
#[serial]
async fn vet_can_approve_once_and_recorder_is_notified() {
    let s = setup().await;
    let id = s.record(&s.staff, true).await;
    assert_eq!(s.listed(&id).await["emergency_status"], "pending_review");
    assert!(s.count(OPEN_TODOS, &id).await > 0, "獸醫應有待追認");
    assert_eq!(s.count(RECORDER_TODOS, &id).await, 0, "登錄人不可追認自己");

    assert_eq!(
        s.review(&id, &s.vet, json!({ "approved": true })).await,
        200
    );
    let record = s.listed(&id).await;
    assert_eq!(record["emergency_status"], "approved");
    assert_eq!(s.count(OPEN_TODOS, &id).await, 0, "追認後不應再等人");
    assert_eq!(record["reviewed_by_name"], "test emgvet");
    assert!(record["reviewed_at"].is_string());
    assert_eq!(s.count(RESULT_NOTICES, &id).await, 1);
    assert_eq!(
        s.count(
            "SELECT COUNT(*) FROM user_activity_logs \
             WHERE entity_id = $1 AND event_type = 'EMERGENCY_MEDICATION_APPROVE'",
            &id
        )
        .await,
        1
    );

    assert_eq!(
        s.review(&id, &s.vet, json!({ "approved": false, "note": "重複" }))
            .await,
        409,
        "已處理的不可再處理"
    );
}

#[tokio::test]
#[serial]
async fn rejection_needs_a_reason_and_editing_sends_it_back() {
    let s = setup().await;
    let id = s.record(&s.staff, true).await;

    assert_eq!(
        s.review(&id, &s.vet, json!({ "approved": false, "note": "  " }))
            .await,
        400
    );
    assert_eq!(
        s.review(
            &id,
            &s.vet,
            json!({ "approved": false, "note": "劑量有誤" })
        )
        .await,
        200
    );
    let rejected = s.listed(&id).await;
    assert_eq!(rejected["emergency_status"], "rejected");
    assert_eq!(rejected["emergency_review_note"], "劑量有誤");

    let res = s
        .app
        .auth_put(
            &format!("/api/v1/observations/{id}"),
            &json!({ "content": "更正劑量" }),
            &s.staff,
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let resubmitted = s.listed(&id).await;
    assert_eq!(resubmitted["emergency_status"], "pending_review");
    assert!(resubmitted["reviewed_at"].is_null());
    assert!(resubmitted["emergency_review_note"].is_null());
}

#[tokio::test]
#[serial]
async fn only_another_person_with_vet_permission_can_review_emergencies() {
    let s = setup().await;
    let admin = s.app.login_as_admin().await;

    let by_staff = s.record(&s.staff, true).await;
    assert_eq!(
        s.review(&by_staff, &s.staff, json!({ "approved": true }))
            .await,
        403
    );
    let by_admin = s.record(&admin, true).await;
    assert_eq!(
        s.review(&by_admin, &admin, json!({ "approved": true }))
            .await,
        403,
        "不可追認自己登錄的紀錄"
    );
    let ordinary = s.record(&s.staff, false).await;
    assert_eq!(
        s.review(&ordinary, &s.vet, json!({ "approved": true }))
            .await,
        409
    );
    let res = s
        .app
        .auth_put(
            &format!("/api/v1/observations/{ordinary}"),
            &json!({ "content": "一般紀錄修改" }),
            &s.staff,
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    assert!(s.listed(&ordinary).await["emergency_status"].is_null());
}
