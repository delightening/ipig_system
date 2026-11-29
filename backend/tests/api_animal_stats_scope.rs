//! 動物統計（`GET /api/v1/animals/stats`）的讀取範圍回歸測試。
//!
//! 守的規則：沒有 `animal.animal.view_all` 的人，統計只計自己可存取之計畫底下的動物——
//! 別人計畫的動物與未掛計畫的動物都不計。
//!
//! 舊行為：端點只檢查「持有 view_all 或 view_project」就放行，`AnimalService::stats`
//! 查全場 `animals`，只持 `view_project` 的 PI 因此拿到全場各狀態頭數與各棟在欄數。
//! 洩漏的只有聚合數字，但違反「動物資料都要套計畫邊界」。
//!
//! 放行對照組用非管理員的全場角色（VET），不用 admin（admin 繞過所有權限檢查）。
//! 角色代碼來源：`src/startup/permissions.rs` 的 `"PI"`、`"VET"` 區塊。

mod common;

use common::TestApp;
use serial_test::serial;
use uuid::Uuid;

use erp_backend::services::AuthService;

const PASSWORD: &str = "iPig$ecure1";

// ── fixtures（與 api_animal_list_scope.rs 同型）─────────────────────────────

async fn seed_user(app: &TestApp, label: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_active, must_change_password)
           VALUES ($1, $2, 'fake', $3, true, false)"#,
    )
    .bind(id)
    .bind(format!(
        "as-scope-{label}-{}@test.local",
        &Uuid::new_v4().to_string()[..8]
    ))
    .bind(format!("as scope {label}"))
    .execute(&app.db_pool)
    .await
    .expect("insert user");
    id
}

async fn seed_login_user(app: &TestApp, label: &str, role_code: &str) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let email = format!(
        "as-scope-{label}-{}@test.local",
        &Uuid::new_v4().to_string()[..8]
    );
    let hash = AuthService::hash_password(PASSWORD).expect("hash password");
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
           VALUES ($1, $2, $3, $4, true, true, false)"#,
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .bind(format!("as scope {label}"))
    .execute(&app.db_pool)
    .await
    .expect("insert login user");
    let assigned = sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = $2",
    )
    .bind(id)
    .bind(role_code)
    .execute(&app.db_pool)
    .await
    .expect("assign role");
    // 角色代碼打錯時會安靜地寫入 0 列、使用者變成零角色；直接擋下。
    assert_eq!(
        assigned.rows_affected(),
        1,
        "角色代碼 {role_code} 不存在，fixture 無效"
    );
    let token = app.login(&email, PASSWORD).await.expect("login 應成功");
    (id, token)
}

async fn seed_protocol(app: &TestApp, pi: Uuid) -> String {
    let unique = &Uuid::new_v4().to_string()[..8];
    let iacuc_no = format!("IACUCAS-{unique}");
    sqlx::query(
        r#"INSERT INTO protocols (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by, created_at, updated_at)
           VALUES ($1, $2, $3, 'animal stats scope', 'APPROVED'::protocol_status, $4, $4, NOW(), NOW())"#,
    )
    .bind(Uuid::new_v4())
    .bind(format!("PAS-{unique}"))
    .bind(&iacuc_no)
    .bind(pi)
    .execute(&app.db_pool)
    .await
    .expect("insert protocol");
    iacuc_no
}

async fn seed_animal(app: &TestApp, iacuc_no: Option<&str>) {
    seed_animal_in_pen(app, iacuc_no, None).await;
}

/// 與 `seed_animal` 相同，另可指定 `pen_location`（欄位代碼）。
async fn seed_animal_in_pen(app: &TestApp, iacuc_no: Option<&str>, pen_code: Option<&str>) {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO animals (id, ear_tag, breed, gender, entry_date, iacuc_no, pen_location) \
         VALUES ($1, $2, 'LYD', 'male', CURRENT_DATE, $3, $4)",
    )
    .bind(id)
    // animals.ear_tag 是 varchar(10)：1 碼前綴 + 8 碼 hex。
    .bind(format!("S{}", &id.simple().to_string()[..8]))
    .bind(iacuc_no)
    .bind(pen_code)
    .execute(&app.db_pool)
    .await
    .expect("seed animal");
}

