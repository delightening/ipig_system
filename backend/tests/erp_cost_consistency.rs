//! 領用成本一致性：總帳、庫存流水、領用明細、計畫消耗必須算出同一個金額。
//!
//! 涵蓋：以包裝單位領用時的換算、依數量加權的平均成本、沖銷後打錯單價不得留在平均裡、
//! 庫存流水的台灣日期邊界。
//!
//! 整合測試只能在獨立丟棄 DB 跑（`TEST_DATABASE_URL`），見 `common/test_db.rs`。

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::middleware::CurrentUser;
use erp_backend::models::{CreateDocumentRequest, DocType, DocumentLineInput, StockLedgerQuery};
use erp_backend::services::report::{PurchaseSalesCategorySummary, ReportQuery, ReportService};
use erp_backend::services::{DocumentService, StockService};
use erp_backend::{ActorContext, SYSTEM_USER_ID};

#[path = "common/test_db.rs"]
mod test_db;

struct Fixture {
    pool: PgPool,
    maker: ActorContext,
    approver: ActorContext,
    admin: ActorContext,
    warehouse: Uuid,
    shelf: Uuid,
    product: Uuid,
    protocol: Uuid,
}

fn actor(id: Uuid, role: &str) -> ActorContext {
    ActorContext::User(CurrentUser {
        id,
        email: format!("{id}@example.com"),
        roles: vec![role.into()],
        permissions: vec![],
        jti: id.to_string(),
        exp: 0,
        impersonated_by: None,
    })
}

/// 一個以「雙」為基本單位、一盒 50 雙的品項，與它的倉庫、儲位、計畫。
async fn setup() -> Fixture {
    let pool = test_db::connect_disposable(10).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations on test db");

    let approver = test_db::seed_other_user(&pool, "cost-approver").await;
    let admin = test_db::seed_other_user(&pool, "cost-admin").await;
    let (warehouse, shelf, product, protocol) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let tag = product.simple().to_string()[..10].to_string();

    sqlx::query("INSERT INTO warehouses (id, code, name) VALUES ($1, $2, '成本測試倉')")
        .bind(warehouse)
        .bind(format!("WH-{tag}"))
        .execute(&pool)
        .await
        .expect("seed warehouse");
    sqlx::query("INSERT INTO storage_locations (id, warehouse_id, code) VALUES ($1, $2, $3)")
        .bind(shelf)
        .bind(warehouse)
        .bind(format!("A-{tag}"))
        .execute(&pool)
        .await
        .expect("seed shelf");
    sqlx::query("INSERT INTO products (id, sku, name, base_uom) VALUES ($1, $2, '手套', '雙')")
        .bind(product)
        .bind(format!("SKU-{tag}"))
        .execute(&pool)
        .await
        .expect("seed product");
    sqlx::query(
        "INSERT INTO product_uom_conversions (id, product_id, uom, factor_to_base, base_uom) \
         VALUES ($1, $2, '盒', 50, '雙')",
    )
    .bind(Uuid::new_v4())
    .bind(product)
    .execute(&pool)
    .await
    .expect("seed conversion");
    sqlx::query(
        "INSERT INTO protocols (id, protocol_no, title, status, pi_user_id, created_by) \
         VALUES ($1, $2, '成本測試計畫', 'APPROVED', $3, $3)",
    )
    .bind(protocol)
    .bind(format!("P-{tag}"))
    .bind(SYSTEM_USER_ID)
    .execute(&pool)
    .await
    .expect("seed protocol");

    Fixture {
        pool,
        maker: actor(SYSTEM_USER_ID, "WAREHOUSE_MANAGER"),
        approver: actor(approver, "WAREHOUSE_MANAGER"),
        admin: actor(admin, "admin"),
        warehouse,
        shelf,
        product,
        protocol,
    }
}

impl Fixture {
    async fn submitted(&self, doc_type: DocType, qty: i64, uom: &str, price: Option<i64>) -> Uuid {
        self.submitted_with_lines(doc_type, qty, uom, price, 1)
            .await
    }

