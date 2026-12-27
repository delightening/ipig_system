//! 單據明細檢查的行為基準：建立與修改草稿時，每條規則的錯誤訊息，以及存進去的明細內容。
//!
//! 建立（`create`）與修改（`update`）原本各有一份明細檢查。整理成同一份之前先把結果記下來；
//! 整理的 PR 不得修改這裡的預期值。兩條路徑刻意保留的差異也記在這裡：
//! - 建立盤點單不檢查批號與效期，修改盤點單會檢查。
//! - 建立時一定要有明細，修改時可以送空清單把明細清掉。
//!
//! 整合測試只能在獨立丟棄 DB 跑（`TEST_DATABASE_URL`），見 `common/test_db.rs`。

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::middleware::CurrentUser;
use erp_backend::models::{
    CreateDocumentRequest, DocType, DocumentLine, DocumentLineInput, UpdateDocumentRequest,
};
use erp_backend::services::DocumentService;
use erp_backend::{ActorContext, AppError, SYSTEM_USER_ID};

#[path = "common/test_db.rs"]
mod test_db;

struct Fixture {
    pool: PgPool,
    actor: ActorContext,
    warehouse: Uuid,
    shelf: Uuid,
    other_warehouse: Uuid,
    other_shelf: Uuid,
    /// 不追蹤批號與效期。
    plain: Uuid,
    /// 追蹤批號與效期。
    tracked: Uuid,
    approved_protocol: Uuid,
    draft_protocol: Uuid,
}

async fn seed_warehouse(pool: &PgPool) -> (Uuid, Uuid) {
    let (warehouse, shelf) = (Uuid::new_v4(), Uuid::new_v4());
    let tag = warehouse.simple().to_string()[..10].to_string();
    sqlx::query("INSERT INTO warehouses (id, code, name) VALUES ($1, $2, '明細測試倉')")
        .bind(warehouse)
        .bind(format!("WH-{tag}"))
        .execute(pool)
        .await
        .expect("seed warehouse");
    sqlx::query("INSERT INTO storage_locations (id, warehouse_id, code) VALUES ($1, $2, $3)")
        .bind(shelf)
        .bind(warehouse)
        .bind(format!("A-{tag}"))
        .execute(pool)
        .await
        .expect("seed shelf");
    (warehouse, shelf)
}

async fn seed_product(pool: &PgPool, tracked: bool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO products (id, sku, name, base_uom, track_batch, track_expiry) \
         VALUES ($1, $2, '手套', '雙', $3, $3)",
    )
    .bind(id)
    .bind(format!("SKU-{}", &id.simple().to_string()[..10]))
    .bind(tracked)
    .execute(pool)
    .await
    .expect("seed product");
    id
}

async fn seed_protocol(pool: &PgPool, status: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO protocols (id, protocol_no, title, status, pi_user_id, created_by) \
         VALUES ($1, $2, '明細測試計畫', $3::protocol_status, $4, $4)",
    )
    .bind(id)
    .bind(format!("P-{}", &id.simple().to_string()[..10]))
    .bind(status)
    .bind(SYSTEM_USER_ID)
    .execute(pool)
    .await
    .expect("seed protocol");
    id
}

async fn setup() -> Fixture {
    let pool = test_db::connect_disposable(10).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations on test db");
    let (warehouse, shelf) = seed_warehouse(&pool).await;
    let (other_warehouse, other_shelf) = seed_warehouse(&pool).await;
    Fixture {
        actor: ActorContext::User(CurrentUser {
            id: SYSTEM_USER_ID,
            email: "line-rules@example.com".into(),
            roles: vec!["admin".into()],
            permissions: vec![],
            jti: "line-rules".into(),
            exp: 0,
            impersonated_by: None,
        }),
        warehouse,
        shelf,
        other_warehouse,
        other_shelf,
        plain: seed_product(&pool, false).await,
        tracked: seed_product(&pool, true).await,
        approved_protocol: seed_protocol(&pool, "APPROVED").await,
        draft_protocol: seed_protocol(&pool, "DRAFT").await,
        pool,
    }
}

fn no_change() -> UpdateDocumentRequest {
    UpdateDocumentRequest {
        warehouse_id: None,
        warehouse_from_id: None,
        warehouse_to_id: None,
        partner_id: None,
        protocol_id: None,
        source_doc_id: None,
        doc_date: None,
        remark: None,
        lines: None,
    }
}

