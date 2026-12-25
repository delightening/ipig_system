//! 品保、設備資料與年度計畫的操作紀錄，以及設備不可刪除（盤點 G10、F5、F6）。
//!
//! 修正前：這些新增、修改、刪除都不寫 user_activity_logs，查不到是誰做的；
//! 刪除設備會因外鍵 ON DELETE CASCADE 連同校正、維修、報廢與狀態歷程一起消失。

mod common;

use common::TestApp;
use reqwest::Response;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

async fn ok_json(res: Response, step: &str) -> Value {
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    assert!(status.is_success(), "{step}：{status} {text}");
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

fn id_of(v: &Value) -> Uuid {
    v["id"].as_str().and_then(|s| s.parse().ok()).expect("id")
}

#[derive(Debug, sqlx::FromRow)]
struct Log {
    event_type: String,
    event_category: String,
    actor_email: Option<String>,
    before_data: Option<Value>,
    after_data: Option<Value>,
    changed_fields: Option<Vec<String>>,
}

/// 某筆資料的操作紀錄，由舊到新。
async fn logs(app: &TestApp, entity_type: &str, id: Uuid) -> Vec<Log> {
    sqlx::query_as(
        "SELECT l.event_type, l.event_category, u.email AS actor_email, \
                l.before_data, l.after_data, l.changed_fields \
         FROM user_activity_logs l LEFT JOIN users u ON u.id = l.actor_user_id \
         WHERE l.entity_type = $1 AND l.entity_id = $2 ORDER BY l.created_at",
    )
    .bind(entity_type)
    .bind(id)
    .fetch_all(&app.db_pool)
    .await
    .expect("fetch logs")
}

/// 事件順序相符，且每一筆都記到操作人。
fn assert_events(logs: &[Log], category: &str, expected: &[&str]) {
    let actual: Vec<&str> = logs.iter().map(|l| l.event_type.as_str()).collect();
    assert_eq!(actual, expected);
    for log in logs {
        assert_eq!(log.event_category, category);
        assert!(log.actor_email.is_some(), "沒有記到操作人：{log:?}");
    }
}

fn changed(log: &Log) -> Vec<&str> {
    log.changed_fields
        .iter()
        .flatten()
        .map(String::as_str)
        .collect()
}

async fn create_equipment(app: &TestApp, token: &str, name: &str) -> Uuid {
    id_of(
        &ok_json(
            app.auth_post(
                "/api/v1/equipment",
                &json!({
                    "name": name, "location": "A 棟",
                    "calibration_type": "calibration", "calibration_cycle": "annual",
                }),
                token,
            )
            .await,
            "新增設備",
        )
        .await,
    )
}

#[tokio::test]
#[serial]
async fn inspection_changes_are_logged() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let items = json!([{ "item_order": 1, "description": "溫度紀錄", "result": "pass" }]);

    let created = ok_json(
        app.auth_post(
            "/api/v1/qau/inspections",
            &json!({
                "title": "季稽查", "inspection_type": "general",
                "inspection_date": "2026-03-01", "items": items,
            }),
            &token,
        )
        .await,
        "新增稽查報告",
    )
    .await;
    let id = id_of(&created);
    let path = format!("/api/v1/qau/inspections/{id}");

    // 項目原樣送回，只改結論。
    ok_json(
        app.auth_put(
            &path,
            &json!({ "conclusion": "符合", "items": items }),
            &token,
        )
        .await,
        "修改結論",
    )
    .await;
    ok_json(
        app.auth_put(
            &path,
            &json!({ "items": [{ "item_order": 1, "description": "溫度紀錄", "result": "fail" }] }),
            &token,
        )
        .await,
        "修改項目",
    )
    .await;

    let logs = logs(&app, "qa_inspection", id).await;
    assert_events(
        &logs,
        "QA",
        &[
            "QA_INSPECTION_CREATE",
            "QA_INSPECTION_UPDATE",
            "QA_INSPECTION_UPDATE",
        ],
    );
    assert_eq!(changed(&logs[1]), ["conclusion", "updated_at"]);
    assert_eq!(changed(&logs[2]), ["items", "updated_at"]);
    let result = |data: &Option<Value>| data.as_ref().expect("data")["items"][0]["result"].clone();
    assert_eq!(result(&logs[2].before_data), "pass");
    assert_eq!(result(&logs[2].after_data), "fail");
}

