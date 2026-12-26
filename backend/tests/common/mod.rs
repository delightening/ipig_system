#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;

use reqwest::{Client, Response};
use serde::{de::DeserializeOwned, Serialize};
use sqlx::PgPool;
use tokio::net::TcpListener;

pub mod test_db;

/// Reusable test application that spawns a real Axum server on a random port.
pub struct TestApp {
    pub address: String,
    pub db_pool: PgPool,
    pub client: Client,
}

/// 確保測試庫裡有一個合成、無容量上限的啟用欄位 `A01`，回傳 `(zone_id, building_id)`。
///
/// 動物的寫入端以 `pen_id` 為唯一來源：欄位代碼對不到真實的啟用欄位就回 400。
/// 多數既有 fixture 用 `A-01` 當欄位。測試庫的區／欄位可能被其他測試清掉（全庫匯入測試會
/// TRUNCATE），所以這裡自帶一組 設施→棟→區→欄位，並用 advisory lock 序列化並發 spawn，
/// 以免同一代碼被建成多個啟用欄位（那會變成「歧義」而回 400）。
pub async fn ensure_fixture_pen(pool: &PgPool) -> (uuid::Uuid, uuid::Uuid) {
    let mut tx = pool.begin().await.expect("begin fixture tx");
    sqlx::query("SELECT pg_advisory_xact_lock(7313170)")
        .execute(&mut *tx)
        .await
        .expect("fixture advisory lock");

    let zone: Option<(uuid::Uuid, uuid::Uuid)> =
        sqlx::query_as("SELECT id, building_id FROM zones WHERE code = 'ZXT' LIMIT 1")
            .fetch_optional(&mut *tx)
            .await
            .expect("find fixture zone");
    let (zone_id, building_id) = match zone {
        Some(found) => found,
        None => {
            let facility_id = uuid::Uuid::new_v4();
            let building_id = uuid::Uuid::new_v4();
            let zone_id = uuid::Uuid::new_v4();
            sqlx::query("INSERT INTO facilities (id, code, name) VALUES ($1, $2, '測試場')")
                .bind(facility_id)
                .bind(format!("FXT{}", &facility_id.simple().to_string()[..6]))
                .execute(&mut *tx)
                .await
                .expect("insert fixture facility");
            sqlx::query(
                "INSERT INTO buildings (id, facility_id, code, name) VALUES ($1, $2, $3, '測試棟')",
            )
            .bind(building_id)
            .bind(facility_id)
            .bind(format!("BXT{}", &building_id.simple().to_string()[..6]))
            .execute(&mut *tx)
            .await
            .expect("insert fixture building");
            sqlx::query("INSERT INTO zones (id, building_id, code) VALUES ($1, $2, 'ZXT')")
                .bind(zone_id)
                .bind(building_id)
                .execute(&mut *tx)
                .await
                .expect("insert fixture zone");
            (zone_id, building_id)
        }
    };

    // 「是否已有 A01」要用與正式查詢相同的正規化（補零、大小寫、去連字號）判斷：
    // 若已有存成 `A1` 的啟用欄位，正式查詢視為同一個 `A01`，這裡再建一個 `A01` 會讓
    // 之後的 `A-01` 請求變成歧義。動態 SQL 已審視：只拼入寫死的運算式，沒有使用者輸入。
    let canonical_code = erp_backend::repositories::pen::canonical_code_expr("code");
    let seed_pen_sql = format!(
        "INSERT INTO pens (id, zone_id, code, capacity, current_count) \
         SELECT $1, $2, 'A01', 0, 0 \
         WHERE NOT EXISTS (SELECT 1 FROM pens WHERE is_active AND {canonical_code} = 'A01')"
    );
    sqlx::query(sqlx::AssertSqlSafe(seed_pen_sql))
        .bind(uuid::Uuid::new_v4())
        .bind(zone_id)
        .execute(&mut *tx)
        .await
        .expect("seed fixture pen A01");

    // 全新資料庫（含 CI）的種子資料（003_seed.sql）已有容量 = 1 的真實 `A01`，上面的條件式
    // 補欄位因此略過；多個測試會在 `A-01` 建多隻動物，容量 1 會讓第二隻起被擋成「已滿」。
    // 測試通用的 `A01` 一律放寬為不限容量（0 = 不限）。
    let relax_capacity_sql = format!(
        "UPDATE pens SET capacity = 0 \
         WHERE is_active AND {canonical_code} = 'A01' AND capacity <> 0"
    );
    sqlx::query(sqlx::AssertSqlSafe(relax_capacity_sql))
        .execute(&mut *tx)
        .await
        .expect("relax fixture pen A01 capacity");

    tx.commit().await.expect("commit fixture tx");
    (zone_id, building_id)
}

