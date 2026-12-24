use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    models::{Product, ProductQuery, ProductUomConversion, UpdateProductRequest},
    AppError, Result,
};

/// 依 SKU 檢查產品是否已存在（出現在 product.rs + sku.rs 共 3 處）
pub async fn exists_product_by_sku(pool: &PgPool, sku: &str) -> Result<bool> {
    let exists = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM products WHERE sku = $1)")
        .bind(sku)
        .fetch_one(pool)
        .await
        .map_err(AppError::Database)?;
    Ok(exists)
}

/// 查詢子分類名稱。
pub async fn find_subcategory_name(
    pool: &PgPool,
    category_code: &str,
    subcategory_code: &str,
) -> Result<Option<String>> {
    let name: Option<String> = sqlx::query_scalar(
        "SELECT name FROM sku_subcategories WHERE category_code = $1 AND code = $2",
    )
    .bind(category_code)
    .bind(subcategory_code)
    .fetch_optional(pool)
    .await?;
    Ok(name)
}

/// 依名稱+規格檢查產品是否已存在（匯入重複檢測用）。
pub async fn exists_product_by_name_spec(
    pool: &PgPool,
    name: &str,
    spec: Option<&str>,
) -> Result<bool> {
    let exists: bool = if spec.is_none() {
        sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1 FROM products
                WHERE LOWER(TRIM(name)) = LOWER(TRIM($1))
                  AND (spec IS NULL OR TRIM(COALESCE(spec, '')) = '')
            )
            "#,
        )
        .bind(name)
        .fetch_one(pool)
        .await?
    } else {
        sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1 FROM products
                WHERE LOWER(TRIM(name)) = LOWER(TRIM($1))
                  AND LOWER(TRIM(COALESCE(spec, ''))) = LOWER(TRIM($2))
            )
            "#,
        )
        .bind(name)
        .bind(spec.unwrap_or(""))
        .fetch_one(pool)
        .await?
    };
    Ok(exists)
}

/// 依 ID 查詢單一產品。
pub async fn find_product_by_id(pool: &PgPool, id: Uuid) -> Result<Option<Product>> {
    let product = sqlx::query_as::<_, Product>("SELECT * FROM products WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(product)
}

/// 查詢產品的單位換算列表。
pub async fn list_uom_conversions(
    pool: &PgPool,
    product_id: Uuid,
) -> Result<Vec<ProductUomConversion>> {
    let conversions = sqlx::query_as::<_, ProductUomConversion>(
        "SELECT * FROM product_uom_conversions WHERE product_id = $1 ORDER BY uom",
    )
    .bind(product_id)
    .fetch_all(pool)
    .await?;
    Ok(conversions)
}

/// 更新產品欄位（SKU 為 None 時保留原值）。
pub async fn update_product(
    pool: &PgPool,
    id: Uuid,
    sku: Option<&str>,
    req: &UpdateProductRequest,
) -> Result<Option<Product>> {
    let product = bind_update_product(
        sqlx::query_as::<_, Product>(UPDATE_PRODUCT_SQL),
        id,
        sku,
        req,
    )
    .fetch_optional(pool)
    .await?;
    Ok(product)
}

/// Tx 版本：與 `update_product` 共用相同 SQL / 綁定邏輯，但接 `&mut Transaction`，
/// 讓 Service 能與後續的 `sync_uom_conversions_tx` + `log_activity_tx` 在同一 tx 內原子落地。
/// 由 PR #164 Gemini review 指出：原 Service 直接用 `update_product(pool, ...)` 會在
/// audit 失敗時產生資料不一致（product 已 commit，uom/audit rollback）。
pub async fn update_product_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: Uuid,
    sku: Option<&str>,
    req: &UpdateProductRequest,
) -> Result<Option<Product>> {
    let product = bind_update_product(
        sqlx::query_as::<_, Product>(UPDATE_PRODUCT_SQL),
        id,
        sku,
        req,
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(product)
}

/// 共用綁定輔助：避免 pool / tx 版本在參數綁定上重複。
fn bind_update_product<'a>(
    q: sqlx::query::QueryAs<'a, sqlx::Postgres, Product, sqlx::postgres::PgArguments>,
    id: Uuid,
    sku: Option<&'a str>,
    req: &'a UpdateProductRequest,
) -> sqlx::query::QueryAs<'a, sqlx::Postgres, Product, sqlx::postgres::PgArguments> {
    q.bind(sku)
        .bind(&req.name)
        .bind(&req.spec)
        .bind(&req.category_code)
        .bind(&req.subcategory_code)
        .bind(&req.pack_unit)
        .bind(req.pack_qty)
        .bind(req.track_batch)
        .bind(req.track_expiry)
        .bind(req.default_expiry_days)
        .bind(req.safety_stock)
        .bind(&req.safety_stock_uom)
        .bind(req.reorder_point)
        .bind(&req.reorder_point_uom)
        .bind(req.cost_price)
        .bind(req.selling_price)
        .bind(&req.barcode)
        .bind(&req.image_url)
        .bind(&req.license_no)
        .bind(&req.storage_condition)
        .bind(&req.tags)
        .bind(&req.status)
        .bind(&req.remark)
        .bind(req.is_active)
        .bind(id)
}