#[tokio::test]
#[serial]
async fn non_conformance_and_capa_changes_are_logged() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;

    let nc = ok_json(
        app.auth_post(
            "/api/v1/qau/non-conformances",
            &json!({
                "title": "紀錄缺漏", "description": "缺兩天",
                "severity": "minor", "source": "observation",
            }),
            &token,
        )
        .await,
        "新增不符合事項",
    )
    .await;
    let nc_id = id_of(&nc);
    let path = format!("/api/v1/qau/non-conformances/{nc_id}");
    let capa = ok_json(
        app.auth_post(
            &format!("{path}/capa"),
            &json!({ "action_type": "corrective", "description": "補登" }),
            &token,
        )
        .await,
        "新增 CAPA",
    )
    .await;
    let capa_id = id_of(&capa);
    ok_json(
        app.auth_put(
            &format!("{path}/capa/{capa_id}"),
            &json!({ "status": "completed" }),
            &token,
        )
        .await,
        "完成 CAPA",
    )
    .await;
    ok_json(
        app.auth_put(&path, &json!({ "root_cause": "交班未確認" }), &token)
            .await,
        "修改不符合事項",
    )
    .await;

    // CAPA 不屬於網址上的不符合事項時，不得修改，也不留紀錄。
    let wrong = app
        .auth_put(
            &format!("{path}/capa/{}", Uuid::new_v4()),
            &json!({ "status": "verified" }),
            &token,
        )
        .await;
    assert_eq!(wrong.status().as_u16(), 404);

    let nc_logs = logs(&app, "qa_non_conformance", nc_id).await;
    assert_events(&nc_logs, "QA", &["NC_CREATE", "NC_UPDATE"]);
    assert_eq!(changed(&nc_logs[1]), ["root_cause", "updated_at"]);
    let capa_logs = logs(&app, "qa_capa", capa_id).await;
    assert_events(&capa_logs, "QA", &["CAPA_CREATE", "CAPA_UPDATE"]);
    assert_eq!(
        changed(&capa_logs[1]),
        ["completed_at", "status", "updated_at"]
    );
}

#[tokio::test]
#[serial]
async fn schedule_and_sop_changes_are_logged() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;

    let schedule = ok_json(
        app.auth_post(
            "/api/v1/qau/schedules",
            &json!({
                "year": 2026, "title": "年度稽查", "schedule_type": "annual",
                "items": [{
                    "inspection_type": "general", "title": "第一季",
                    "planned_date": "2026-03-01",
                }],
            }),
            &token,
        )
        .await,
        "新增排程",
    )
    .await;
    let schedule_id = id_of(&schedule);
    let item_id = id_of(&schedule["items"][0]);
    let path = format!("/api/v1/qau/schedules/{schedule_id}");
    ok_json(
        app.auth_put(&path, &json!({ "status": "in_progress" }), &token)
            .await,
        "修改排程",
    )
    .await;
    ok_json(
        app.auth_put(
            &format!("{path}/items/{item_id}"),
            &json!({ "status": "completed" }),
            &token,
        )
        .await,
        "修改排程項目",
    )
    .await;
    assert_events(
        &logs(&app, "qa_schedule", schedule_id).await,
        "QA",
        &["QA_SCHEDULE_CREATE", "QA_SCHEDULE_UPDATE"],
    );
    let item_logs = logs(&app, "qa_schedule_items", item_id).await;
    assert_events(&item_logs, "QA", &["QA_SCHEDULE_ITEM_UPDATE"]);
    assert_eq!(changed(&item_logs[0]), ["status", "updated_at"]);

    let sop = ok_json(
        app.auth_post(
            "/api/v1/qau/sop",
            &json!({ "title": "滅菌作業", "version": "A" }),
            &token,
        )
        .await,
        "新增 SOP",
    )
    .await;
    let sop_id = id_of(&sop);
    let path = format!("/api/v1/qau/sop/{sop_id}");
    ok_json(
        app.auth_put(&path, &json!({ "version": "B" }), &token)
            .await,
        "修改 SOP",
    )
    .await;
    ok_json(
        app.auth_post(&format!("{path}/acknowledge"), &json!({}), &token)
            .await,
        "簽閱 SOP",
    )
    .await;
    assert_events(
        &logs(&app, "qa_sop", sop_id).await,
        "QA",
        &["QA_SOP_CREATE", "QA_SOP_UPDATE", "QA_SOP_ACKNOWLEDGE"],
    );
}