impl Fixture {
    /// 對該單據類型合法的一行。
    fn good_line(&self, doc_type: DocType) -> DocumentLineInput {
        DocumentLineInput {
            product_id: self.plain,
            qty: Decimal::from(2),
            uom: "雙".into(),
            unit_price: (doc_type == DocType::GRN).then(|| Decimal::from(10)),
            batch_no: None,
            expiry_date: None,
            remark: None,
            storage_location_id: Some(self.shelf),
            storage_location_from_id: None,
            storage_location_to_id: None,
        }
    }

    fn request(&self, doc_type: DocType, lines: Vec<DocumentLineInput>) -> CreateDocumentRequest {
        CreateDocumentRequest {
            doc_type,
            warehouse_id: Some(self.warehouse),
            warehouse_from_id: None,
            warehouse_to_id: None,
            partner_id: None,
            source_doc_id: None,
            doc_date: chrono::Utc::now().date_naive(),
            remark: None,
            stocktake_scope: None,
            iacuc_no: None,
            protocol_id: None,
            lines,
        }
    }

    async fn create(&self, req: &CreateDocumentRequest) -> Result<Uuid, AppError> {
        DocumentService::create(&self.pool, &self.actor, req)
            .await
            .map(|d| d.document.id)
    }

    async fn draft(&self, doc_type: DocType) -> Uuid {
        self.create(&self.request(doc_type, vec![self.good_line(doc_type)]))
            .await
            .expect("create draft")
    }

    async fn update(&self, id: Uuid, req: &UpdateDocumentRequest) -> Result<(), AppError> {
        DocumentService::update(&self.pool, &self.actor, id, req)
            .await
            .map(|_| ())
    }

    async fn lines(&self, id: Uuid) -> Vec<DocumentLine> {
        sqlx::query_as("SELECT * FROM document_lines WHERE document_id = $1 ORDER BY line_no")
            .bind(id)
            .fetch_all(&self.pool)
            .await
            .expect("load lines")
    }

    /// 第 1 行合法、第 2 行有問題時，(建立, 修改) 各自的錯誤訊息；沒有錯誤為 None。
    async fn outcomes(
        &self,
        doc_type: DocType,
        bad: DocumentLineInput,
    ) -> (Option<String>, Option<String>) {
        let lines = vec![self.good_line(doc_type), bad];
        let created = self
            .create(&self.request(doc_type, lines.clone()))
            .await
            .err();

        let id = self.draft(doc_type).await;
        let before = self.lines(id).await;
        let updated = self
            .update(
                id,
                &UpdateDocumentRequest {
                    lines: Some(lines),
                    ..no_change()
                },
            )
            .await
            .err();
        if updated.is_some() {
            let after = self.lines(id).await;
            assert_eq!(
                before.iter().map(|l| l.id).collect::<Vec<_>>(),
                after.iter().map(|l| l.id).collect::<Vec<_>>(),
                "修改被擋下時，原本的明細不可變動"
            );
        }
        (created.map(describe), updated.map(describe))
    }
}

/// 錯誤種類（決定 HTTP 狀態碼）與訊息。
fn describe(err: AppError) -> String {
    match err {
        AppError::Validation(m) => format!("Validation: {m}"),
        AppError::ValidationWithCode { code, message } => format!("Validation[{code}]: {message}"),
        AppError::BusinessRule(m) => format!("BusinessRule: {m}"),
        AppError::NotFound(m) => format!("NotFound: {m}"),
        other => format!("{other:?}"),
    }
}