    /// 同一張單開 `line_count` 行相同的明細。
    async fn submitted_with_lines(
        &self,
        doc_type: DocType,
        qty: i64,
        uom: &str,
        price: Option<i64>,
        line_count: usize,
    ) -> Uuid {
        let is_issue = doc_type == DocType::SO;
        let req = CreateDocumentRequest {
            doc_type,
            warehouse_id: (!is_issue).then_some(self.warehouse),
            warehouse_from_id: None,
            warehouse_to_id: None,
            partner_id: None,
            source_doc_id: None,
            doc_date: chrono::Utc::now().date_naive(),
            remark: None,
            stocktake_scope: None,
            iacuc_no: None,
            protocol_id: is_issue.then_some(self.protocol),
            lines: std::iter::repeat_with(|| DocumentLineInput {
                product_id: self.product,
                qty: Decimal::from(qty),
                uom: uom.into(),
                unit_price: price.map(Decimal::from),
                batch_no: None,
                expiry_date: None,
                remark: None,
                storage_location_id: Some(self.shelf),
                storage_location_from_id: None,
                storage_location_to_id: None,
            })
            .take(line_count)
            .collect(),
        };
        // 掛計畫的領用單只有該計畫的 SD 或管理員能開
        let maker = if is_issue { &self.admin } else { &self.maker };
        let id = DocumentService::create(&self.pool, maker, &req)
            .await
            .expect("create")
            .document
            .id;
        DocumentService::submit(&self.pool, maker, id)
            .await
            .expect("submit");
        id
    }

    async fn approved(&self, doc_type: DocType, qty: i64, uom: &str, price: Option<i64>) -> Uuid {
        let id = self.submitted(doc_type, qty, uom, price).await;
        DocumentService::approve(&self.pool, &self.approver, id)
            .await
            .expect("approve");
        id
    }

    async fn reverse(&self, id: Uuid) {
        let reversal = DocumentService::create_reversal(&self.pool, &self.maker, id)
            .await
            .expect("create reversal");
        DocumentService::approve_reversal(&self.pool, &self.admin, reversal.document.id)
            .await
            .expect("approve reversal");
    }

    fn query(&self) -> ReportQuery {
        ReportQuery {
            warehouse_id: None,
            product_id: Some(self.product),
            partner_id: None,
            date_from: None,
            date_to: None,
            category_id: None,
            iacuc_no: None,
            lab_name: None,
            customer_category: None,
            protocol_id: Some(self.protocol),
        }
    }

    async fn posted_cogs(&self, doc_id: Uuid) -> Decimal {
        sqlx::query_scalar(
            "SELECT COALESCE(SUM(l.debit_amount - l.credit_amount), 0) \
             FROM journal_entry_lines l \
             JOIN journal_entries e ON e.id = l.journal_entry_id \
             JOIN chart_of_accounts a ON a.id = l.account_id AND a.code = '5200' \
             WHERE e.source_entity_id = $1",
        )
        .bind(doc_id)
        .fetch_one(&self.pool)
        .await
        .expect("cogs")
    }

    /// 領用明細報表中，本品項所有列的 (單位成本, 小計)。
    async fn issue_lines(&self) -> Vec<(Option<Decimal>, Option<Decimal>)> {
        let sku: String = sqlx::query_scalar("SELECT sku FROM products WHERE id = $1")
            .bind(self.product)
            .fetch_one(&self.pool)
            .await
            .expect("sku");
        ReportService::sales_lines(&self.pool, &self.query())
            .await
            .expect("sales_lines")
            .into_iter()
            .filter(|r| r.product_sku == sku)
            .map(|r| (r.unit_price, r.line_total))
            .collect()
    }

    async fn consumption_cost(&self) -> Option<Decimal> {
        ReportService::protocol_consumption(&self.pool, &self.query())
            .await
            .expect("protocol_consumption")
            .first()
            .and_then(|r| r.total_cost)
    }

    /// 月報今天的銷貨金額（全公司合計，測試以前後差額比較）。
    async fn monthly_sales(&self) -> (i64, Decimal) {
        let today = chrono::Utc::now().date_naive();
        let (count, amount) = ReportService::sales_summary(&self.pool, today, today)
            .await
            .expect("sales_summary");
        (count, amount.unwrap_or_default())
    }

