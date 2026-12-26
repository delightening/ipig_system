//! 「離場動物不算在欄」的行為基準（characterization tests）。
//!
//! 安樂死、猝死、已轉出、已刪除的動物不計入欄位頭數。這條規則目前在多個檔案各寫一份，
//! 本檔在整併之前先記錄現行結果；整併的 PR 不得修改這裡的預期值。
//!
//! 猝死見 `api_animals_by_pen_terminal`，轉讓見 `api_animal_transfer_no_intermediate_status`，
//! 舊資料補登見 `animal_sacrifice_backfill`，這裡不重複。

mod common;

use std::collections::HashSet;

use common::TestApp;
use erp_backend::models::AnimalStatus;
use erp_backend::repositories::pen_alignment::PenAlignmentRepository;
use erp_backend::repositories::{ai::AiRepository, pen::PenRepository};
use erp_backend::services::{AnimalService, VetPatrolReportService};
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

/// 一組獨立的 設施→棟→區→欄。
struct Site {
    facility: Uuid,
    building: Uuid,
    building_code: String,
    zone: Uuid,
    pen: Uuid,
    pen_code: String,
}

async fn seed_site(app: &TestApp) -> Site {
    let s = Uuid::new_v4().simple().to_string()[..8].to_uppercase();
    let site = Site {
        facility: Uuid::new_v4(),
        building: Uuid::new_v4(),
        building_code: format!("B{s}"),
        zone: Uuid::new_v4(),
        pen: Uuid::new_v4(),
        pen_code: format!("P{s}"),
    };
    sqlx::query("INSERT INTO facilities (id, code, name) VALUES ($1, $2, '離場測試場')")
        .bind(site.facility)
        .bind(format!("F{s}"))
        .execute(&app.db_pool)
        .await
        .expect("insert facility");
    sqlx::query(
        "INSERT INTO buildings (id, facility_id, code, name) VALUES ($1, $2, $3, '離場測試棟')",
    )
    .bind(site.building)
    .bind(site.facility)
    .bind(&site.building_code)
    .execute(&app.db_pool)
    .await
    .expect("insert building");
    sqlx::query("INSERT INTO zones (id, building_id, code) VALUES ($1, $2, $3)")
        .bind(site.zone)
        .bind(site.building)
        .bind(format!("Z{s}"))
        .execute(&app.db_pool)
        .await
        .expect("insert zone");
    sqlx::query("INSERT INTO pens (id, zone_id, code, capacity) VALUES ($1, $2, $3, 0)")
        .bind(site.pen)
        .bind(site.zone)
        .bind(&site.pen_code)
        .execute(&app.db_pool)
        .await
        .expect("insert pen");
    site
}

async fn admin_id(app: &TestApp) -> Uuid {
    sqlx::query_scalar("SELECT id FROM users ORDER BY created_at LIMIT 1")
        .fetch_one(&app.db_pool)
        .await
        .expect("需要一個既有 user")
}

/// 直接植入在欄動物；離場狀態也帶著欄位，模擬歷史殘留資料。
async fn seed_animal(app: &TestApp, site: &Site, status: AnimalStatus, prefix: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO animals (id, ear_tag, status, breed, gender, birth_date, entry_date,
                                entry_weight, pen_id, pen_location, created_by)
           VALUES ($1, $2, $3::animal_status, 'miniature', 'male', '2024-01-01', '2024-06-01',
                   20, $4, $5, $6)"#,
    )
    .bind(id)
    .bind(format!("{prefix}{}", &id.simple().to_string()[..5]))
    .bind(status)
    .bind(site.pen)
    .bind(&site.pen_code)
    .bind(admin_id(app).await)
    .execute(&app.db_pool)
    .await
    .expect("insert animal");
    id
}

async fn set_count(app: &TestApp, pen: Uuid, count: i32) {
    sqlx::query("UPDATE pens SET current_count = $2 WHERE id = $1")
        .bind(pen)
        .bind(count)
        .execute(&app.db_pool)
        .await
        .expect("set current_count");
}

async fn pen_count(app: &TestApp, pen: Uuid) -> i32 {
    sqlx::query_scalar("SELECT current_count FROM pens WHERE id = $1")
        .bind(pen)
        .fetch_one(&app.db_pool)
        .await
        .expect("query current_count")
}

/// (狀態, pen_id, pen_location)
async fn placement(app: &TestApp, animal: Uuid) -> (String, Option<Uuid>, Option<String>) {
    sqlx::query_as("SELECT status::text, pen_id, pen_location FROM animals WHERE id = $1")
        .bind(animal)
        .fetch_one(&app.db_pool)
        .await
        .expect("query animal")
}