const UPDATE_PRODUCT_SQL: &str = r#"
UPDATE products SET
    sku = COALESCE($1, sku),
    name = COALESCE($2, name),
    spec = COALESCE($3, spec),
    category_code = COALESCE($4, category_code),
    subcategory_code = COALESCE($5, subcategory_code),
    pack_unit = COALESCE($6, pack_unit),
    pack_qty = COALESCE($7, pack_qty),
    track_batch = COALESCE($8, track_batch),
    track_expiry = COALESCE($9, track_expiry),
    default_expiry_days = COALESCE($10, default_expiry_days),
    safety_stock = COALESCE($11, safety_stock),
    safety_stock_uom = COALESCE($12, safety_stock_uom),
    reorder_point = COALESCE($13, reorder_point),
    reorder_point_uom = COALESCE($14, reorder_point_uom),
    cost_price = COALESCE($15, cost_price),
    selling_price = COALESCE($16, selling_price),
    barcode = COALESCE($17, barcode),
    image_url = COALESCE($18, image_url),
    license_no = COALESCE($19, license_no),
    storage_condition = COALESCE($20, storage_condition),
    tags = COALESCE($21, tags),
    status = COALESCE($22, status),
    remark = COALESCE($23, remark),
    is_active = COALESCE($24, is_active),
    updated_at = NOW()
WHERE id = $25
RETURNING *
"#;

/// 依查詢條件列出產品（動態 WHERE + 參數綁定）
pub async fn list_products(pool: &PgPool, query: &ProductQuery) -> Result<Vec<Product>> {
    let sql = build_list_sql(query);
    let q = bind_list_params(
        sqlx::query_as::<_, Product>(sqlx::AssertSqlSafe(sql)),
        query,
    );
    let products = q.fetch_all(pool).await?;
    Ok(products)
}

