-- 退回 032_low_stock_company_total.sql：資料庫由 032 回到 031。用法與規範見本目錄 README.md。
-- 會失去的資料：無。只還原 014 的低庫存檢視表。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 32 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 32，沒有做任何變更', v;
    END IF;
END $$;

DROP VIEW public.v_low_stock_alerts;
DROP VIEW public.v_alert_stock_by_warehouse;
DROP FUNCTION public.fn_qty_to_base(uuid, numeric, character varying);

CREATE VIEW public.v_low_stock_alerts AS
 SELECT inv.warehouse_id,
    w.name AS warehouse_name,
    p.id AS product_id,
    p.sku AS product_sku,
    p.name AS product_name,
    p.base_uom,
    inv.on_hand_qty_base AS qty_on_hand,
    p.safety_stock,
    p.reorder_point,
        CASE
            WHEN (inv.on_hand_qty_base <= (0)::numeric) THEN 'out_of_stock'::text
            WHEN ((p.safety_stock IS NOT NULL) AND (inv.on_hand_qty_base < p.safety_stock)) THEN 'below_safety'::text
            WHEN ((p.reorder_point IS NOT NULL) AND (inv.on_hand_qty_base < p.reorder_point)) THEN 'below_reorder'::text
            ELSE 'below_safety'::text
        END AS stock_status
   FROM ((public.inventory_snapshots inv
     JOIN public.products p ON ((inv.product_id = p.id)))
     JOIN public.warehouses w ON ((inv.warehouse_id = w.id)))
  WHERE (p.is_active AND w.is_active AND (NOT w.exclude_from_alerts) AND ((inv.on_hand_qty_base <= (0)::numeric) OR ((p.safety_stock IS NOT NULL) AND (inv.on_hand_qty_base < p.safety_stock)) OR ((p.reorder_point IS NOT NULL) AND (inv.on_hand_qty_base < p.reorder_point))));

DELETE FROM public._sqlx_migrations WHERE version = 32;
COMMIT;
