//! 請求識別碼：同一次操作重送（連點、斷線重試）只會建立一筆資料。
//! 以及特休／補休到期提醒：寫得進通知，重跑不重複。

use chrono::Days;
use rust_decimal::Decimal;
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::constants::ROLE_SYSTEM_ADMIN;
use erp_backend::middleware::CurrentUser;
use erp_backend::models::{
    AdjustBalanceRequest, CreateDocumentRequest, DocType, DocumentLineInput,
};
use erp_backend::services::{
    AccountingService, BalanceExpirationJob, DocumentService, HrService, IdempotencyService,
    IdempotentRequest,
};
use erp_backend::{ActorContext, AppError, SYSTEM_USER_ID};

#[path = "common/test_db.rs"]
mod test_db;

async fn setup_pool() -> PgPool {
    let pool = test_db::connect_disposable(10).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations on test db");
    pool
}

fn actor_for(id: Uuid) -> ActorContext {
    ActorContext::User(CurrentUser {
        id,
        email: "idempotency@test.local".into(),
        roles: vec![ROLE_SYSTEM_ADMIN.into()],
        permissions: vec![],
        jti: "test".into(),
        exp: 0,
        impersonated_by: None,
    })
}

fn actor() -> ActorContext {
    actor_for(SYSTEM_USER_ID)
}

async fn seed_user(pool: &PgPool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_active) \
         VALUES ($1, $2, 'x', '識別碼測試', true)",
    )
    .bind(id)
    .bind(format!("idem-{id}@test.local"))
    .execute(pool)
    .await
    .expect("seed user");
    id
}

async fn po_request(pool: &PgPool) -> CreateDocumentRequest {
    let short = Uuid::new_v4().simple().to_string()[..8].to_string();
    let (wh, prod) = (Uuid::new_v4(), Uuid::new_v4());
    sqlx::query("INSERT INTO warehouses (id, code, name) VALUES ($1, $2, '識別碼測試倉')")
        .bind(wh)
        .bind(format!("WHID-{short}"))
        .execute(pool)
        .await
        .expect("seed warehouse");
    sqlx::query(
        "INSERT INTO products (id, sku, name, base_uom) VALUES ($1, $2, '識別碼測試品', 'EA')",
    )
    .bind(prod)
    .bind(format!("SKUID-{short}"))
    .execute(pool)
    .await
    .expect("seed product");
    CreateDocumentRequest {
        doc_type: DocType::PO,
        warehouse_id: Some(wh),
        warehouse_from_id: None,
        warehouse_to_id: None,
        partner_id: None,
        source_doc_id: None,
        doc_date: chrono::Utc::now().date_naive(),
        remark: None,
        stocktake_scope: None,
        iacuc_no: None,
        protocol_id: None,
        lines: vec![DocumentLineInput {
            product_id: prod,
            qty: Decimal::ONE,
            uom: "EA".into(),
            unit_price: Some(Decimal::TEN),
            batch_no: None,
            expiry_date: None,
            remark: None,
            storage_location_id: None,
            storage_location_from_id: None,
            storage_location_to_id: None,
        }],
    }
}

async fn documents_in(pool: &PgPool, req: &CreateDocumentRequest) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM documents WHERE warehouse_id = $1")
        .bind(req.warehouse_id)
        .fetch_one(pool)
        .await
        .expect("count documents")
}

#[tokio::test]
#[serial]
async fn concurrent_resends_create_one_document() {
    let pool = setup_pool().await;
    let req = po_request(&pool).await;
    let idem = IdempotentRequest::new(Uuid::new_v4(), &req).expect("request");

    let actor = actor();
    let sends =
        (0..5).map(|_| DocumentService::create_idempotent(&pool, &actor, &req, Some(&idem)));
    let ids: Vec<Uuid> = futures::future::join_all(sends)
        .await
        .into_iter()
        .map(|r| r.expect("every resend succeeds").document.id)
        .collect();

    assert!(ids.iter().all(|id| *id == ids[0]), "每次都要拿到同一張單");
    assert_eq!(documents_in(&pool, &req).await, 1);

    // 不同識別碼是另一次操作，照常建立。
    let other = IdempotentRequest::new(Uuid::new_v4(), &req).expect("request");
    DocumentService::create_idempotent(&pool, &actor, &req, Some(&other))
        .await
        .expect("new operation");
    assert_eq!(documents_in(&pool, &req).await, 2);
}

#[tokio::test]
#[serial]
async fn same_key_with_different_content_is_rejected() {
    let pool = setup_pool().await;
    let mut req = po_request(&pool).await;
    let key = Uuid::new_v4();
    let first = IdempotentRequest::new(key, &req).expect("request");
    DocumentService::create_idempotent(&pool, &actor(), &req, Some(&first))
        .await
        .expect("first");

    req.remark = Some("改過內容".into());
    let changed = IdempotentRequest::new(key, &req).expect("request");
    let err = DocumentService::create_idempotent(&pool, &actor(), &req, Some(&changed))
        .await
        .expect_err("內容不同不可當成同一次操作");
    assert!(matches!(err, AppError::Conflict(_)), "{err:?}");
    assert_eq!(documents_in(&pool, &req).await, 1);
}

