//! 單據核准的行為基準：每種單據核准後的庫存流水、儲位與倉庫數量、傳票、狀態與稽核。
//!
//! 一般核准（`approve`）與管理員最終核准（`admin_approve`）各有一份「扣庫存、過帳、改狀態、
//! 留紀錄」。整理成同一份之前先把結果逐筆記下來；整理的 PR 不得修改這裡的預期值。
//!
//! 整合測試只能在獨立丟棄 DB 跑（`TEST_DATABASE_URL`），見 `common/test_db.rs`。

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::middleware::CurrentUser;
use erp_backend::models::{
    CreateDocumentRequest, DocStatus, DocType, Document, DocumentLineInput, DocumentWithLines,
};
use erp_backend::services::DocumentService;
use erp_backend::{ActorContext, AppError, SYSTEM_USER_ID};

#[path = "common/test_db.rs"]
mod test_db;

struct Fixture {
    pool: PgPool,
    maker: ActorContext,
    manager_id: Uuid,
    manager: ActorContext,
    admin_id: Uuid,
    admin: ActorContext,
    warehouse: Uuid,
    shelf: Uuid,
    other_warehouse: Uuid,
    other_shelf: Uuid,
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

async fn seed_warehouse(pool: &PgPool) -> (Uuid, Uuid) {
    let (warehouse, shelf) = (Uuid::new_v4(), Uuid::new_v4());
    let tag = warehouse.simple().to_string()[..10].to_string();
    sqlx::query("INSERT INTO warehouses (id, code, name) VALUES ($1, $2, '核准測試倉')")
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

/// 兩個倉各一個儲位、一個「1 盒 = 50 雙」且沒有維護成本的品項。
async fn setup() -> Fixture {
    let pool = test_db::connect_disposable(10).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations on test db");
    let manager_id = test_db::seed_other_user(&pool, "approve-manager").await;
    let admin_id = test_db::seed_other_user(&pool, "approve-admin").await;
    let (warehouse, shelf) = seed_warehouse(&pool).await;
    let (other_warehouse, other_shelf) = seed_warehouse(&pool).await;

    let (product, protocol) = (Uuid::new_v4(), Uuid::new_v4());
    let tag = product.simple().to_string()[..10].to_string();
    sqlx::query("INSERT INTO products (id, sku, name, base_uom) VALUES ($1, $2, '手套', '雙')")
        .bind(product)
        .bind(format!("SKU-{tag}"))
        .execute(&pool)
        .await
        .expect("seed product");
    sqlx::query(
        "INSERT INTO product_uom_conversions (id, product_id, uom, factor_to_base, base_uom) \
         VALUES (gen_random_uuid(), $1, '盒', 50, '雙')",
    )
    .bind(product)
    .execute(&pool)
    .await
    .expect("seed conversion");
    sqlx::query(
        "INSERT INTO protocols (id, protocol_no, title, status, pi_user_id, created_by, study_director_user_id) \
         VALUES ($1, $2, '核准測試計畫', 'APPROVED', $3, $3, $3)",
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
        manager_id,
        manager: actor(manager_id, "WAREHOUSE_MANAGER"),
        admin_id,
        admin: actor(admin_id, "admin"),
        warehouse,
        shelf,
        other_warehouse,
        other_shelf,
        product,
        protocol,
    }
}

/// 一筆庫存流水：(方向, 倉庫, 儲位, 基本單位數量, 單位成本, 批號, 效期)
type Movement = (
    String,
    Uuid,
    Option<Uuid>,
    Decimal,
    Option<Decimal>,
    Option<String>,
    Option<NaiveDate>,
);

fn dec(n: i64) -> Decimal {
    Decimal::from(n)
}

impl Fixture {
    fn line(
        &self,
        qty: i64,
        uom: &str,
        price: Option<i64>,
        shelf: Option<Uuid>,
    ) -> DocumentLineInput {
        DocumentLineInput {
            product_id: self.product,
            qty: dec(qty),
            uom: uom.into(),
            unit_price: price.map(dec),
            batch_no: None,
            expiry_date: None,
            remark: None,
            storage_location_id: shelf,
            storage_location_from_id: None,
            storage_location_to_id: None,
        }
    }

    async fn submitted(&self, doc_type: DocType, lines: Vec<DocumentLineInput>) -> Uuid {
        let transfer = doc_type == DocType::TR;
        let issue = doc_type == DocType::SO;
        let req = CreateDocumentRequest {
            doc_type,
            warehouse_id: (!transfer && !issue).then_some(self.warehouse),
            warehouse_from_id: transfer.then_some(self.warehouse),
            warehouse_to_id: transfer.then_some(self.other_warehouse),
            partner_id: None,
            source_doc_id: None,
            doc_date: chrono::Utc::now().date_naive(),
            remark: None,
            stocktake_scope: None,
            iacuc_no: None,
            protocol_id: issue.then_some(self.protocol),
            lines,
        };
        let id = DocumentService::create(&self.pool, &self.maker, &req)
            .await
            .expect("create document")
            .document
            .id;
        DocumentService::submit(&self.pool, &self.maker, id)
            .await
            .expect("submit document");
        id
    }

    async fn approve(&self, id: Uuid) -> Document {
        DocumentService::approve(&self.pool, &self.manager, id)
            .await
            .expect("approve")
            .document
    }

    /// 入庫 100 雙到儲位、50 雙未上架，單價 2 元。
    async fn receive(&self) -> Uuid {
        let id = self
            .submitted(
                DocType::GRN,
                vec![
                    self.line(100, "雙", Some(2), Some(self.shelf)),
                    self.line(1, "盒", Some(100), None),
                ],
            )
            .await;
        self.approve(id).await;
        id
    }

    /// 依明細順序、同一行內依方向排序。
    async fn movements(&self, id: Uuid) -> Vec<Movement> {
        sqlx::query_as(
            "SELECT s.direction::text, s.warehouse_id, s.storage_location_id, s.qty_base, \
                    s.unit_cost, s.batch_no, s.expiry_date \
             FROM stock_ledger s JOIN document_lines l ON l.id = s.line_id \
             WHERE s.doc_id = $1 ORDER BY l.line_no, s.direction::text",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .expect("ledger")
    }

    /// 傳票分錄：(科目, 借方, 貸方)，依行號。
    async fn postings(&self, id: Uuid) -> Vec<(String, Decimal, Decimal)> {
        sqlx::query_as(
            "SELECT a.code::text, l.debit_amount, l.credit_amount \
             FROM journal_entry_lines l \
             JOIN journal_entries e ON e.id = l.journal_entry_id \
             JOIN chart_of_accounts a ON a.id = l.account_id \
             WHERE e.source_entity_id = $1 ORDER BY l.line_no",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .expect("postings")
    }

    async fn audit_events(&self, id: Uuid) -> Vec<(String, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT event_type::text, actor_user_id FROM user_activity_logs \
             WHERE entity_type = 'document' AND entity_id = $1 ORDER BY created_at, id",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .expect("audit")
    }

    /// 稽核的顯示名稱，單號以 # 代替。
    async fn audit_labels(&self, id: Uuid) -> Vec<String> {
        let no = self.document(id).await.doc_no;
        let labels: Vec<String> = sqlx::query_scalar(
            "SELECT entity_display_name FROM user_activity_logs \
             WHERE entity_type = 'document' AND entity_id = $1 ORDER BY created_at, id",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .expect("audit labels");
        labels.iter().map(|label| label.replace(&no, "#")).collect()
    }

    async fn event_names(&self, id: Uuid) -> Vec<String> {
        let mut names: Vec<String> = self
            .audit_events(id)
            .await
            .into_iter()
            .map(|e| e.0)
            .collect();
        names.sort();
        names
    }

    /// (倉庫總量, 儲位總量)
    async fn on_hand(&self, warehouse: Uuid, shelf: Uuid) -> (Decimal, Decimal) {
        sqlx::query_as(
            "SELECT COALESCE((SELECT on_hand_qty_base FROM inventory_snapshots \
                              WHERE warehouse_id = $1 AND product_id = $3), 0), \
                    COALESCE((SELECT SUM(on_hand_qty) FROM storage_location_inventory \
                              WHERE storage_location_id = $2 AND product_id = $3), 0)",
        )
        .bind(warehouse)
        .bind(shelf)
        .bind(self.product)
        .fetch_one(&self.pool)
        .await
        .expect("on hand")
    }

    /// 某儲位收到的通知：(標題開頭, 收件者)
    async fn alerts(&self, shelf: Uuid, title: &str) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT user_id FROM notifications \
             WHERE related_entity_type = 'storage_location' AND related_entity_id = $1 \
               AND title LIKE $2 || '%'",
        )
        .bind(shelf)
        .bind(title)
        .fetch_all(&self.pool)
        .await
        .expect("alerts")
    }

    async fn document(&self, id: Uuid) -> Document {
        sqlx::query_as("SELECT * FROM documents WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .expect("document")
    }
}

/// 一般核准：五種會動庫存的單據，逐筆核對流水、數量與傳票。
#[tokio::test]
#[serial]
async fn normal_approval_records_every_movement() {
    let f = setup().await;
    let (wh, shelf) = (f.warehouse, f.shelf);

    // 入庫：以盒開立的明細換算成雙；沒選儲位的另留一筆稽核
    let grn = f.receive().await;
    assert_eq!(
        f.movements(grn).await,
        [
            (
                "in".into(),
                wh,
                Some(shelf),
                dec(100),
                Some(dec(2)),
                None,
                None
            ),
            ("in".into(), wh, None, dec(50), Some(dec(2)), None, None),
        ]
    );
    assert_eq!(f.on_hand(wh, shelf).await, (dec(150), dec(100)));
    assert_eq!(
        f.postings(grn).await,
        [
            ("1300".into(), dec(200), dec(0)),
            ("1300".into(), dec(100), dec(0)),
            ("2100".into(), dec(0), dec(300)),
        ]
    );
    assert_eq!(
        f.event_names(grn).await,
        [
            "DOC_APPROVE",
            "DOC_CREATE",
            "DOC_GRN_APPROVED_UNSHELVED",
            "DOC_SUBMIT"
        ]
    );
    let doc = f.document(grn).await;
    assert_eq!(doc.status, DocStatus::Approved);
    assert_eq!(doc.approved_by, Some(f.manager_id));
    assert!(doc.approved_at.is_some());
    assert_eq!(doc.receipt_status, None);

    // 退貨
    let pr = f
        .submitted(DocType::PR, vec![f.line(10, "雙", Some(2), Some(shelf))])
        .await;
    f.approve(pr).await;
    assert_eq!(
        f.movements(pr).await,
        [(
            "out".into(),
            wh,
            Some(shelf),
            dec(10),
            Some(dec(2)),
            None,
            None
        )]
    );
    assert_eq!(f.on_hand(wh, shelf).await, (dec(140), dec(90)));
    assert_eq!(
        f.postings(pr).await,
        [
            ("2100".into(), dec(20), dec(0)),
            ("1300".into(), dec(0), dec(20)),
        ]
    );

    // 領用：成本取平均進價
    let so = f
        .submitted(DocType::SO, vec![f.line(20, "雙", None, Some(shelf))])
        .await;
    f.approve(so).await;
    assert_eq!(
        f.movements(so).await,
        [(
            "out".into(),
            wh,
            Some(shelf),
            dec(20),
            Some(dec(2)),
            None,
            None
        )]
    );
    assert_eq!(f.on_hand(wh, shelf).await, (dec(120), dec(70)));
    assert_eq!(
        f.postings(so).await,
        [
            ("5200".into(), dec(40), dec(0)),
            ("1300".into(), dec(0), dec(40)),
        ]
    );

    // 調撥：兩端各一筆，不帶成本，也沒有傳票
    let mut line = f.line(30, "雙", None, None);
    line.storage_location_from_id = Some(shelf);
    line.storage_location_to_id = Some(f.other_shelf);
    let tr = f.submitted(DocType::TR, vec![line]).await;
    f.approve(tr).await;
    assert_eq!(
        f.movements(tr).await,
        [
            (
                "transfer_in".into(),
                f.other_warehouse,
                Some(f.other_shelf),
                dec(30),
                None,
                None,
                None
            ),
            (
                "transfer_out".into(),
                wh,
                Some(shelf),
                dec(30),
                None,
                None,
                None
            ),
        ]
    );
    assert_eq!(f.on_hand(wh, shelf).await, (dec(90), dec(40)));
    assert_eq!(
        f.on_hand(f.other_warehouse, f.other_shelf).await,
        (dec(30), dec(30))
    );
    assert_eq!(f.postings(tr).await, []);

    // 低於門檻的調整：一次核准就生效，沒有傳票
    let mut found = f.line(5, "雙", Some(2), Some(shelf));
    found.batch_no = Some("B1".into());
    found.expiry_date = NaiveDate::from_ymd_opt(2030, 1, 31);
    let adj = f
        .submitted(
            DocType::ADJ,
            vec![found, f.line(-4, "雙", Some(2), Some(shelf))],
        )
        .await;
    let doc = f.approve(adj).await;
    assert_eq!(doc.requires_manager_approval, Some(false));
    assert_eq!(doc.scrap_total_amount, Some(dec(18)));
    assert_eq!(doc.manager_approval_status, None);
    assert_eq!(
        f.movements(adj).await,
        [
            (
                "adjust_in".into(),
                wh,
                Some(shelf),
                dec(5),
                Some(dec(2)),
                Some("B1".into()),
                NaiveDate::from_ymd_opt(2030, 1, 31)
            ),
            (
                "adjust_out".into(),
                wh,
                Some(shelf),
                dec(4),
                Some(dec(2)),
                None,
                None
            ),
        ]
    );
    assert_eq!(f.on_hand(wh, shelf).await, (dec(91), dec(41)));
    assert_eq!(f.postings(adj).await, []);
    for id in [pr, so, tr, adj] {
        assert_eq!(
            f.event_names(id).await,
            ["DOC_APPROVE", "DOC_CREATE", "DOC_SUBMIT"]
        );
    }
}

/// 沒有單價可估的調整要兩階段核准：倉管核准只改簽核狀態，管理員核准後才動庫存。
#[tokio::test]
#[serial]
async fn final_approval_moves_stock_only_after_the_second_signature() {
    let f = setup().await;
    f.receive().await;
    let mut found = f.line(1, "盒", None, Some(f.shelf));
    found.batch_no = Some("B2".into());
    let adj = f
        .submitted(
            DocType::ADJ,
            vec![f.line(-30, "雙", None, Some(f.shelf)), found],
        )
        .await;

    // 倉管尚未核准，管理員不能先核准或駁回
    assert_rule(
        DocumentService::admin_approve(&f.pool, &f.admin, adj).await,
        "此單據尚未經倉庫管理員核准，無法進行管理員最終核准",
    );
    assert_rule(
        DocumentService::admin_reject(&f.pool, &f.admin, adj, "太早").await,
        "此單據尚未經倉庫管理員核准，無法進行管理員駁回",
    );

    let doc = f.approve(adj).await;
    assert_eq!(doc.status, DocStatus::Submitted);
    assert_eq!(doc.manager_approval_status.as_deref(), Some("wm_approved"));
    assert_eq!(doc.approved_by, Some(f.manager_id));
    assert_eq!(f.movements(adj).await, []);
    assert_eq!(f.on_hand(f.warehouse, f.shelf).await, (dec(150), dec(100)));

    let doc = DocumentService::admin_approve(&f.pool, &f.admin, adj)
        .await
        .expect("admin approve")
        .document;
    assert_eq!(doc.status, DocStatus::Approved);
    assert_eq!(doc.manager_approval_status.as_deref(), Some("approved"));
    assert_eq!(doc.approved_by, Some(f.manager_id), "保留倉管的核准紀錄");
    assert_eq!(doc.manager_approved_by, Some(f.admin_id));
    assert!(f.document(adj).await.manager_approved_at.is_some());
    assert_eq!(
        f.movements(adj).await,
        [
            (
                "adjust_out".into(),
                f.warehouse,
                Some(f.shelf),
                dec(30),
                None,
                None,
                None
            ),
            (
                "adjust_in".into(),
                f.warehouse,
                Some(f.shelf),
                dec(50),
                None,
                Some("B2".into()),
                None
            ),
        ]
    );
    assert_eq!(f.on_hand(f.warehouse, f.shelf).await, (dec(170), dec(120)));
    assert_eq!(f.postings(adj).await, []);
    assert_eq!(
        f.audit_events(adj).await,
        [
            ("DOC_CREATE".into(), Some(SYSTEM_USER_ID)),
            ("DOC_SUBMIT".into(), Some(SYSTEM_USER_ID)),
            ("DOC_WM_APPROVE".into(), Some(f.manager_id)),
            ("DOC_ADMIN_APPROVE".into(), Some(f.admin_id)),
        ]
    );

    assert_eq!(
        f.audit_labels(adj).await,
        [
            "ADJ: #",
            "ADJ: #",
            "ADJ: # (WM 核准)",
            "ADJ: # (ADMIN 核准)"
        ]
    );

    // 已生效的單據不能再核准、駁回或作廢
    let again = DocumentService::admin_approve(&f.pool, &f.admin, adj).await;
    assert_rule(again, "單據必須為已提交狀態");
    assert_rule(
        DocumentService::cancel(&f.pool, &f.maker, adj).await,
        "Cannot cancel approved documents. Use reversal instead.",
    );
}

/// 管理員駁回退回草稿、清掉倉管核准；可重新送審，也可作廢。全程不動庫存。
#[tokio::test]
#[serial]
async fn final_rejection_returns_to_draft_and_cancel_moves_nothing() {
    let f = setup().await;
    f.receive().await;
    let adj = f
        .submitted(DocType::ADJ, vec![f.line(-30, "雙", None, Some(f.shelf))])
        .await;
    f.approve(adj).await;

    let doc = DocumentService::admin_reject(&f.pool, &f.admin, adj, "數量不對")
        .await
        .expect("reject")
        .document;
    assert_eq!(doc.status, DocStatus::Draft);
    assert_eq!(doc.manager_approval_status.as_deref(), Some("rejected"));
    assert_eq!(doc.manager_approved_by, Some(f.admin_id));
    assert_eq!(doc.manager_reject_reason.as_deref(), Some("數量不對"));
    assert_eq!((doc.approved_by, doc.approved_at), (None, None));

    let doc = DocumentService::submit(&f.pool, &f.maker, adj)
        .await
        .expect("resubmit")
        .document;
    assert_eq!(doc.status, DocStatus::Submitted);
    assert_eq!(doc.manager_approval_status.as_deref(), Some("pending"));

    let doc = DocumentService::cancel(&f.pool, &f.maker, adj)
        .await
        .expect("cancel")
        .document;
    assert_eq!(doc.status, DocStatus::Cancelled);
    assert_eq!(f.movements(adj).await, []);
    assert_eq!(f.on_hand(f.warehouse, f.shelf).await, (dec(150), dec(100)));
    let events: Vec<String> = f.audit_events(adj).await.into_iter().map(|e| e.0).collect();
    assert_eq!(
        events,
        [
            "DOC_CREATE",
            "DOC_SUBMIT",
            "DOC_WM_APPROVE",
            "DOC_ADMIN_REJECT",
            "DOC_SUBMIT",
            "DOC_CANCEL"
        ]
    );
    assert_eq!(
        f.audit_labels(adj).await,
        [
            "ADJ: #",
            "ADJ: #",
            "ADJ: # (WM 核准)",
            "ADJ: # (ADMIN 駁回: 數量不對)",
            "ADJ: #",
            "ADJ: # (作廢)"
        ]
    );
}

/// 儲位數量不足時兩種核准都會擋下：單據與庫存不變，並通知按下核准的人。
/// 儲位查無該品項時則放行，但通知帳已失真。
#[tokio::test]
#[serial]
async fn shelf_shortage_blocks_and_missing_shelf_record_only_warns() {
    let f = setup().await;
    f.receive().await;

    // 倉庫有 150 雙、儲位只有 100 雙
    let small = f
        .submitted(
            DocType::ADJ,
            vec![f.line(-120, "雙", Some(2), Some(f.shelf))],
        )
        .await;
    let result = DocumentService::approve(&f.pool, &f.manager, small).await;
    assert!(matches!(result, Err(AppError::InsufficientStock { .. })));
    assert_eq!(f.document(small).await.status, DocStatus::Submitted);
    assert_eq!(f.document(small).await.approved_by, None);
    assert!(f
        .alerts(f.shelf, "[iPig] 領用卡關")
        .await
        .contains(&f.manager_id));

    let large = f
        .submitted(DocType::ADJ, vec![f.line(-120, "雙", None, Some(f.shelf))])
        .await;
    f.approve(large).await;
    let result = DocumentService::admin_approve(&f.pool, &f.admin, large).await;
    assert!(matches!(result, Err(AppError::InsufficientStock { .. })));
    let doc = f.document(large).await;
    assert_eq!(doc.status, DocStatus::Submitted);
    assert_eq!(doc.manager_approval_status.as_deref(), Some("wm_approved"));
    assert!(f
        .alerts(f.shelf, "[iPig] 領用卡關")
        .await
        .contains(&f.admin_id));

    for id in [small, large] {
        assert_eq!(f.movements(id).await, []);
    }
    assert_eq!(f.on_hand(f.warehouse, f.shelf).await, (dec(150), dec(100)));

    // 另一個儲位從沒有這個品項：倉庫總量夠就放行，儲位帳不變
    let empty_shelf = Uuid::new_v4();
    sqlx::query("INSERT INTO storage_locations (id, warehouse_id, code) VALUES ($1, $2, $3)")
        .bind(empty_shelf)
        .bind(f.warehouse)
        .bind(format!("E-{}", &empty_shelf.simple().to_string()[..10]))
        .execute(&f.pool)
        .await
        .expect("seed empty shelf");
    let normal = f
        .submitted(
            DocType::ADJ,
            vec![f.line(-5, "雙", Some(2), Some(empty_shelf))],
        )
        .await;
    f.approve(normal).await;
    let two_step = f
        .submitted(
            DocType::ADJ,
            vec![f.line(-5, "雙", None, Some(empty_shelf))],
        )
        .await;
    f.approve(two_step).await;
    DocumentService::admin_approve(&f.pool, &f.admin, two_step)
        .await
        .expect("admin approve");
    let alerts = f.alerts(empty_shelf, "[iPig] 儲位帳失真").await;
    assert!(alerts.contains(&f.manager_id) && alerts.contains(&f.admin_id));
    assert_eq!(
        f.on_hand(f.warehouse, empty_shelf).await,
        (dec(140), dec(0))
    );
}

fn assert_rule(result: Result<DocumentWithLines, AppError>, message: &str) {
    match result {
        Err(AppError::BusinessRule(m)) => assert_eq!(m, message),
        Err(e) => panic!("應為「{message}」，實得 {e:?}"),
        Ok(_) => panic!("應為「{message}」，卻成功"),
    }
}