#[tokio::test]
#[serial]
async fn equipment_and_supplier_changes_are_logged() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let id = create_equipment(&app, &token, "離心機").await;

    ok_json(
        app.auth_put(
            &format!("/api/v1/equipment/{id}"),
            &json!({ "location": "B 棟" }),
            &token,
        )
        .await,
        "修改設備",
    )
    .await;
    let partner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO partners (id, partner_type, code, name) \
         VALUES ($1, 'supplier', $2, '儀器行') RETURNING id",
    )
    .bind(Uuid::new_v4())
    .bind(format!("T{}", &Uuid::new_v4().simple().to_string()[..8]))
    .fetch_one(&app.db_pool)
    .await
    .expect("insert partner");
    let supplier = ok_json(
        app.auth_post(
            &format!("/api/v1/equipment/{id}/suppliers"),
            &json!({ "partner_id": partner_id }),
            &token,
        )
        .await,
        "新增廠商",
    )
    .await;
    ok_json(
        app.auth_delete(
            &format!("/api/v1/equipment-suppliers/{}", id_of(&supplier)),
            &token,
        )
        .await,
        "移除廠商",
    )
    .await;

    let logs = logs(&app, "equipment", id).await;
    assert_events(
        &logs,
        "EQUIPMENT",
        &[
            "EQUIPMENT_CREATE",
            "EQUIPMENT_UPDATE",
            "EQUIPMENT_SUPPLIER_ADD",
            "EQUIPMENT_SUPPLIER_REMOVE",
        ],
    );
    assert_eq!(changed(&logs[1]), ["location", "updated_at"]);
    assert_eq!(
        logs[3].before_data.as_ref().expect("data")["partner_name"],
        "儀器行"
    );
}

#[tokio::test]
#[serial]
async fn annual_plan_changes_are_logged() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let equipment_id = create_equipment(&app, &token, "天平").await;
    // 用不會和其他資料重疊的年度。
    let year = 2090;

    let generate = || async {
        ok_json(
            app.auth_post(
                "/api/v1/equipment-annual-plans/generate",
                &json!({ "year": year }),
                &token,
            )
            .await,
            "產生年度計畫",
        )
        .await
    };
    let plans = generate().await;
    let plan = plans
        .as_array()
        .expect("plans")
        .iter()
        .find(|p| p["equipment_id"] == equipment_id.to_string())
        .expect("新設備應列入計畫");
    let plan_id = id_of(plan);
    let path = format!("/api/v1/equipment-annual-plans/{plan_id}");

    let mut months = serde_json::Map::new();
    for m in 1..=12 {
        months.insert(format!("month_{m}"), json!(true));
    }
    ok_json(
        app.auth_put(&path, &Value::Object(months), &token).await,
        "調整月份",
    )
    .await;
    // 重新產生會覆蓋人工調整，覆蓋前的月份要查得到。
    generate().await;
    ok_json(app.auth_delete(&path, &token).await, "刪除計畫項目").await;
    let missing = app.auth_delete(&path, &token).await;
    assert_eq!(missing.status().as_u16(), 404);

    let logs = logs(&app, "equipment_annual_plan", plan_id).await;
    assert_events(
        &logs,
        "EQUIPMENT",
        &[
            "ANNUAL_PLAN_CREATE",
            "ANNUAL_PLAN_UPDATE",
            "ANNUAL_PLAN_UPDATE",
            "ANNUAL_PLAN_DELETE",
        ],
    );
    let overwritten = logs[2].before_data.as_ref().expect("data");
    assert!((1..=12).all(|m| overwritten[format!("month_{m}")] == true));
    assert!(logs[3].after_data.is_none());
}

#[tokio::test]
#[serial]
async fn equipment_cannot_be_deleted_and_history_stays() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let id = create_equipment(&app, &token, "滅菌鍋").await;
    ok_json(
        app.auth_post(
            "/api/v1/equipment-calibrations",
            &json!({
                "equipment_id": id, "calibration_type": "calibration",
                "calibrated_at": "2026-03-01", "result": "合格",
            }),
            &token,
        )
        .await,
        "新增校正",
    )
    .await;

    let res = app
        .auth_delete(&format!("/api/v1/equipment/{id}"), &token)
        .await;
    assert_eq!(res.status().as_u16(), 405);
    let res = app
        .auth_post(
            &format!("/api/v1/equipment/{id}/delete"),
            &json!({}),
            &token,
        )
        .await;
    assert_eq!(res.status().as_u16(), 404);

    let timeline = ok_json(
        app.auth_get(&format!("/api/v1/equipment/{id}/timeline"), &token)
            .await,
        "設備履歷",
    )
    .await;
    assert_eq!(timeline["total"], 1, "校正紀錄應保留：{timeline}");
}