    async fn on_hand(&self) -> (Option<Decimal>, Option<Decimal>) {
        let rows = ReportService::stock_on_hand(&self.pool, &self.query())
            .await
            .expect("stock_on_hand");
        (rows[0].avg_cost, rows[0].total_value)
    }
}

#[tokio::test]
#[serial]
async fn issuing_a_box_costs_the_whole_box_everywhere() {
    let f = setup().await;
    // 2 盒、每盒 100 → 每雙 2
    f.approved(DocType::GRN, 2, "盒", Some(100)).await;
    let issue = f.approved(DocType::SO, 1, "盒", None).await;

    let box_cost = Decimal::from(100);
    assert_eq!(f.posted_cogs(issue).await, box_cost, "總帳");
    assert_eq!(
        f.issue_lines().await,
        vec![(Some(box_cost), Some(box_cost))],
        "領用明細"
    );
    assert_eq!(f.consumption_cost().await, Some(box_cost), "計畫消耗");
    assert_eq!(
        f.on_hand().await,
        (Some(Decimal::from(2)), Some(box_cost)),
        "剩下的 50 雙仍值 100"
    );
}

#[tokio::test]
#[serial]
async fn average_cost_is_weighted_by_quantity() {
    let f = setup().await;
    f.approved(DocType::GRN, 1, "雙", Some(100)).await;
    f.approved(DocType::GRN, 99, "雙", Some(10)).await;
    let issue = f.approved(DocType::SO, 10, "雙", None).await;

    // (1×100 + 99×10) / 100 = 10.9，而非單純平均的 55
    assert_eq!(f.posted_cogs(issue).await, Decimal::from(109));
    assert_eq!(f.on_hand().await.0, Some(Decimal::new(109, 1)));
    let snapshot: Option<Decimal> =
        sqlx::query_scalar("SELECT avg_cost FROM inventory_snapshots WHERE product_id = $1")
            .bind(f.product)
            .fetch_one(&f.pool)
            .await
            .expect("snapshot");
    assert_eq!(snapshot, Some(Decimal::new(109, 1)));
}

#[tokio::test]
#[serial]
async fn monthly_sales_amount_uses_the_weighted_cost_of_the_issued_unit() {
    let f = setup().await;
    f.approved(DocType::GRN, 1, "盒", Some(5000)).await;
    f.approved(DocType::GRN, 99, "盒", Some(500)).await;
    let (count, amount) = f.monthly_sales().await;

    f.approved(DocType::SO, 1, "盒", None).await;
    // 加權平均每盒 (1×5000 + 99×500) / 100 = 545；簡單平均且不換算單位會得到 55
    let (count_after, amount_after) = f.monthly_sales().await;
    assert_eq!(count_after - count, 1);
    assert_eq!(amount_after - amount, Decimal::from(545));
    assert_eq!(f.issue_lines().await[0].1, Some(Decimal::from(545)));
}

#[tokio::test]
#[serial]
async fn monthly_report_counts_documents_not_lines() {
    let f = setup().await;
    let today = chrono::Utc::now().date_naive();
    f.approved(DocType::GRN, 10, "盒", Some(100)).await;
    let (po_before, _) = ReportService::purchase_summary(&f.pool, today, today)
        .await
        .expect("purchase_summary");
    let (so_before, _) = f.monthly_sales().await;

    for doc_type in [DocType::PO, DocType::SO] {
        let price = (doc_type == DocType::PO).then_some(100);
        let id = f.submitted_with_lines(doc_type, 1, "盒", price, 3).await;
        DocumentService::approve(&f.pool, &f.approver, id)
            .await
            .expect("approve");
    }

    let (po_after, _) = ReportService::purchase_summary(&f.pool, today, today)
        .await
        .expect("purchase_summary");
    let (so_after, _) = f.monthly_sales().await;
    assert_eq!(po_after - po_before, 1, "三行明細的採購單是一張");
    assert_eq!(so_after - so_before, 1, "三行明細的銷貨單是一張");
}