#[derive(Debug, serde::Deserialize)]
pub struct LoginResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: i64,
}

/// 配一個**目前沒有任何「非終態」動物在用**的三位數耳號。
///
/// # 為什麼不能用亂數
///
/// 耳號受 `validate_ear_tag` 限制**只能是三位數**（`models/animal/requests.rs`），
/// 即整個系統只有 100–999 共 900 個值——這是真實業務規則，測試不能繞過。它是
/// **有限資源，該用「配置」而非「抽籤」**：多個測試檔在同一顆共用測試 DB 上抽
/// 三位數亂號，累積後必然發生生日碰撞（本函數取代的舊作法就是這樣間歇紅）。
///
/// 碰撞的後果是 409：`guard_duplicate_ear_tag`（`services/animal/core/write.rs`）
/// 擋「同耳號**且**同出生日期的存活動物」，且其 doc comment 明寫 `force_create`
/// 跳不過這條。舊測試不帶 `birth_date` → 全為 `NULL` → `None == None` 恆真 →
/// 複合鍵退化成單鍵，耳號一撞就失敗。
///
/// # 為什麼這樣就保證不撞
///
/// 本函數回傳的耳號在查詢當下**沒有任何非終態動物使用**，故守衛的 `existing`
/// 為空、直接放行——與 `birth_date` 給什麼無關。查詢條件與守衛本身完全一致
/// （`deleted_at IS NULL AND status NOT IN ('euthanized','sudden_death')`）。
///
/// # 為什麼不用 `OFFSET` 分散並行呼叫者（2026-08-24 CodeRabbit 於 PR #17 指出）
///
/// 舊版用一個 process 內單調遞增的 `AtomicI64` 當 `OFFSET`，想讓並行呼叫者各自
/// 取到不同空號。但**序號單調遞增、候選集合卻是遞減的**，兩者方向相反：
/// 從 900 個全空的池子配了 450 次之後，`OFFSET 450` 打進只剩 450 列的集合會回
/// `None`，於是 panic 說「耳號已用盡」——**而當下其實還有 450 個空號**。
/// 那句錯誤訊息會把人導去重建 DB，找錯方向。
///
/// 移除 `OFFSET` 之後並行安全性沒有變差，因為它原本要防的事情已經由
/// `create_animal_with_free_ear_tag` 的**撞號重試**接手：兩個呼叫者就算拿到
/// 同一個空號，也只有一個能通過 DB 的唯一約束，輸的那個換一個再試。
/// 重試對競爭者是誰無關，比 `OFFSET` 能涵蓋的範圍更大（`OFFSET` 對跨 process
/// 本來就無效）。
///
/// ⚠️ 因此本函式**不該被直接呼叫**——請一律走 `create_animal_with_free_ear_tag`，
/// 否則就會退回沒有重試保護的 TOCTOU 狀態。
/// 耳號候選空間的**單一來源**：`validate_ear_tag`（`models/animal/requests.rs`）
/// 限制耳號只能是三位數，即 100–999 共 900 個值。
///
/// 抽成常數是因為這個範圍原本同時寫死在兩個地方——`free_ear_tag` 的
/// `generate_series(100, 999)` 與 `create_animal_with_free_ear_tag` 的重試上限。
/// 兩者漂移的話，重試上限會小於候選空間，並行時就會在池子還有空號時誤報用盡
/// （2026-08-24 CodeRabbit 於 PR #17 指出的正是這個失效模式）。
pub const EAR_TAG_MIN: u32 = 100;
pub const EAR_TAG_MAX: u32 = 999;
/// 候選空間大小，同時是撞號重試的上限。
pub const EAR_TAG_SPACE: usize = (EAR_TAG_MAX - EAR_TAG_MIN + 1) as usize;