fn admin_password() -> String {
    std::env::var("ADMIN_INITIAL_PASSWORD").expect("TestApp::spawn 已設定")
}

async fn post_ok(app: &TestApp, token: &str, path: &str, body: &Value) {
    let res = app.auth_post(path, body, token).await;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    assert!(status.is_success(), "{path} 應成功，實得 {status}：{text}");
}

/// 一欄兩隻、其中一隻離場。頭數先寫成錯的 9：離場後得到 1，代表是重算而不是減一。
async fn site_with_two(app: &TestApp) -> (Site, Uuid) {
    let site = seed_site(app).await;
    seed_animal(app, &site, AnimalStatus::InExperiment, "LV").await;
    let leaving = seed_animal(app, &site, AnimalStatus::InExperiment, "LV").await;
    set_count(app, site.pen, 9).await;
    (site, leaving)
}

fn assert_died_in(site: &Site, after: (String, Option<Uuid>, Option<String>)) {
    assert_eq!(
        after,
        ("euthanized".to_string(), Some(site.pen), None),
        "死亡動物清空欄位代碼、保留 pen_id 供追溯"
    );
}

#[tokio::test]
#[serial]
async fn confirmed_sacrifice_recounts_pen() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let (site, animal) = site_with_two(&app).await;
    let path = format!("/api/v1/animals/{animal}/sacrifice");

    let mut body = json!({ "sacrifice_date": "2026-06-15", "confirmed_sacrifice": false });
    post_ok(&app, &token, &path, &body).await;
    assert_eq!(pen_count(&app, site.pen).await, 9, "未確認不算離場");
    assert_eq!(placement(&app, animal).await.0, "in_experiment");

    body["confirmed_sacrifice"] = json!(true);
    body["signature"] = json!({ "password": admin_password() });
    post_ok(&app, &token, &path, &body).await;
    assert_eq!(pen_count(&app, site.pen).await, 1);
    assert_died_in(&site, placement(&app, animal).await);
}

#[tokio::test]
#[serial]
async fn executed_euthanasia_recounts_pen_and_later_confirmation_changes_nothing() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let (site, animal) = site_with_two(&app).await;
    let owner = admin_id(&app).await;

    let witness = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
           VALUES ($1, $2, 'fake', '離場測試在場人員', true, true, false)"#,
    )
    .bind(witness)
    .bind(format!("leave-{}@test.local", witness.simple()))
    .execute(&app.db_pool)
    .await
    .expect("insert witness");
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = 'EXPERIMENT_STAFF'",
    )
    .bind(witness)
    .execute(&app.db_pool)
    .await
    .expect("assign role");
    let order = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO euthanasia_orders (id, animal_id, vet_user_id, pi_user_id, status, reason, deadline_at)
           VALUES ($1, $2, $3, $3, 'approved', '離場測試', NOW() + INTERVAL '1 day')"#,
    )
    .bind(order)
    .bind(animal)
    .bind(owner)
    .execute(&app.db_pool)
    .await
    .expect("insert order");

    post_ok(
        &app,
        &token,
        &format!("/api/v1/euthanasia/orders/{order}/execute"),
        &json!({
            "password": admin_password(), "handwriting_svg": "<svg/>", "witness_user_id": witness
        }),
    )
    .await;
    assert_eq!(pen_count(&app, site.pen).await, 1);
    assert_died_in(&site, placement(&app, animal).await);

    // 執行時已留一筆空白犧牲紀錄，之後補填確認不得再動到動物或頭數。
    set_count(&app, site.pen, 7).await;
    post_ok(
        &app,
        &token,
        &format!("/api/v1/animals/{animal}/sacrifice"),
        &json!({
            "sacrifice_date": "2026-06-15", "confirmed_sacrifice": true,
            "signature": { "password": admin_password() }
        }),
    )
    .await;
    assert_eq!(pen_count(&app, site.pen).await, 7, "已離場，不再重算");
    assert_died_in(&site, placement(&app, animal).await);
}

#[tokio::test]
#[serial]
async fn deleting_an_animal_recounts_pen_and_keeps_its_placement() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let (site, animal) = site_with_two(&app).await;

    post_ok(
        &app,
        &token,
        &format!("/api/v1/animals/{animal}/delete"),
        &json!({ "reason": "離場測試" }),
    )
    .await;
    assert_eq!(pen_count(&app, site.pen).await, 1);
    assert_eq!(
        placement(&app, animal).await,
        (
            "in_experiment".to_string(),
            Some(site.pen),
            Some(site.pen_code.clone())
        ),
        "刪除只標記刪除，不改狀態與欄位"
    );
}