#[tokio::test]
#[serial]
async fn issued_cost_does_not_change_when_later_purchases_are_dearer() {
    let f = setup().await;
    f.approved(DocType::GRN, 10, "雙", Some(10)).await;
    let issue = f.approved(DocType::SO, 5, "雙", None).await;
    f.approved(DocType::GRN, 10, "雙", Some(30)).await;

    let cost = Decimal::from(50);
    assert_eq!(f.posted_cogs(issue).await, cost);
    assert_eq!(f.issue_lines().await[0].1, Some(cost));
    assert_eq!(f.consumption_cost().await, Some(cost));
}

#[tokio::test]
#[serial]
async fn reversals_leave_no_trace_in_the_average() {
    let f = setup().await;
    let mistyped = f.approved(DocType::GRN, 10, "雙", Some(1000)).await;
    f.reverse(mistyped).await;
    f.approved(DocType::GRN, 10, "雙", Some(10)).await;
    assert_eq!(f.on_hand().await.0, Some(Decimal::from(10)));

    // 沖銷領用是把貨退回，不是用平均成本再進一次貨
    let issue = f.approved(DocType::SO, 4, "雙", None).await;
    f.reverse(issue).await;
    assert_eq!(f.on_hand().await.0, Some(Decimal::from(10)));

    let net: Decimal = f.issue_lines().await.iter().filter_map(|l| l.1).sum();
    assert_eq!(net, Decimal::ZERO, "原單與沖銷單互抵");
}

#[tokio::test]
#[serial]
async fn issues_approved_before_costs_were_recorded_are_estimated() {
    let f = setup().await;
    f.approved(DocType::GRN, 2, "盒", Some(100)).await;
    let issue = f.approved(DocType::SO, 1, "盒", None).await;
    // 修正前核准的領用，流水上沒有成本。流水不可修改，這裡停用觸發器重現舊資料。
    let mut tx = f.pool.begin().await.expect("begin");
    sqlx::query("SET LOCAL session_replication_role = replica")
        .execute(&mut *tx)
        .await
        .expect("disable triggers");
    sqlx::query("UPDATE stock_ledger SET unit_cost = NULL WHERE doc_id = $1")
        .bind(issue)
        .execute(&mut *tx)
        .await
        .expect("clear cost");
    tx.commit().await.expect("commit");

    let box_cost = Some(Decimal::from(100));
    assert_eq!(f.issue_lines().await[0].1, box_cost);
    assert_eq!(f.consumption_cost().await, box_cost);
}

#[tokio::test]
#[serial]
async fn ledger_date_filters_use_taiwan_days() {
    let f = setup().await;
    let grn = f.approved(DocType::GRN, 1, "雙", Some(10)).await;
    // 台灣 9/5 00:30，也就是 UTC 9/4 16:30
    sqlx::query(
        "INSERT INTO stock_ledger (id, warehouse_id, product_id, trx_date, doc_type, doc_id, \
         doc_no, direction, qty_base) \
         VALUES ($1, $2, $3, '2026-09-04T16:30:00Z', 'GRN', $4, 'TZ', 'in', 1)",
    )
    .bind(Uuid::new_v4())
    .bind(f.warehouse)
    .bind(f.product)
    .bind(grn)
    .execute(&f.pool)
    .await
    .expect("insert ledger");

    for (day, expected) in [(4, 0), (5, 1), (6, 0)] {
        let date = NaiveDate::from_ymd_opt(2026, 9, day);
        let report = ReportQuery {
            date_from: date,
            date_to: date,
            ..f.query()
        };
        let rows = ReportService::stock_ledger(&f.pool, &report)
            .await
            .expect("report");
        assert_eq!(rows.len(), expected, "報表 9/{day}");

        let page = StockLedgerQuery {
            warehouse_id: None,
            product_id: Some(f.product),
            date_from: date,
            date_to: date,
            doc_type: None,
            batch_no: None,
            limit: None,
            offset: None,
        };
        let rows = StockService::get_ledger(&f.pool, &page)
            .await
            .expect("ledger page");
        assert_eq!(rows.len(), expected, "庫存流水頁 9/{day}");
    }
}