/// 根據查詢條件建構產品列表 SQL（參數化 $1, $2...，無注入風險）
fn build_list_sql(query: &ProductQuery) -> String {
    let mut conditions = Vec::new();
    let mut idx: i32 = 1;
    if query.keyword.is_some() {
        conditions.push(std::format!("(sku ILIKE ${idx} OR name ILIKE ${idx})"));
        idx += 1;
    }
    if query.category_id.is_some() {
        conditions.push(std::format!("category_id = ${idx}"));
        idx += 1;
    }
    if query.category_code.is_some() {
        conditions.push(std::format!("category_code = ${idx}"));
        idx += 1;
    }
    if query.subcategory_code.is_some() {
        conditions.push(std::format!("subcategory_code = ${idx}"));
        idx += 1;
    }
    if query.status.is_some() {
        conditions.push(std::format!("status = ${idx}"));
        idx += 1;
    }
    if query.is_active.is_some() {
        conditions.push(std::format!("is_active = ${idx}"));
    }
    let where_clause = if conditions.is_empty() {
        "1=1".to_string()
    } else {
        conditions.join(" AND ")
    };
    // Dynamic SQL with bind params ($1, $2...) — no injection risk
    // alt_uoms：單據明細的單位下拉要知道「這個品項還能填什麼」。以相關子查詢隨清單一起帶出，
    // 免得前端每選一個品項就補一次 GET /products/{id}。依 factor_to_base 遞增排序，
    // 下拉呈現順序即「小單位→大包裝」。
    //
    // `factor_to_base > 0` 必須與 `StockService::load_uom_tables` 的過濾一致：那邊會略過
    // 非正數 factor 的壞資料（乘上去會讓入庫變出庫或整行歸零），該單位因而形同未定義、
    // 被 `assert_lines_uom_defined` 擋成 400。這裡若照列，下拉就會出現一個後端必定拒絕的
    // 選項——「前後端判準同源」要成立，兩邊的過濾條件也必須一樣。
    [
        "SELECT p.*, ",
        ALT_UOMS_SUBQUERY,
        " AS alt_uoms FROM products p WHERE ",
        &where_clause,
        " ORDER BY p.sku",
    ]
    .concat()
}

/// 「這個品項還能填哪些單位」的相關子查詢（外層 SQL 必須以 `p` 為 `products` 的別名）。
///
/// 抽成共用常數是因為**判準必須同源**：品項清單（單據明細的單位下拉）與庫存清單
/// （從庫存挑品項建單據明細）都要列出同一組單位，而後端 `assert_lines_uom_defined`
/// 驗證時看的也是同一組。各自抄一份，日後改過濾條件時只改到其中一處，
/// 下拉就會出現後端必定拒絕的選項，或漏掉可用的選項。
///
/// 依 `factor_to_base` 遞增排序，下拉呈現順序即「小單位→大包裝」。
/// `factor_to_base > 0` 的理由見 `build_list_sql` 內的註解。
pub(crate) const ALT_UOMS_SUBQUERY: &str = "ARRAY(\
     SELECT c.uom FROM product_uom_conversions c \
     WHERE c.product_id = p.id AND c.factor_to_base > 0 ORDER BY c.factor_to_base\
 )::text[]";

/// 換算成基本單位的安全庫存與補貨點（外層 SQL 必須以 `p` 為 `products` 的別名）。
///
/// 庫存查詢的現有量永遠是基本單位，門檻卻可以用「盒」之類的單位設定，
/// 直接選 `p.safety_stock` 會讓「5 盒」顯示成 5 個。與 `v_low_stock_alerts` 用同一個函式。
pub(crate) const THRESHOLDS_IN_BASE_SQL: &str = "\
     fn_qty_to_base(p.id, p.safety_stock, p.safety_stock_uom) AS safety_stock, \
     fn_qty_to_base(p.id, p.reorder_point, p.reorder_point_uom) AS reorder_point";

/// 依查詢條件綁定參數至 SQL query
fn bind_list_params<'q>(
    mut q: sqlx::query::QueryAs<'q, sqlx::Postgres, Product, sqlx::postgres::PgArguments>,
    query: &'q ProductQuery,
) -> sqlx::query::QueryAs<'q, sqlx::Postgres, Product, sqlx::postgres::PgArguments> {
    if let Some(ref kw) = query.keyword {
        q = q.bind(std::format!("%{kw}%"));
    }
    if let Some(category_id) = query.category_id {
        q = q.bind(category_id);
    }
    if let Some(ref c) = query.category_code {
        q = q.bind(c.as_str());
    }
    if let Some(ref s) = query.subcategory_code {
        q = q.bind(s.as_str());
    }
    if let Some(ref s) = query.status {
        q = q.bind(s.as_str());
    }
    if let Some(is_active) = query.is_active {
        q = q.bind(is_active);
    }
    q
}
