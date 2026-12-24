-- ============================================================================
-- 032_low_stock_company_total.sql
-- 低庫存統一判斷：全公司合計、換算成基本單位後再比較
-- ============================================================================
-- 編號：032。030、031 由 PR #376 使用。
--
-- 影響物件：新增函式 fn_qty_to_base、新增 view v_alert_stock_by_warehouse、
--           重建 view v_low_stock_alerts（欄位有變，不能用 CREATE OR REPLACE）。
-- 影響資料：無。不改任何表，回復時把 014 的 view 定義重建即可。
--
-- ## 為什麼要改
--
-- 1. 同一件事有三種算法：通知逐倉庫比、低庫存總表比全公司合計、庫存列表拿單一列去比。
--    安全庫存是整個公司共用一個值，拿單一倉庫去比會把「A 倉 60 + B 倉 60、安全庫存 100」
--    誤報成兩筆低庫存。
-- 2. 安全庫存與補貨點各有自己的單位（safety_stock_uom / reorder_point_uom），現有量永遠是
--    基本單位，原本兩邊直接比數字：安全庫存「5 盒」（1 盒 100 個）被當成 5 個，
--    剩 6 個時不會提醒。014 的註解記載了這個缺陷並留待另案，即本檔。
--
-- ## 判斷規則（通知、總表、庫存列表共用）
--
-- - 現有量 = 啟用中、且沒有關閉低庫存警報（exclude_from_alerts）的倉庫合計，取自 stock_ledger。
-- - out_of_stock ：合計 <= 0，且設了大於 0 的門檻，或曾經有過庫存異動。
-- - below_safety ：合計 < 安全庫存。
-- - below_reorder：合計 < 補貨點。

-- 把「數量＋單位」換算成該品項的基本單位。
-- 單位空白、就是基本單位、或沒有定義換算率時原樣回傳：沒有換算率時無從得知正確數量，
-- 維持原數字至少還會在庫存很低時提醒；回 NULL 會讓該品項完全不再提醒。
CREATE FUNCTION public.fn_qty_to_base(p_product_id uuid, p_qty numeric, p_uom character varying)
RETURNS numeric
LANGUAGE sql
STABLE
PARALLEL SAFE
AS $$
    SELECT trim_scale(p_qty * COALESCE(
        (SELECT c.factor_to_base
           FROM public.product_uom_conversions c
          WHERE c.product_id = p_product_id
            AND c.uom = public.uom_canonical(p_uom)
            AND c.factor_to_base > 0),
        1));
$$;

COMMENT ON FUNCTION public.fn_qty_to_base(uuid, numeric, character varying) IS
'把以 p_uom 表示的數量換算成品項基本單位；單位空白、為基本單位或未定義換算率時原樣回傳。';

-- 計入低庫存判斷的各倉現有量。總表的各倉分布也讀這裡，分布加總必等於合計。
CREATE VIEW public.v_alert_stock_by_warehouse AS
SELECT sl.product_id,
       w.id   AS warehouse_id,
       w.code AS warehouse_code,
       w.name AS warehouse_name,
       SUM(CASE
               WHEN sl.direction IN ('in', 'transfer_in', 'adjust_in') THEN sl.qty_base
               WHEN sl.direction IN ('out', 'transfer_out', 'adjust_out') THEN -sl.qty_base
               ELSE 0
           END) AS qty_on_hand
  FROM public.stock_ledger sl
  JOIN public.warehouses w ON w.id = sl.warehouse_id
 WHERE w.is_active AND NOT w.exclude_from_alerts
 GROUP BY sl.product_id, w.id, w.code, w.name;

DROP VIEW public.v_low_stock_alerts;

CREATE VIEW public.v_low_stock_alerts AS
WITH totals AS (
    SELECT product_id, SUM(qty_on_hand) AS qty_on_hand
      FROM public.v_alert_stock_by_warehouse
     GROUP BY product_id
), stock AS (
    SELECT p.id AS product_id,
           p.sku AS product_sku,
           p.name AS product_name,
           p.base_uom,
           COALESCE(t.qty_on_hand, 0) AS qty_on_hand,
           t.product_id IS NOT NULL AS has_history,
           public.fn_qty_to_base(p.id, p.safety_stock, p.safety_stock_uom) AS safety_stock,
           public.fn_qty_to_base(p.id, p.reorder_point, p.reorder_point_uom) AS reorder_point
      FROM public.products p
      LEFT JOIN totals t ON t.product_id = p.id
     WHERE p.is_active
)
SELECT product_id,
       product_sku,
       product_name,
       base_uom,
       qty_on_hand,
       safety_stock,
       reorder_point,
       CASE
           WHEN qty_on_hand <= 0 THEN 'out_of_stock'
           WHEN qty_on_hand < safety_stock THEN 'below_safety'
           ELSE 'below_reorder'
       END AS stock_status
  FROM stock
 WHERE qty_on_hand < safety_stock
    OR qty_on_hand < reorder_point
    OR (qty_on_hand <= 0 AND has_history);

COMMENT ON VIEW public.v_low_stock_alerts IS
'低庫存的唯一判斷來源（一品項一列，全公司合計，門檻已換算成基本單位）。通知、email、低庫存總表與庫存列表共用。';