/// 建一條獨立的 facility→building→zone→pen 鏈，回傳 (building_code, pen_code)。
///
/// 代碼全部帶隨機尾碼：`pen_counts_by_building` 以 `pens.code = animals.pen_location`
/// 比對，且 `pens.code` 沒有全域唯一性，重名會讓斷言歸屬到別的棟。
async fn seed_building_with_pen(app: &TestApp) -> (String, String) {
    let s = Uuid::new_v4().simple().to_string();
    let (fid, bid, zid) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let building_code = format!("SB{}", &s[..8]);
    let pen_code = format!("SP{}", &s[8..16]);
    sqlx::query("INSERT INTO facilities (id, code, name) VALUES ($1, $2, '統計範圍測試場')")
        .bind(fid)
        .bind(format!("SF{}", &s[16..24]))
        .execute(&app.db_pool)
        .await
        .expect("insert facility");
    sqlx::query(
        "INSERT INTO buildings (id, facility_id, code, name) VALUES ($1, $2, $3, '統計範圍測試棟')",
    )
    .bind(bid)
    .bind(fid)
    .bind(&building_code)
    .execute(&app.db_pool)
    .await
    .expect("insert building");
    sqlx::query("INSERT INTO zones (id, building_id, code) VALUES ($1, $2, $3)")
        .bind(zid)
        .bind(bid)
        .bind(format!("SZ{}", &s[24..32]))
        .execute(&app.db_pool)
        .await
        .expect("insert zone");
    sqlx::query("INSERT INTO pens (id, zone_id, code, capacity) VALUES ($1, $2, $3, 0)")
        .bind(Uuid::new_v4())
        .bind(zid)
        .bind(&pen_code)
        .execute(&app.db_pool)
        .await
        .expect("insert pen");
    (building_code, pen_code)
}

/// 打統計端點，回傳整包 JSON。
async fn stats_json(app: &TestApp, token: &str) -> serde_json::Value {
    let res = app.auth_get("/api/v1/animals/stats", token).await;
    let status = res.status().as_u16();
    let body = res.text().await.unwrap_or_default();
    assert_eq!(status, 200, "統計應回 200，實得 {status}，body={body}");
    serde_json::from_str(&body).expect("parse stats response")
}

/// 打統計端點，回傳 `total`。
async fn stats_total(app: &TestApp, token: &str) -> i64 {
    stats_json(app, token).await["total"]
        .as_i64()
        .expect("total 應為整數")
}

// ── 只統計自己計畫的動物 ──────────────────────────────────────────────────

#[tokio::test]
#[serial]
async fn pi_stats_count_only_own_protocol_animals() {
    let app = TestApp::spawn().await;
    let (pi, pi_token) = seed_login_user(&app, "pi", "PI").await;
    let other_pi = seed_user(&app, "other-pi").await;
    let own = seed_protocol(&app, pi).await;
    let other = seed_protocol(&app, other_pi).await;

    // 自己計畫 2 隻；別人計畫 3 隻、未掛計畫 1 隻都不該計入。
    seed_animal(&app, Some(&own)).await;
    seed_animal(&app, Some(&own)).await;
    seed_animal(&app, Some(&other)).await;
    seed_animal(&app, Some(&other)).await;
    seed_animal(&app, Some(&other)).await;
    seed_animal(&app, None).await;

    assert_eq!(
        stats_total(&app, &pi_token).await,
        2,
        "PI 的統計只應計自己計畫底下的動物"
    );
}

/// 第二條查詢（`pen_counts_by_building`）與 `pen_animals_count` 獨立受保護：
/// 只斷言 `total` 的話，這兩處的範圍條件被拿掉測試仍會過。
#[tokio::test]
#[serial]
async fn pi_pen_counts_only_cover_own_protocol_animals() {
    let app = TestApp::spawn().await;
    let (pi, pi_token) = seed_login_user(&app, "pen-pi", "PI").await;
    let other_pi = seed_user(&app, "pen-other-pi").await;
    let own = seed_protocol(&app, pi).await;
    let other = seed_protocol(&app, other_pi).await;
    let (own_building, own_pen) = seed_building_with_pen(&app).await;
    let (other_building, other_pen) = seed_building_with_pen(&app).await;
    let (unassigned_building, unassigned_pen) = seed_building_with_pen(&app).await;

    // 自己計畫 2 隻在欄；別人計畫 3 隻、未掛計畫 1 隻也在欄，都不該計入。
    seed_animal_in_pen(&app, Some(&own), Some(&own_pen)).await;
    seed_animal_in_pen(&app, Some(&own), Some(&own_pen)).await;
    for _ in 0..3 {
        seed_animal_in_pen(&app, Some(&other), Some(&other_pen)).await;
    }
    seed_animal_in_pen(&app, None, Some(&unassigned_pen)).await;

    let stats = stats_json(&app, &pi_token).await;
    assert_eq!(
        stats["pen_animals_count"].as_i64(),
        Some(2),
        "在欄頭數只應計自己計畫底下的動物"
    );
    let by_building = stats["pen_counts_by_building"]
        .as_object()
        .expect("pen_counts_by_building 應為物件");
    assert_eq!(
        by_building.get(&own_building).and_then(|v| v.as_i64()),
        Some(2),
        "自己計畫所在的棟應計 2"
    );
    assert!(
        !by_building.contains_key(&other_building),
        "別人計畫所在的棟不得出現在分棟統計：{by_building:?}"
    );
    assert!(
        !by_building.contains_key(&unassigned_building),
        "未掛計畫動物所在的棟不得出現在分棟統計：{by_building:?}"
    );
}