#[tokio::test]
#[serial]
async fn every_line_rule_gives_the_same_error_on_create_and_update() {
    let f = setup().await;
    let line = |t| f.good_line(t);
    let missing = Uuid::new_v4();

    let cases: Vec<(&str, DocType, DocumentLineInput, String)> = vec![
        (
            "入庫沒填單價",
            DocType::GRN,
            DocumentLineInput {
                unit_price: None,
                ..line(DocType::GRN)
            },
            "Validation: 第 2 行：採購入庫的單價為必填，且必須大於 0".into(),
        ),
        (
            "銷貨填了單價",
            DocType::SO,
            DocumentLineInput {
                unit_price: Some(Decimal::ONE),
                ..line(DocType::SO)
            },
            "Validation: 第 2 行：內部銷貨不記單價，請留空".into(),
        ),
        (
            "單價為負",
            DocType::PO,
            DocumentLineInput {
                unit_price: Some(Decimal::NEGATIVE_ONE),
                ..line(DocType::PO)
            },
            "Validation: 第 2 行：單價不可為負數".into(),
        ),
        (
            "數量為 0",
            DocType::PO,
            DocumentLineInput {
                qty: Decimal::ZERO,
                ..line(DocType::PO)
            },
            "Validation: 第 2 行：數量不正確（調整單不可為 0，其餘單據須大於 0）".into(),
        ),
        (
            "盤點數量為負",
            DocType::STK,
            DocumentLineInput {
                qty: Decimal::NEGATIVE_ONE,
                ..line(DocType::STK)
            },
            "Validation: 第 2 行：盤點數量不可為負數".into(),
        ),
        (
            "單位未定義",
            DocType::PO,
            DocumentLineInput {
                uom: "箱".into(),
                ..line(DocType::PO)
            },
            "Validation: 第 2 行：品項未定義單位「箱」的換算率，可用單位：雙".into(),
        ),
        (
            "單位空白",
            DocType::PO,
            DocumentLineInput {
                uom: String::new(),
                ..line(DocType::PO)
            },
            "Validation: 第 2 行：品項未定義單位「」的換算率，可用單位：雙".into(),
        ),
        (
            "品項不存在",
            DocType::PO,
            DocumentLineInput {
                product_id: missing,
                ..line(DocType::PO)
            },
            format!("NotFound: 第 2 行：找不到品項 {missing}"),
        ),
        (
            "調整單沒選儲位",
            DocType::ADJ,
            DocumentLineInput {
                storage_location_id: None,
                ..line(DocType::ADJ)
            },
            "Validation[doc.line.shelf_required]: 第 2 行：儲位/貨架為必填項".into(),
        ),
        (
            "儲位在別的倉庫",
            DocType::GRN,
            DocumentLineInput {
                storage_location_id: Some(f.other_shelf),
                ..line(DocType::GRN)
            },
            "BusinessRule: 明細的儲位不屬於本單據的倉庫（跨倉上架會造成庫存視圖不一致）".into(),
        ),
        (
            "追蹤批號的品項沒填批號",
            DocType::GRN,
            DocumentLineInput {
                product_id: f.tracked,
                ..line(DocType::GRN)
            },
            "Validation: Line 2: Batch No is required for GRN when product tracks batch".into(),
        ),
        (
            "追蹤效期的品項沒填效期",
            DocType::GRN,
            DocumentLineInput {
                product_id: f.tracked,
                batch_no: Some("B1".into()),
                ..line(DocType::GRN)
            },
            "Validation: Line 2: Expiry Date is required for GRN when product tracks expiry".into(),
        ),
    ];

    for (name, doc_type, bad, expected) in cases {
        let (created, updated) = f.outcomes(doc_type, bad).await;
        assert_eq!(created.as_deref(), Some(expected.as_str()), "建立：{name}");
        assert_eq!(updated.as_deref(), Some(expected.as_str()), "修改：{name}");
    }
}

#[tokio::test]
#[serial]
async fn exceptions_that_are_allowed_stay_allowed() {
    let f = setup().await;

    // 銷貨可以跨倉；入庫可以先不選儲位；盤點可以是 0；調整可以是負數；採購單不檢查批號。
    let allowed = vec![
        (
            DocType::SO,
            DocumentLineInput {
                storage_location_id: Some(f.other_shelf),
                ..f.good_line(DocType::SO)
            },
        ),
        (
            DocType::GRN,
            DocumentLineInput {
                storage_location_id: None,
                ..f.good_line(DocType::GRN)
            },
        ),
        (
            DocType::STK,
            DocumentLineInput {
                qty: Decimal::ZERO,
                ..f.good_line(DocType::STK)
            },
        ),
        (
            DocType::ADJ,
            DocumentLineInput {
                qty: Decimal::NEGATIVE_ONE,
                ..f.good_line(DocType::ADJ)
            },
        ),
        (
            DocType::PO,
            DocumentLineInput {
                product_id: f.tracked,
                ..f.good_line(DocType::PO)
            },
        ),
    ];
    for (doc_type, line) in allowed {
        assert_eq!(
            f.outcomes(doc_type, line).await,
            (None, None),
            "{doc_type:?} 應該可以建立與修改"
        );
    }
}