#[tokio::test]
#[serial]
async fn a_receipt_that_cannot_be_posted_is_not_approved() {
    let f = setup().await;
    let grn = f.submitted(DocType::GRN, 1, "雙", Some(10)).await;

    let rename_inventory_account = |from: &'static str, to: &'static str| {
        sqlx::query("UPDATE chart_of_accounts SET code = $2 WHERE code = $1")
            .bind(from)
            .bind(to)
            .execute(&f.pool)
    };
    rename_inventory_account("1300", "1300-X")
        .await
        .expect("hide");
    let result = DocumentService::approve(&f.pool, &f.approver, grn).await;
    rename_inventory_account("1300-X", "1300")
        .await
        .expect("restore");

    assert!(result.is_err(), "過帳失敗時不得核准");
    let (status, movements): (String, i64) = sqlx::query_as(
        "SELECT status::text, (SELECT COUNT(*) FROM stock_ledger WHERE doc_id = d.id) \
         FROM documents d WHERE id = $1",
    )
    .bind(grn)
    .fetch_one(&f.pool)
    .await
    .expect("document");
    assert_eq!((status.as_str(), movements), ("submitted", 0));
}

/// 分類彙總：類別取自品項的 SKU 類別，銷貨成本與總帳 5200 相同，沖銷後歸零。
#[tokio::test]
#[serial]
async fn category_summary_uses_the_posted_cost_and_the_sku_category() {
    let f = setup().await;
    // 每次執行用自己的類別，避免同一測試庫的其他品項混進來
    let code: String = sqlx::query_scalar(
        "SELECT c FROM (SELECT 'Z' || chr(65 + a) || chr(65 + b) AS c \
           FROM generate_series(0, 25) a, generate_series(0, 25) b) t \
         WHERE NOT EXISTS (SELECT 1 FROM sku_categories s WHERE s.code = t.c) LIMIT 1",
    )
    .fetch_one(&f.pool)
    .await
    .expect("free category code");
    let name = format!("成本測試類別 {code}");
    sqlx::query("INSERT INTO sku_categories (code, name) VALUES ($1, $2)")
        .bind(&code)
        .bind(&name)
        .execute(&f.pool)
        .await
        .expect("seed category");
    sqlx::query("UPDATE products SET category_code = $2 WHERE id = $1")
        .bind(f.product)
        .bind(&code)
        .execute(&f.pool)
        .await
        .expect("set category");

    f.approved(DocType::GRN, 2, "盒", Some(500)).await;
    let issue = f.approved(DocType::SO, 1, "盒", None).await;

    let row = category_row(&f, &name).await;
    assert_eq!(row.purchase_amount, Decimal::from(1000));
    assert_eq!(row.cogs_amount, Decimal::from(500));
    assert_eq!(row.cogs_amount, f.posted_cogs(issue).await);
    assert_eq!(row.gross_profit, row.sales_amount - row.cogs_amount);

    // 其他帶類別的報表也要顯示同一個類別
    let on_hand = ReportService::stock_on_hand(&f.pool, &f.query())
        .await
        .expect("stock_on_hand");
    assert!(!on_hand.is_empty());
    assert!(on_hand
        .iter()
        .all(|r| r.category_name.as_deref() == Some(&name)));
    let costs = ReportService::cost_summary(&f.pool, &f.query())
        .await
        .expect("cost_summary");
    let cost = costs.iter().find(|r| r.product_id == f.product);
    assert_eq!(
        cost.and_then(|r| r.category_name.as_deref()),
        Some(name.as_str())
    );
    let used = ReportService::protocol_consumption(&f.pool, &f.query())
        .await
        .expect("protocol_consumption");
    assert_eq!(used[0].category_name.as_deref(), Some(name.as_str()));

    f.reverse(issue).await;
    let row = category_row(&f, &name).await;
    assert_eq!(row.cogs_amount, Decimal::ZERO, "領用沖銷後成本應抵銷");
    assert_eq!(row.purchase_amount, Decimal::from(1000));
}

async fn category_row(f: &Fixture, name: &str) -> PurchaseSalesCategorySummary {
    let query = ReportQuery {
        product_id: None,
        protocol_id: None,
        ..f.query()
    };
    ReportService::purchase_sales_by_category(&f.pool, &query)
        .await
        .expect("by category")
        .into_iter()
        .find(|r| r.category_name == name)
        .expect("類別應出現在彙總中")
}