#[tokio::test]
#[serial]
async fn failed_request_releases_its_key() {
    let pool = setup_pool().await;
    let req = po_request(&pool).await;
    let idem = IdempotentRequest::new(Uuid::new_v4(), &req).expect("request");
    let product = req.lines[0].product_id;

    // 單位未定義 → 交易內失敗。
    sqlx::query("UPDATE products SET base_uom = 'BOX' WHERE id = $1")
        .bind(product)
        .execute(&pool)
        .await
        .expect("break uom");
    DocumentService::create_idempotent(&pool, &actor(), &req, Some(&idem))
        .await
        .expect_err("uom undefined");
    sqlx::query("UPDATE products SET base_uom = 'EA' WHERE id = $1")
        .bind(product)
        .execute(&pool)
        .await
        .expect("restore uom");

    DocumentService::create_idempotent(&pool, &actor(), &req, Some(&idem))
        .await
        .expect("失敗後同一個識別碼要能再用");
    assert_eq!(documents_in(&pool, &req).await, 1);
}

#[tokio::test]
#[serial]
async fn resent_payment_and_receipt_post_once() {
    let pool = setup_pool().await;
    let partner = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO partners (id, partner_type, code, name) VALUES ($1, 'supplier', $2, '識別碼測試廠商')",
    )
    .bind(partner)
    .bind(format!("PID-{}", &partner.simple().to_string()[..8]))
    .execute(&pool)
    .await
    .expect("seed partner");
    let today = chrono::Utc::now().date_naive();
    let amount = Decimal::from(1234);
    let idem = IdempotentRequest::new(Uuid::new_v4(), &(partner, amount)).expect("request");

    let mut payments = Vec::new();
    let mut receipts = Vec::new();
    for _ in 0..2 {
        payments.push(
            AccountingService::create_ap_payment(
                &pool,
                &actor(),
                partner,
                today,
                amount,
                None,
                Some(&idem),
            )
            .await
            .expect("payment"),
        );
        // 同一個識別碼用在另一種操作上互不影響。
        receipts.push(
            AccountingService::create_ar_receipt(
                &pool,
                &actor(),
                partner,
                today,
                amount,
                None,
                Some(&idem),
            )
            .await
            .expect("receipt"),
        );
    }
    assert_eq!(payments[0], payments[1]);
    assert_eq!(receipts[0], receipts[1]);

    let entries: i64 =
        sqlx::query_scalar("SELECT count(*) FROM journal_entries WHERE source_entity_id = ANY($1)")
            .bind(vec![payments[0], receipts[0]])
            .fetch_one(&pool)
            .await
            .expect("count entries");
    assert_eq!(entries, 2, "付款與收款各一張傳票");
}

async fn seed_annual_leave(pool: &PgPool, user: Uuid, expires_in_days: u64) -> Uuid {
    let today = erp_backend::time::today_taiwan_naive();
    sqlx::query_scalar(
        "INSERT INTO annual_leave_entitlements \
             (user_id, entitlement_year, entitled_days, used_days, expires_at, calculation_basis) \
         VALUES ($1, 2026, 10, 2.5, $2, 'seniority') RETURNING id",
    )
    .bind(user)
    .bind(today + Days::new(expires_in_days))
    .fetch_one(pool)
    .await
    .expect("seed annual leave")
}

#[tokio::test]
#[serial]
async fn resent_leave_adjustment_adds_days_once() {
    let pool = setup_pool().await;
    let user = seed_user(&pool).await;
    let id = seed_annual_leave(&pool, user, 200).await;
    let payload = AdjustBalanceRequest {
        adjustment_days: 2.0,
        reason: "補給".into(),
    };
    let idem = IdempotentRequest::new(Uuid::new_v4(), &(id, &payload)).expect("request");

    for _ in 0..2 {
        let after = HrService::adjust_annual_leave(&pool, &actor(), id, &payload, Some(&idem))
            .await
            .expect("adjust");
        assert_eq!(after.entitled_days, Decimal::from(12));
    }
}

#[tokio::test]
#[serial]
async fn cleanup_removes_only_expired_keys() {
    let pool = setup_pool().await;
    let (old, fresh) = (Uuid::new_v4(), Uuid::new_v4());
    for (key, days) in [(old, 8), (fresh, 6)] {
        sqlx::query(
            "INSERT INTO idempotency_keys VALUES ($1, 'test', $2, '', $2, NOW() - make_interval(days => $3))",
        )
        .bind(SYSTEM_USER_ID)
        .bind(key)
        .bind(days)
        .execute(&pool)
        .await
        .expect("seed key");
    }
    IdempotencyService::cleanup_expired(&pool)
        .await
        .expect("cleanup");
    let left: Vec<Uuid> = sqlx::query_scalar(
        "SELECT idempotency_key FROM idempotency_keys WHERE idempotency_key = ANY($1)",
    )
    .bind(vec![old, fresh])
    .fetch_all(&pool)
    .await
    .expect("remaining");
    assert_eq!(left, vec![fresh]);
}

#[tokio::test]
#[serial]
async fn expiry_reminder_is_written_once_per_interval() {
    let pool = setup_pool().await;
    let user = seed_user(&pool).await;
    let soon = seed_annual_leave(&pool, user, 10).await;
    let today = erp_backend::time::today_taiwan_naive();

    for _ in 0..2 {
        BalanceExpirationJob::send_expiry_warnings(&pool, today)
            .await
            .expect("send warnings");
    }
    let contents: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM notifications WHERE user_id = $1 AND related_entity_id = $2",
    )
    .bind(user)
    .bind(soon)
    .fetch_all(&pool)
    .await
    .expect("notifications");
    assert_eq!(contents.len(), 1, "重跑不可重複提醒");
    assert!(contents[0].contains("7.5 天特休"), "{}", contents[0]);

    // 7 天後仍未使用 → 再提醒一次。
    sqlx::query(
        "UPDATE notifications SET created_at = created_at - interval '7 days' WHERE user_id = $1",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("age notification");
    BalanceExpirationJob::send_expiry_warnings(&pool, today)
        .await
        .expect("send warnings");
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM notifications WHERE user_id = $1")
        .bind(user)
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(total, 2);
}
