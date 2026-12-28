-- 退回 044_widen_text_columns_for_chinese.sql：資料庫由 044 回到 043。用法與規範見本目錄 README.md。
-- 會失去的資料：無。若已有內容超過舊上限，縮回時會報錯「value too long」並整支取消，需先人工縮短該筆內容。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 44 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 44，沒有做任何變更', v;
    END IF;
END $$;

-- 檢視表引用了 products.name 與 warehouses.name，改型別前要先移除，改完再建回。
DROP VIEW public.v_alert_stock_by_warehouse, public.v_low_stock_alerts,
          public.v_expiry_alerts, public.v_inventory_summary;

ALTER TABLE public.affiliation_types
    ALTER COLUMN name TYPE varchar(100);
ALTER TABLE public.amendments
    ALTER COLUMN title TYPE varchar(200);
ALTER TABLE public.animal_blood_test_items
    ALTER COLUMN item_name TYPE varchar(200),
    ALTER COLUMN result_value TYPE varchar(100),
    ALTER COLUMN reference_range TYPE varchar(100);
ALTER TABLE public.animal_blood_tests
    ALTER COLUMN lab_name TYPE varchar(200);
ALTER TABLE public.animal_import_batches
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.animal_record_attachments
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.animal_sources
    ALTER COLUMN name TYPE varchar(100),
    ALTER COLUMN contact TYPE varchar(100);
ALTER TABLE public.animal_sudden_deaths
    ALTER COLUMN location TYPE varchar(100);
ALTER TABLE public.animal_surgeries
    ALTER COLUMN surgery_site TYPE varchar(200),
    ALTER COLUMN positioning TYPE varchar(500);
ALTER TABLE public.animal_transfers
    ALTER COLUMN to_institution TYPE varchar(200);
ALTER TABLE public.animal_vaccinations
    ALTER COLUMN vaccine TYPE varchar(100),
    ALTER COLUMN deworming_dose TYPE varchar(100);
ALTER TABLE public.animals
    ALTER COLUMN breed_other TYPE varchar(100);
ALTER TABLE public.attachments
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.blood_test_panels
    ALTER COLUMN name TYPE varchar(100);
ALTER TABLE public.blood_test_presets
    ALTER COLUMN name TYPE varchar(100);
ALTER TABLE public.blood_test_templates
    ALTER COLUMN name TYPE varchar(200),
    ALTER COLUMN reference_range TYPE varchar(100);
ALTER TABLE public.buildings
    ALTER COLUMN name TYPE varchar(200);
ALTER TABLE public.change_requests
    ALTER COLUMN title TYPE varchar(300);
ALTER TABLE public.chart_of_accounts
    ALTER COLUMN name TYPE varchar(200);
ALTER TABLE public.competency_assessments
    ALTER COLUMN skill_area TYPE varchar(200),
    ALTER COLUMN method TYPE varchar(100);
ALTER TABLE public.controlled_documents
    ALTER COLUMN title TYPE varchar(300),
    ALTER COLUMN category TYPE varchar(100);
ALTER TABLE public.departments
    ALTER COLUMN name TYPE varchar(200);
ALTER TABLE public.environment_monitoring_points
    ALTER COLUMN name TYPE varchar(200);
ALTER TABLE public.equipment
    ALTER COLUMN name TYPE varchar(200),
    ALTER COLUMN model TYPE varchar(200),
    ALTER COLUMN serial_number TYPE varchar(100),
    ALTER COLUMN location TYPE varchar(200),
    ALTER COLUMN department TYPE varchar(100);
ALTER TABLE public.equipment_calibrations
    ALTER COLUMN report_number TYPE varchar(100),
    ALTER COLUMN inspector TYPE varchar(100),
    ALTER COLUMN equipment_serial_number TYPE varchar(100),
    ALTER COLUMN certificate_number TYPE varchar(100),
    ALTER COLUMN performed_by TYPE varchar(100),
    ALTER COLUMN acceptance_criteria TYPE varchar(200),
    ALTER COLUMN measurement_uncertainty TYPE varchar(100),
    ALTER COLUMN protocol_number TYPE varchar(100),
    ALTER COLUMN calibration_lab_name TYPE varchar(200),
    ALTER COLUMN calibration_lab_accreditation TYPE varchar(100),
    ALTER COLUMN reading_before TYPE varchar(100),
    ALTER COLUMN reading_after TYPE varchar(100);
ALTER TABLE public.equipment_maintenance_records
    ALTER COLUMN performed_by TYPE varchar(100);
ALTER TABLE public.equipment_suppliers
    ALTER COLUMN contact_person TYPE varchar(100);
ALTER TABLE public.expiry_monthly_snapshots
    ALTER COLUMN product_name TYPE varchar(255);
ALTER TABLE public.export_jobs
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.facilities
    ALTER COLUMN name TYPE varchar(200),
    ALTER COLUMN contact_person TYPE varchar(100);