/// 同一欄放六種狀態各一隻，加上一隻已刪除的；所有查詢都只能看到前三種。
#[tokio::test]
#[serial]
async fn every_reader_ignores_animals_that_left() {
    let app = TestApp::spawn().await;
    let pool = &app.db_pool;
    let site = seed_site(&app).await;
    let overview_before = active_in_overview(&app).await;
    let stats_before = AnimalService::stats(pool, None).await.expect("stats");

    // 耳號前綴唯一，供依耳號查詢的介面篩選。
    let prefix = format!("R{}", &Uuid::new_v4().simple().to_string()[..4]);
    let mut live = HashSet::new();
    for status in [
        AnimalStatus::Unassigned,
        AnimalStatus::InExperiment,
        AnimalStatus::Completed,
    ] {
        live.insert(seed_animal(&app, &site, status, &prefix).await);
    }
    for status in [
        AnimalStatus::Euthanized,
        AnimalStatus::SuddenDeath,
        AnimalStatus::Transferred,
    ] {
        seed_animal(&app, &site, status, &prefix).await;
    }
    let deleted = seed_animal(&app, &site, AnimalStatus::InExperiment, &prefix).await;
    sqlx::query("UPDATE animals SET deleted_at = NOW() WHERE id = $1")
        .bind(deleted)
        .execute(pool)
        .await
        .expect("soft delete");

    // 容量與地板面積
    let mut conn = pool.acquire().await.expect("acquire");
    let count = PenRepository::count_active_animals_in_pen(&mut conn, site.pen)
        .await
        .expect("count");
    assert_eq!(count, 3, "容量檢查");
    let weights = PenRepository::list_active_animal_weights(&mut conn, &[site.pen])
        .await
        .expect("weights");
    assert_eq!(weights.len(), 3, "地板面積");
    drop(conn);

    // 欄位對齊工具
    let pens = PenAlignmentRepository::list_pens(pool, Some(&[site.pen]))
        .await
        .expect("list_pens");
    assert_eq!(pens[0].live_count, 3, "欄位對齊：即時頭數");
    let aligned: HashSet<Uuid> = PenAlignmentRepository::list_live_animals(pool)
        .await
        .expect("list_live_animals")
        .into_iter()
        .filter(|a| a.pen_id == Some(site.pen))
        .map(|a| a.id)
        .collect();
    assert_eq!(aligned, live, "欄位對齊：在場動物");

    // 欄位視圖
    let by_pen: HashSet<Uuid> = AnimalService::list_by_pen(pool)
        .await
        .expect("list_by_pen")
        .into_iter()
        .flat_map(|group| group.animals)
        .filter(|a| a.pen_id == Some(site.pen))
        .map(|a| a.id)
        .collect();
    assert_eq!(by_pen, live, "欄位視圖");

    // 動物統計
    let stats = AnimalService::stats(pool, None).await.expect("stats");
    assert_eq!(
        stats.pen_animals_count - stats_before.pen_animals_count,
        3,
        "在欄總數"
    );
    assert_eq!(
        stats.pen_counts_by_building.get(&site.building_code),
        Some(&3),
        "分棟頭數"
    );
    assert_eq!(stats.total - stats_before.total, 6, "總數只排除已刪除");

    // 巡場欄位狀態表
    let patrol = VetPatrolReportService::list_animals_for_patrol(pool)
        .await
        .expect("patrol");
    let in_patrol = patrol
        .as_array()
        .expect("array")
        .iter()
        .filter(|a| a["pen_location"] == site.pen_code.as_str())
        .count();
    assert_eq!(in_patrol, 3, "巡場欄位狀態表");

    // AI 查詢：每一種排序各有一份 SQL
    assert_eq!(
        active_in_overview(&app).await - overview_before,
        3,
        "AI 總覽"
    );
    let default_filter = json!({ "keyword": prefix });
    for sort in ["ear_tag", "status", "gender", "entry_date", "created_at"] {
        for order in ["asc", "desc"] {
            let (rows, total) =
                AiRepository::query_animals(pool, &default_filter, 1, 50, Some(sort), order)
                    .await
                    .expect("query_animals");
            assert_eq!((rows.len(), total), (3, 3), "AI 動物列表 {sort} {order}");
        }
    }
    let (rows, total) = AiRepository::query_animals(
        pool,
        &json!({ "keyword": prefix, "status": "transferred" }),
        1,
        50,
        None,
        "desc",
    )
    .await
    .expect("query_animals by status");
    assert_eq!((rows.len(), total), (1, 1), "明確指定狀態時查得到離場動物");

    // 刪除欄位、區、棟、設施都以同樣的 3 隻擋下
    let token = app.login_as_admin().await;
    for (kind, id) in [
        ("pens", site.pen),
        ("zones", site.zone),
        ("buildings", site.building),
        ("facilities", site.facility),
    ] {
        let path = delete_path(kind, id);
        let res = app.auth_post(&path, &json!({}), &token).await;
        let status = res.status();
        let text = res.text().await.unwrap_or_default();
        assert!(
            status.is_client_error() && text.contains("仍有 3 隻"),
            "{path} 應以 3 隻擋下，實得 {status}：{text}"
        );
    }

    // 只剩離場動物時可以刪除欄位
    sqlx::query("UPDATE animals SET deleted_at = NOW() WHERE id = ANY($1)")
        .bind(live.iter().copied().collect::<Vec<_>>())
        .execute(pool)
        .await
        .expect("remove live animals");
    post_ok(&app, &token, &delete_path("pens", site.pen), &json!({})).await;
}