#[tokio::test]
#[serial]
async fn known_differences_between_create_and_update() {
    let f = setup().await;

    // 盤點單的批號：建立不檢查，修改會檢查。
    let untracked_batch = DocumentLineInput {
        product_id: f.tracked,
        ..f.good_line(DocType::STK)
    };
    let (created, updated) = f.outcomes(DocType::STK, untracked_batch).await;
    assert_eq!(created, None);
    assert_eq!(
        updated.as_deref(),
        Some("Validation: Line 2: Batch No is required for STK when product tracks batch")
    );

    // 空明細：建立會擋，修改會清空。
    let empty = f.create(&f.request(DocType::PO, vec![])).await.err();
    assert_eq!(
        empty.map(describe).as_deref(),
        Some("Validation: At least one line is required")
    );
    let id = f.draft(DocType::PO).await;
    f.update(
        id,
        &UpdateDocumentRequest {
            lines: Some(vec![]),
            ..no_change()
        },
    )
    .await
    .expect("empty lines are accepted on update");
    assert!(f.lines(id).await.is_empty());
}

#[tokio::test]
#[serial]
async fn protocol_and_warehouse_are_checked_on_create_and_update() {
    let f = setup().await;
    let missing = Uuid::new_v4();
    let id = f.draft(DocType::PO).await;

    for (protocol, expected) in [
        (f.approved_protocol, None),
        (
            f.draft_protocol,
            Some(format!(
                "Validation: Protocol {} is not in approved status (current: 草稿)",
                f.draft_protocol
            )),
        ),
        (
            missing,
            Some(format!("NotFound: Protocol {missing} not found")),
        ),
    ] {
        let created = f
            .create(&CreateDocumentRequest {
                protocol_id: Some(protocol),
                ..f.request(DocType::PO, vec![f.good_line(DocType::PO)])
            })
            .await
            .err();
        let updated = f
            .update(
                id,
                &UpdateDocumentRequest {
                    protocol_id: Some(protocol),
                    ..no_change()
                },
            )
            .await
            .err();
        assert_eq!(created.map(describe), expected, "建立");
        assert_eq!(updated.map(describe), expected, "修改");
    }

    // 只改倉庫、不送明細：用原本明細的儲位檢查。
    let moved = f
        .update(
            id,
            &UpdateDocumentRequest {
                warehouse_id: Some(f.other_warehouse),
                ..no_change()
            },
        )
        .await
        .err();
    assert_eq!(
        moved.map(describe).as_deref(),
        Some("BusinessRule: 明細的儲位不屬於本單據的倉庫（跨倉上架會造成庫存視圖不一致）")
    );
}

#[tokio::test]
#[serial]
async fn create_and_update_store_the_same_line_content() {
    let f = setup().await;
    let expiry = NaiveDate::from_ymd_opt(2030, 1, 31);

    for (doc_type, expected_warehouses) in [
        // 銷貨逐行記下儲位所屬倉庫，其他單據留空。
        (DocType::SO, [Some(f.warehouse), Some(f.other_warehouse)]),
        (DocType::TR, [None, None]),
    ] {
        let lines = vec![
            f.good_line(doc_type),
            DocumentLineInput {
                product_id: f.tracked,
                qty: Decimal::from(7),
                uom: "雙".into(),
                unit_price: None,
                batch_no: Some("B1".into()),
                expiry_date: expiry,
                remark: Some("備註".into()),
                storage_location_id: Some(f.other_shelf),
                storage_location_from_id: Some(f.shelf),
                storage_location_to_id: Some(f.other_shelf),
            },
        ];
        let created = f
            .create(&f.request(doc_type, lines.clone()))
            .await
            .expect("create");
        let updated = f.draft(doc_type).await;
        f.update(
            updated,
            &UpdateDocumentRequest {
                lines: Some(lines),
                ..no_change()
            },
        )
        .await
        .expect("update");

        for id in [created, updated] {
            let stored = f.lines(id).await;
            assert_eq!(
                stored.iter().map(|l| l.line_no).collect::<Vec<_>>(),
                vec![1, 2]
            );
            assert_eq!(
                stored.iter().map(|l| l.warehouse_id).collect::<Vec<_>>(),
                expected_warehouses
            );
            let second = &stored[1];
            assert_eq!(second.product_id, f.tracked);
            assert_eq!(second.qty, Decimal::from(7));
            assert_eq!(second.uom, "雙");
            assert_eq!(second.unit_price, None);
            assert_eq!(second.batch_no.as_deref(), Some("B1"));
            assert_eq!(second.expiry_date, expiry);
            assert_eq!(second.remark.as_deref(), Some("備註"));
            assert_eq!(second.storage_location_id, Some(f.other_shelf));
            assert_eq!(second.storage_location_from_id, Some(f.shelf));
            assert_eq!(second.storage_location_to_id, Some(f.other_shelf));
        }
    }
}