#[tokio::test]
#[serial]
async fn pi_without_any_protocol_gets_zero_stats() {
    let app = TestApp::spawn().await;
    let (_pi, pi_token) = seed_login_user(&app, "lonely-pi", "PI").await;
    let other_pi = seed_user(&app, "other-pi").await;
    let other = seed_protocol(&app, other_pi).await;
    seed_animal(&app, Some(&other)).await;
    seed_animal(&app, None).await;

    assert_eq!(
        stats_total(&app, &pi_token).await,
        0,
        "沒有任何計畫的 PI 不應看到任何動物的統計"
    );
}

/// 空邊界（`Some(&[])`）下，在欄頭數與分棟統計都必須為空，不能退化成「不限」。
#[tokio::test]
#[serial]
async fn pi_without_any_protocol_gets_empty_pen_counts() {
    let app = TestApp::spawn().await;
    let (_pi, pi_token) = seed_login_user(&app, "lonely-pen-pi", "PI").await;
    let other_pi = seed_user(&app, "pen-other-pi").await;
    let other = seed_protocol(&app, other_pi).await;
    let (_building, pen) = seed_building_with_pen(&app).await;
    seed_animal_in_pen(&app, Some(&other), Some(&pen)).await;
    seed_animal_in_pen(&app, None, Some(&pen)).await;

    let stats = stats_json(&app, &pi_token).await;
    assert_eq!(
        stats["pen_animals_count"].as_i64(),
        Some(0),
        "沒有任何計畫的 PI 不應看到在欄頭數"
    );
    assert!(
        stats["pen_counts_by_building"]
            .as_object()
            .expect("pen_counts_by_building 應為物件")
            .is_empty(),
        "沒有任何計畫的 PI 分棟統計應為空：{:?}",
        stats["pen_counts_by_building"]
    );
}

// ── 對照組：全場角色仍看到全場 ────────────────────────────────────────────

#[tokio::test]
#[serial]
async fn facility_wide_reader_still_sees_everything() {
    let app = TestApp::spawn().await;
    let (_vet, vet_token) = seed_login_user(&app, "vet", "VET").await;
    let other_pi = seed_user(&app, "other-pi").await;
    let other = seed_protocol(&app, other_pi).await;

    let before = stats_total(&app, &vet_token).await;
    seed_animal(&app, Some(&other)).await;
    seed_animal(&app, None).await;
    let after = stats_total(&app, &vet_token).await;

    assert_eq!(
        after,
        before + 2,
        "全場角色應看到所有動物，含別人計畫與未掛計畫的"
    );
}

/// 對照組：全場角色的分棟統計仍涵蓋別人計畫與未掛計畫的動物。
#[tokio::test]
#[serial]
async fn facility_wide_reader_still_sees_everything_in_pen_counts() {
    let app = TestApp::spawn().await;
    let (_vet, vet_token) = seed_login_user(&app, "pen-vet", "VET").await;
    let other_pi = seed_user(&app, "pen-other-pi").await;
    let other = seed_protocol(&app, other_pi).await;
    let (other_building, other_pen) = seed_building_with_pen(&app).await;
    let (free_building, free_pen) = seed_building_with_pen(&app).await;
    seed_animal_in_pen(&app, Some(&other), Some(&other_pen)).await;
    seed_animal_in_pen(&app, None, Some(&free_pen)).await;

    let stats = stats_json(&app, &vet_token).await;
    let by_building = stats["pen_counts_by_building"]
        .as_object()
        .expect("pen_counts_by_building 應為物件");
    assert_eq!(
        by_building.get(&other_building).and_then(|v| v.as_i64()),
        Some(1),
        "全場角色應看到別人計畫所在的棟"
    );
    assert_eq!(
        by_building.get(&free_building).and_then(|v| v.as_i64()),
        Some(1),
        "全場角色應看到未掛計畫動物所在的棟"
    );
}