pub async fn free_ear_tag(pool: &PgPool) -> String {
    // ⚠️ 範圍用 bind 參數帶進去，不要用 format! 組 SQL——本專案有
    // 「dynamic SQL strings should be audited for possible injections」的
    // 編譯期守衛，format! 會直接編譯失敗。用 bind 同時達成兩件事：
    // 過得了守衛，而且範圍真的來自 EAR_TAG_MIN/MAX 常數，不會與
    // create_animal_with_free_ear_tag 的重試上限漂移。
    let tag: Option<String> = sqlx::query_scalar(
        r#"
        SELECT lpad(g::text, 3, '0')
        FROM generate_series($1::int, $2::int) g
        WHERE NOT EXISTS (
            SELECT 1 FROM animals a
            WHERE a.ear_tag = lpad(g::text, 3, '0')
              AND a.deleted_at IS NULL
              AND a.status NOT IN ('euthanized', 'sudden_death')
        )
        ORDER BY g
        LIMIT 1
        "#,
    )
    .bind(EAR_TAG_MIN as i32)
    .bind(EAR_TAG_MAX as i32)
    .fetch_optional(pool)
    .await
    .expect("query free ear tag");

    // 用盡時明確報錯，好過讓呼叫端拿到神秘的 409。
    // 移除 OFFSET 後這句話才真的成立：回 None 就是候選集合真的空了。
    tag.expect("測試 DB 已無可用的三位數耳號（100–999 全被非終態動物佔用），請重建測試 DB")
}

/// 建立測試動物：配置一個空耳號 → 送出建立請求 → **撞號就換一個重試**。
/// 回傳建立成功後的動物 JSON。
///
/// `build_body` 收到配置好的耳號，回傳完整的建立請求 body——各測試檔的欄位
/// 不盡相同（有的帶 `pen_location`、有的不帶），故由呼叫端自己組。
///
/// # 為什麼需要重試（2026-08-24，CodeRabbit 於 PR #17 指出）
///
/// `free_ear_tag` 只是「讀取當下沒人在用的耳號」，它與後續的建立請求之間存在
/// TOCTOU 空隙：另一個 **process** 可以在這兩步之間搶走同一個耳號。
/// `free_ear_tag` 的 `AtomicI64` 只序列化**同一個 process 內**的呼叫者，
/// 對跨 process 無效。
///
/// ⚠️ 原本的 doc comment 主張「測試 binary 之間 cargo 是循序執行的，故跨 binary
/// 也安全」——那句話對 `cargo test` 成立，但它是**對執行環境的假設**，不是對
/// 機制的保證：換成 `cargo nextest`、或兩個開發者同時對同一顆共用測試 DB 跑測試，
/// 假設就破了。
///
/// 修法刻意**不是**把配置做成 DB 層原子操作——動物建立走 HTTP API，交易無法
/// 跨越那個邊界。改成讓 **DB 的唯一約束當最終仲裁者，輸了就換一個再試**：
/// 這個機制對競爭者是誰完全無關（同 process 的另一條 task、另一個 process、
/// 甚至另一台機器都一樣），因此比原本的環境假設更強。
///
/// 驗證方式見 `api_glp_record_lock.rs` 的
/// `create_animal_survives_cross_process_ear_tag_theft`：它真的 spawn 一個
/// **另一個 OS process** 在空隙中搶走耳號，確認本函式仍能完成建立。
pub async fn create_animal_with_free_ear_tag(
    app: &TestApp,
    token: &str,
    build_body: impl Fn(&str) -> serde_json::Value,
) -> serde_json::Value {
    // 上限必須是**整個候選空間**（三位數耳號 100–999 共 900 個），不能是小常數。
    //
    // ⚠️ 2026-08-24 CodeRabbit 於 PR #17 指出：移除 `OFFSET` 之後，`free_ear_tag`
    // 永遠回傳「當下第一個空號」，所以並行呼叫者**每一輪都會撞在同一個耳號上**，
    // 每輪只有一個人成功。原本設 8 的話，第 9 個並行呼叫者會連吃 8 次 409 然後
    // panic 說「耳號用盡」——而當下還有 892 個空號可用，訊息完全誤導。
    //
    // 用 EAR_TAG_SPACE 是因為那就是撞光所有候選的次數上限：真的跑滿仍失敗，
    // 代表池子確實空了，這時報「用盡」才是誠實的。這個迴圈不會白跑——
    // 每一輪都有人成功佔走一個耳號，所以總次數受候選空間限制而非無界。
    //
    // ⚠️ 直接用 EAR_TAG_SPACE 而不是再寫一次 900：那個範圍同時被
    // free_ear_tag 的 generate_series 使用，兩處各自寫死會漂移。
    const MAX_ATTEMPTS: usize = EAR_TAG_SPACE;
    let mut last_failure = String::new();

    for attempt in 1..=MAX_ATTEMPTS {
        let ear_tag = free_ear_tag(&app.db_pool).await;
        let body = build_body(&ear_tag);
        let res = app.auth_post("/api/v1/animals", &body, token).await;
        let status = res.status();
        let text = res.text().await.unwrap_or_default();

        if status.is_success() {
            return serde_json::from_str(&text).expect("parse created animal json");
        }

        // 只有「耳號重複」這一種 409 才重試。其他失敗（欄位驗證、權限…）
        // 重試多少次都不會變好，直接讓測試紅燈並帶出原始訊息。
        let is_ear_tag_conflict = status.as_u16() == 409 && text.contains("耳號");
        last_failure = format!("attempt {attempt}: {status} body={text}");
        assert!(
            is_ear_tag_conflict,
            "建立動物失敗（非耳號衝突，不重試）：{last_failure}"
        );
    }

    panic!("建立動物連續 {MAX_ATTEMPTS} 次都撞到耳號衝突，最後一次：{last_failure}");
}