ALTER TABLE public.formulation_records
    ALTER COLUMN batch_number TYPE varchar(100),
    ALTER COLUMN concentration TYPE varchar(100),
    ALTER COLUMN volume TYPE varchar(100);
ALTER TABLE public.google_calendar_config
    ALTER COLUMN calendar_name TYPE varchar(255),
    ALTER COLUMN event_title_template TYPE varchar(255);
ALTER TABLE public.import_jobs
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.invitations
    ALTER COLUMN organization TYPE varchar(255),
    ALTER COLUMN position TYPE varchar(100);
ALTER TABLE public.management_reviews
    ALTER COLUMN title TYPE varchar(300);
ALTER TABLE public.message_attachments
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.message_threads
    ALTER COLUMN subject TYPE varchar(200);
ALTER TABLE public.notifications
    ALTER COLUMN title TYPE varchar(200);
ALTER TABLE public.partners
    ALTER COLUMN name TYPE varchar(200),
    ALTER COLUMN payment_terms TYPE varchar(100);
ALTER TABLE public.pens
    ALTER COLUMN name TYPE varchar(200);
ALTER TABLE public.product_categories
    ALTER COLUMN name TYPE varchar(100);
ALTER TABLE public.products
    ALTER COLUMN name TYPE varchar(200),
    ALTER COLUMN license_no TYPE varchar(100),
    ALTER COLUMN storage_conditions TYPE varchar(200);
ALTER TABLE public.protocol_activities
    ALTER COLUMN target_entity_name TYPE varchar(255);
ALTER TABLE public.protocol_attachments
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.protocols
    ALTER COLUMN title TYPE varchar(500);
ALTER TABLE public.qa_audit_schedules
    ALTER COLUMN title TYPE varchar(255);
ALTER TABLE public.qa_inspections
    ALTER COLUMN title TYPE varchar(255);
ALTER TABLE public.qa_non_conformances
    ALTER COLUMN title TYPE varchar(255);
ALTER TABLE public.qa_schedule_items
    ALTER COLUMN title TYPE varchar(255);
ALTER TABLE public.qa_sop_documents
    ALTER COLUMN title TYPE varchar(255),
    ALTER COLUMN category TYPE varchar(100);
ALTER TABLE public.reference_standards
    ALTER COLUMN name TYPE varchar(200),
    ALTER COLUMN serial_number TYPE varchar(100),
    ALTER COLUMN traceable_to TYPE varchar(500),
    ALTER COLUMN national_standard_number TYPE varchar(200),
    ALTER COLUMN calibration_lab TYPE varchar(200),
    ALTER COLUMN calibration_lab_accreditation TYPE varchar(100),
    ALTER COLUMN certificate_number TYPE varchar(100),
    ALTER COLUMN measurement_uncertainty TYPE varchar(100);
ALTER TABLE public.report_history
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.risk_register
    ALTER COLUMN title TYPE varchar(300);
ALTER TABLE public.role_training_requirements
    ALTER COLUMN training_topic TYPE varchar(200);
ALTER TABLE public.roles
    ALTER COLUMN name TYPE varchar(100);
ALTER TABLE public.security_alerts
    ALTER COLUMN title TYPE varchar(255);
ALTER TABLE public.sku_categories
    ALTER COLUMN name TYPE varchar(50);
ALTER TABLE public.sku_subcategories
    ALTER COLUMN name TYPE varchar(50);
ALTER TABLE public.species
    ALTER COLUMN name TYPE varchar(100);
ALTER TABLE public.storage_locations
    ALTER COLUMN name TYPE varchar(200);
ALTER TABLE public.study_final_reports
    ALTER COLUMN title TYPE varchar(500);
ALTER TABLE public.training_records
    ALTER COLUMN course_name TYPE varchar(200);
ALTER TABLE public.treatment_drug_options
    ALTER COLUMN name TYPE varchar(200),
    ALTER COLUMN display_name TYPE varchar(200);
ALTER TABLE public.users
    ALTER COLUMN organization TYPE varchar(200),
    ALTER COLUMN position TYPE varchar(100);
ALTER TABLE public.vet_patrol_entry_photos
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.vet_patrol_photos
    ALTER COLUMN file_name TYPE varchar(255);
ALTER TABLE public.warehouses
    ALTER COLUMN name TYPE varchar(200);
ALTER TABLE public.zones
    ALTER COLUMN name TYPE varchar(200);

-- 以下四個檢視表的定義與更新前相同
CREATE VIEW public.v_alert_stock_by_warehouse AS
 SELECT sl.product_id,
    w.id AS warehouse_id,
    w.code AS warehouse_code,
    w.name AS warehouse_name,
    sum(
        CASE
            WHEN (sl.direction = ANY (ARRAY['in'::public.stock_direction, 'transfer_in'::public.stock_direction, 'adjust_in'::public.stock_direction])) THEN sl.qty_base
            WHEN (sl.direction = ANY (ARRAY['out'::public.stock_direction, 'transfer_out'::public.stock_direction, 'adjust_out'::public.stock_direction])) THEN (- sl.qty_base)
            ELSE (0)::numeric
        END) AS qty_on_hand
   FROM (public.stock_ledger sl
     JOIN public.warehouses w ON ((w.id = sl.warehouse_id)))
  WHERE (w.is_active AND (NOT w.exclude_from_alerts))
  GROUP BY sl.product_id, w.id, w.code, w.name;