fn delete_path(kind: &str, id: Uuid) -> String {
    match kind {
        "facilities" => format!("/api/v1/facilities/{id}/delete"),
        _ => format!("/api/v1/facilities/{kind}/{id}/delete"),
    }
}

async fn active_in_overview(app: &TestApp) -> i64 {
    AiRepository::query_system_overview(&app.db_pool)
        .await
        .expect("overview")["active_animals"]
        .as_i64()
        .expect("active_animals")
}

/// 耳號重複檢查的「存活」只排除死亡，**已轉出仍算存活**，與上面的規則不同。
/// 是否要改由使用者決定；整併時不得順手統一。
#[tokio::test]
#[serial]
async fn ear_tag_guard_still_counts_transferred_animals_as_live() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let site = seed_site(&app).await;

    for (status, blocked) in [
        (AnimalStatus::Transferred, true),
        (AnimalStatus::Euthanized, false),
        (AnimalStatus::SuddenDeath, false),
    ] {
        let label = format!("{status:?}");
        let tag = common::free_ear_tag(&app.db_pool).await;
        let old = seed_animal(&app, &site, status, "ET").await;
        sqlx::query("UPDATE animals SET ear_tag = $2 WHERE id = $1")
            .bind(old)
            .bind(&tag)
            .execute(&app.db_pool)
            .await
            .expect("set ear_tag");
        let res = app
            .auth_post(
                "/api/v1/animals",
                &json!({
                    "ear_tag": tag, "breed": "white", "gender": "female",
                    "birth_date": "2024-01-01", "entry_date": "2026-01-15",
                    "entry_weight": 25.5, "pen_location": site.pen_code, "force_create": true
                }),
                &token,
            )
            .await;
        let code = res.status();
        let text = res.text().await.unwrap_or_default();
        if blocked {
            assert_eq!(code.as_u16(), 409, "{label}：{text}");
        } else {
            assert!(
                code.is_success(),
                "{label} 應可重用耳號，實得 {code}：{text}"
            );
        }
    }
}

/// 顯示的頭數直接數在場動物：死亡、刪除後立即正確，與資料表另存的數字無關。
#[tokio::test]
#[serial]
async fn displayed_count_follows_animals_that_left() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let (site, dying) = site_with_two(&app).await;
    let deleted = seed_animal(&app, &site, AnimalStatus::Completed, "LV").await;
    assert_eq!(common::displayed_pen_count(&app, site.pen).await, 3);

    post_ok(
        &app,
        &token,
        &format!("/api/v1/animals/{dying}/sacrifice"),
        &json!({
            "sacrifice_date": "2026-06-15", "confirmed_sacrifice": true,
            "signature": { "password": admin_password() }
        }),
    )
    .await;
    assert_eq!(common::displayed_pen_count(&app, site.pen).await, 2);

    post_ok(
        &app,
        &token,
        &format!("/api/v1/animals/{deleted}/delete"),
        &json!({ "reason": "離場測試" }),
    )
    .await;
    assert_eq!(common::displayed_pen_count(&app, site.pen).await, 1);
}