impl TestApp {
    /// Spawn the full application on a random OS-assigned port.
    ///
    /// **Requires `TEST_DATABASE_URL`**（不 fallback 到 `DATABASE_URL`）指向一個
    /// 獨立的丟棄用 PostgreSQL；migration 由本函式自行執行。
    ///
    /// 開發機的 `DATABASE_URL` 指向 prod，fallback 會讓整合測試寫進正式庫，
    /// 見 CLAUDE.md「禁止在 prod 跑 backend 整合測試」。
    ///
    /// 光要求變數存在還不夠——它不檢查變數指向哪裡。實際的隔離判斷在
    /// [`test_db::connect_disposable`]：在 migration 與任何寫入之前驗證目標資料庫
    /// **本身**是丟棄用測試庫（標記表 + 核心業務表為空），不看它的名字。
    pub async fn spawn() -> Self {
        // R28-2：擴大 conn pool 至 15，讓 concurrent audit write 整合測試
        // 可跑 10 並發（原 max_connections=5 限制 → 只能跑 3 並發）。
        // 5 仍足以支援單請求 backend test，15 換取 concurrent test 強度。
        let pool = test_db::connect_disposable(15).await;

        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .expect("Failed to run migrations on test database");

        // Minimal config for testing
        std::env::set_var("HOST", "127.0.0.1");
        std::env::set_var("PORT", "0"); // will be overridden by listener
        std::env::set_var("COOKIE_SECURE", "false");
        std::env::set_var("SEED_DEV_USERS", "false");
        std::env::set_var("DISABLE_CSRF_FOR_TESTS", "true");
        // R66-B2：固定測試用 AEAD 金鑰（base64 of 32 bytes，非機密）— 讓 2FA 加密路徑可跑。
        if std::env::var("ENCRYPTION_KEY").is_err() {
            std::env::set_var("ENCRYPTION_KEY", format!("{}=", "A".repeat(43)));
        }
        if std::env::var("JWT_EC_PRIVATE_KEY").is_err() {
            // 固定測試用 EC P-256 金鑰（來自 jsonwebtoken crate 官方測試金鑰，非機密）
            std::env::set_var(
                "JWT_EC_PRIVATE_KEY",
                "-----BEGIN PRIVATE KEY-----\n\
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgWTFfCGljY6aw3Hrt\n\
kHmPRiazukxPLb6ilpRAewjW8nihRANCAATDskChT+Altkm9X7MI69T3IUmrQU0L\n\
950IxEzvw/x5BMEINRMrXLBJhqzO9Bm+d6JbqA21YQmd1Kt4RzLJR1W+\n\
-----END PRIVATE KEY-----\n",
            );
            std::env::set_var(
                "JWT_EC_PUBLIC_KEY",
                "-----BEGIN PUBLIC KEY-----\n\
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEw7JAoU/gJbZJvV+zCOvU9yFJq0FN\n\
C/edCMRM78P8eQTBCDUTK1ywSYaszvQZvneiW6gNtWEJndSreEcyyUdVvg==\n\
-----END PUBLIC KEY-----\n",
            );
        }
        // 確保測試用 admin 密碼與 login_as_admin() 回退值一致
        if std::env::var("ADMIN_INITIAL_PASSWORD")
            .ok()
            .filter(|s| !s.is_empty())
            .is_none()
        {
            std::env::set_var("ADMIN_INITIAL_PASSWORD", "iPig$ecure1");
        }
        // 測試環境標記為 CI，避免 must_change_password = true 影響登入
        if std::env::var("CI").is_err() {
            std::env::set_var("CI", "1");
        }

        // 確保 uploads 目錄存在（health check 需要）
        let uploads_dir = std::path::Path::new("./uploads");
        if !uploads_dir.exists() {
            std::fs::create_dir_all(uploads_dir).expect("Failed to create uploads dir");
        }

        let config =
            erp_backend::config::Config::from_env().expect("Failed to build Config from env");
        let config = Arc::new(config);

        let geoip = erp_backend::services::GeoIpService::new("/nonexistent");
        let jwt_blacklist = erp_backend::middleware::JwtBlacklist::new();

        // R26-2: 初始化 HMAC key（audit chain 驗證測試需要）。
        // 優先順序：AUDIT_HMAC_KEY env > config.audit_hmac_key > 測試 fallback。
        // init_hmac_key 內部用 OnceLock::set，多次呼叫除第一次外都 no-op，
        // 並發安全。
        let test_hmac_key = std::env::var("AUDIT_HMAC_KEY")
            .ok()
            .filter(|s| s.len() >= 44) // 同步 config.rs::audit_hmac_key 最小長度
            .or_else(|| config.audit_hmac_key.clone())
            .unwrap_or_else(|| "test-hmac-key-do-not-use-in-prod-base64-padding".to_string());
        erp_backend::services::AuditService::init_hmac_key(Some(test_hmac_key));

        // Startup: ensure schema, admin, permissions
        // 測試環境使用 ensure_admin_user_after_import，強制將 admin 密碼重設為
        // 目前 ADMIN_INITIAL_PASSWORD 的值，避免 DB 中殘留舊密碼導致登入失敗
        let _ = erp_backend::startup::ensure_schema(&pool).await;
        let _ = erp_backend::startup::ensure_admin_user_after_import(&pool, &config).await;
        let _ = erp_backend::startup::ensure_required_permissions(&pool).await;
        let _ = erp_backend::startup::ensure_all_role_permissions(&pool).await;

        // 預設指向一個沒有人在聽的位址：絕大多數測試不會打到 print-pdf。
        // 需要匯出端點真的回 PDF 的測試，自己起一個替身服務並設 TEST_PDF_SERVICE_URL。
        let pdf_service_url = std::env::var("TEST_PDF_SERVICE_URL")
            .unwrap_or_else(|_| "http://localhost:9210".to_string());
        let pdf_service = erp_backend::PdfServiceClient::new(&pdf_service_url, "test-token");

        // R28-M5：TestApp 也提供 PrometheusHandle 讓 /api/health metrics
        // 健檢回 "up"。install_recorder 是 process-global 一次性，跨多個
        // TestApp::spawn() 呼叫須用 OnceLock 共享。
        use std::sync::OnceLock;
        static METRICS_HANDLE: OnceLock<metrics_exporter_prometheus::PrometheusHandle> =
            OnceLock::new();
        let metrics_handle = METRICS_HANDLE
            .get_or_init(|| {
                metrics_exporter_prometheus::PrometheusBuilder::new()
                    .install_recorder()
                    .expect("install Prometheus recorder for tests")
            })
            .clone();

        let state = erp_backend::AppState {
            db: pool.clone(),
            config,
            geoip,
            jwt_blacklist,
            metrics_handle: Some(metrics_handle),
            pdf_service,
            permission_cache: erp_backend::build_permission_cache(),
            shutdown_token: tokio_util::sync::CancellationToken::new(),
        };

        let app = erp_backend::routes::api_routes(state);

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("Failed to bind random port");
        let addr: SocketAddr = listener
            .local_addr()
            .expect("Failed to get listener address");

        tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .expect("Failed to start Axum server");
        });

        let client = Client::builder()
            .cookie_store(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("Failed to build HTTP client");

        // 動物的寫入端以 pen_id 為唯一來源：欄位代碼必須對到真實存在的啟用欄位，
        // 否則回 400。多數既有 fixture 用 `A-01` 當欄位，這裡冪等地補一個合成的無容量上限欄位
        // （capacity = 0 表示不限），以部分唯一索引 (zone_id, code) 擋住並發 spawn 的重複建立。
        ensure_fixture_pen(&pool).await;

        TestApp {
            address: format!("http://127.0.0.1:{}", addr.port()),
            db_pool: pool,
            client,
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.address, path)
    }

    /// Login with email/password and return the access token.
    pub async fn login(&self, email: &str, password: &str) -> Option<String> {
        let res = self
            .client
            .post(self.url("/api/v1/auth/login"))
            .json(&serde_json::json!({ "email": email, "password": password }))
            .send()
            .await
            .ok()?;

        if !res.status().is_success() {
            return None;
        }

        let body: LoginResponse = res.json().await.ok()?;
        Some(body.access_token)
    }

    /// Login as admin (uses ADMIN_EMAIL / ADMIN_INITIAL_PASSWORD from env or defaults).
    pub async fn login_as_admin(&self) -> String {
        let email = std::env::var("ADMIN_EMAIL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "admin@ipigsystem.asia".to_string());
        let password = std::env::var("ADMIN_INITIAL_PASSWORD")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "iPig$ecure1".to_string());

        self.login(&email, &password)
            .await
            .expect("Admin login failed — check ADMIN_EMAIL and ADMIN_INITIAL_PASSWORD env vars")
    }

    /// 建立一個帶指定角色、可登入的新使用者並回傳 access token。
    ///
    /// 給「申請人與審核人必須是不同人」這類職責分離的測試用：`login_as_admin` 永遠是同一個帳號。
    pub async fn login_new_user_with_role(&self, label: &str, role_code: &str) -> String {
        const PASSWORD: &str = "NewUser$Pw1";
        let id = uuid::Uuid::new_v4();
        let email = format!("t-{label}-{}@test.local", &id.simple().to_string()[..8]);
        let hash = erp_backend::services::AuthService::hash_password(PASSWORD)
            .expect("hash password for test user");
        sqlx::query(
            "INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password) \
             VALUES ($1, $2, $3, $4, true, true, false)",
        )
        .bind(id)
        .bind(&email)
        .bind(&hash)
        .bind(format!("test {label}"))
        .execute(&self.db_pool)
        .await
        .expect("insert test user");
        sqlx::query(
            "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = $2",
        )
        .bind(id)
        .bind(role_code)
        .execute(&self.db_pool)
        .await
        .expect("assign role to test user");
        self.login(&email, PASSWORD)
            .await
            .expect("login as newly seeded test user")
    }

    /// Authenticated GET request.
    pub async fn auth_get(&self, path: &str, token: &str) -> Response {
        self.client
            .get(self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .expect("Request failed")
    }

    /// Authenticated POST with JSON body.
    pub async fn auth_post<T: Serialize>(&self, path: &str, body: &T, token: &str) -> Response {
        self.client
            .post(self.url(path))
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .expect("Request failed")
    }

    /// Authenticated PUT with JSON body.
    pub async fn auth_put<T: Serialize>(&self, path: &str, body: &T, token: &str) -> Response {
        self.client
            .put(self.url(path))
            .bearer_auth(token)
            .json(body)
            .send()
            .await
            .expect("Request failed")
    }

    /// Authenticated DELETE request.
    pub async fn auth_delete(&self, path: &str, token: &str) -> Response {
        self.client
            .delete(self.url(path))
            .bearer_auth(token)
            .send()
            .await
            .expect("Request failed")
    }

    /// Parse JSON response body.
    pub async fn json<T: DeserializeOwned>(response: Response) -> T {
        response.json::<T>().await.expect("Failed to parse JSON")
    }

    /// 取 PI role 的 UUID — `CreateInvitationRequest.role_ids` required 後測試 fixture 必填。
    /// 假設 `ensure_required_permissions` 已建立 PI role（從 spawn 路徑保證）。
    pub async fn pi_role_id(&self) -> uuid::Uuid {
        sqlx::query_scalar::<_, uuid::Uuid>(
            "SELECT id FROM roles WHERE code = 'PI' AND is_active = true LIMIT 1",
        )
        .fetch_one(&self.db_pool)
        .await
        .expect("PI role must exist after startup migrations")
    }
}