CREATE VIEW public.v_low_stock_alerts AS
 WITH totals AS (
         SELECT v_alert_stock_by_warehouse.product_id,
            sum(v_alert_stock_by_warehouse.qty_on_hand) AS qty_on_hand
           FROM public.v_alert_stock_by_warehouse
          GROUP BY v_alert_stock_by_warehouse.product_id
        ), stock AS (
         SELECT p.id AS product_id,
            p.sku AS product_sku,
            p.name AS product_name,
            p.base_uom,
            COALESCE(t.qty_on_hand, (0)::numeric) AS qty_on_hand,
            (t.product_id IS NOT NULL) AS has_history,
            public.fn_qty_to_base(p.id, p.safety_stock, p.safety_stock_uom) AS safety_stock,
            public.fn_qty_to_base(p.id, p.reorder_point, p.reorder_point_uom) AS reorder_point
           FROM (public.products p
             LEFT JOIN totals t ON ((t.product_id = p.id)))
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
            WHEN (qty_on_hand <= (0)::numeric) THEN 'out_of_stock'::text
            WHEN (qty_on_hand < safety_stock) THEN 'below_safety'::text
            ELSE 'below_reorder'::text
        END AS stock_status
   FROM stock
  WHERE ((qty_on_hand < safety_stock) OR (qty_on_hand < reorder_point) OR ((qty_on_hand <= (0)::numeric) AND has_history));

COMMENT ON VIEW public.v_low_stock_alerts IS '低庫存的唯一判斷來源（一品項一列，全公司合計，門檻已換算成基本單位）。通知、email、低庫存總表與庫存列表共用。';

CREATE VIEW public.v_expiry_alerts AS
 SELECT p.id AS product_id,
    p.sku,
    p.name AS product_name,
    p.spec,
    p.category_code,
    sl.warehouse_id,
    w.code AS warehouse_code,
    w.name AS warehouse_name,
    sl.batch_no,
    sl.expiry_date,
    sum(
        CASE
            WHEN (sl.direction = ANY (ARRAY['in'::public.stock_direction, 'transfer_in'::public.stock_direction, 'adjust_in'::public.stock_direction])) THEN sl.qty_base
            ELSE (- sl.qty_base)
        END) AS on_hand_qty,
    p.base_uom,
    (sl.expiry_date - CURRENT_DATE) AS days_until_expiry,
        CASE
            WHEN (sl.expiry_date < CURRENT_DATE) THEN 'expired'::text
            ELSE 'expiring_soon'::text
        END AS expiry_status,
    COALESCE(inv.on_hand_qty_base, (0)::numeric) AS total_qty
   FROM (((public.stock_ledger sl
     JOIN public.products p ON ((sl.product_id = p.id)))
     JOIN public.warehouses w ON ((sl.warehouse_id = w.id)))
     LEFT JOIN public.inventory_snapshots inv ON (((inv.product_id = p.id) AND (inv.warehouse_id = sl.warehouse_id))))
  WHERE ((p.track_expiry = true) AND (sl.expiry_date IS NOT NULL) AND (p.is_active = true) AND (sl.expiry_date >= (CURRENT_DATE - 90)))
  GROUP BY p.id, p.sku, p.name, p.spec, p.category_code, sl.warehouse_id, w.code, w.name, sl.batch_no, sl.expiry_date, p.base_uom, inv.on_hand_qty_base
 HAVING ((sum(
        CASE
            WHEN (sl.direction = ANY (ARRAY['in'::public.stock_direction, 'transfer_in'::public.stock_direction, 'adjust_in'::public.stock_direction])) THEN sl.qty_base
            ELSE (- sl.qty_base)
        END) > (0)::numeric) AND (sl.expiry_date <= (CURRENT_DATE + 60)));

CREATE VIEW public.v_inventory_summary AS
 SELECT w.id AS warehouse_id,
    w.code AS warehouse_code,
    w.name AS warehouse_name,
    p.id AS product_id,
    p.sku,
    p.name AS product_name,
    p.base_uom,
    p.category_code,
    inv.on_hand_qty_base,
    inv.avg_cost,
    p.safety_stock,
    p.reorder_point
   FROM ((public.inventory_snapshots inv
     JOIN public.warehouses w ON ((inv.warehouse_id = w.id)))
     JOIN public.products p ON ((inv.product_id = p.id)))
  WHERE (p.is_active AND w.is_active)
  ORDER BY w.code, p.sku;

DELETE FROM public._sqlx_migrations WHERE version = 44;
COMMIT;