/// 在單一交易內暫停 `trg_user_activity_logs_immutable` 執行 `mutate`，完成後立刻重啟並提交。
///
/// 模擬「取得資料庫寫入權的攻擊者直接竄改審計表」時使用：
/// - `DISABLE TRIGGER`、`mutate`、`ENABLE TRIGGER` 綁在同一交易內；若 `mutate` 失敗或 panic，
///   交易自動回滾，trigger 不會停在停用狀態而污染共用測試資料庫。
/// - 呼叫方測試（含透過本地 helper 間接呼叫者）**必須**標註 `#[serial]`
///   （由 `tests/trigger_toggle_guard.rs` 靜態強制）。
pub async fn with_audit_immutable_trigger_disabled<F, Fut>(pool: &PgPool, mutate: F)
where
    F: FnOnce(sqlx::Transaction<'static, sqlx::Postgres>) -> Fut,
    Fut: std::future::Future<Output = sqlx::Transaction<'static, sqlx::Postgres>>,
{
    let mut tx = pool.begin().await.expect("begin trigger-toggle tx");
    sqlx::query("ALTER TABLE user_activity_logs DISABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&mut *tx)
        .await
        .expect("disable trg_user_activity_logs_immutable");
    let mut tx = mutate(tx).await;
    sqlx::query("ALTER TABLE user_activity_logs ENABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&mut *tx)
        .await
        .expect("enable trg_user_activity_logs_immutable");
    tx.commit().await.expect("commit trigger-toggle tx");
}

/// 確保有一份指定編號、已核准的計畫（動物只能分配到已核准的計畫）。重複呼叫無副作用。
#[allow(dead_code)]
pub async fn ensure_approved_protocol(app: &TestApp, iacuc_no: &str) {
    sqlx::query(
        r#"INSERT INTO protocols (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by)
           SELECT gen_random_uuid(), 'T-' || $1, $1, '測試計畫', 'APPROVED', u.id, u.id
           FROM (SELECT id FROM users ORDER BY created_at LIMIT 1) u
           WHERE NOT EXISTS (SELECT 1 FROM protocols WHERE iacuc_no = $1)"#,
    )
    .bind(iacuc_no)
    .execute(&app.db_pool)
    .await
    .expect("seed approved protocol");
}

/// 畫面顯示的欄位頭數（欄位清單與單筆端點的來源）。兩者必須一致。
///
/// 讀取時先把資料表另存的 `current_count` 寫成錯的（讀完還原），證明顯示值不依賴它。
pub async fn displayed_pen_count(app: &TestApp, pen: uuid::Uuid) -> i32 {
    let stored: i32 = sqlx::query_scalar("SELECT current_count FROM pens WHERE id = $1")
        .bind(pen)
        .fetch_one(&app.db_pool)
        .await
        .expect("stored current_count");
    set_stored_pen_count(app, pen, 77).await;
    let query = erp_backend::models::PenQuery {
        zone_id: None,
        building_id: None,
        facility_id: None,
        status: None,
        is_active: None,
    };
    let listed = erp_backend::services::FacilityService::list_pens(&app.db_pool, &query)
        .await
        .expect("list_pens")
        .into_iter()
        .find(|p| p.id == pen)
        .expect("pen listed")
        .current_count;
    let single = erp_backend::services::FacilityService::get_pen(&app.db_pool, pen)
        .await
        .expect("get_pen")
        .current_count;
    set_stored_pen_count(app, pen, stored).await;
    assert_eq!(listed, single, "清單與單筆端點的頭數應一致");
    listed
}

async fn set_stored_pen_count(app: &TestApp, pen: uuid::Uuid, count: i32) {
    sqlx::query("UPDATE pens SET current_count = $2 WHERE id = $1")
        .bind(pen)
        .bind(count)
        .execute(&app.db_pool)
        .await
        .expect("set stored current_count");
}
