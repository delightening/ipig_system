-- ============================================================================
-- down/035_amendment_vet_and_chair.sql：退回 035（變更申請的獸醫審查與召集人簽核）
-- ============================================================================
-- 執行方式：先停止後端，再用 psql 執行本檔。只退回 035 這一號。
--
-- 會失去的資料：無。
--
-- 結構無法完全還原：PostgreSQL 不能移除列舉值，VET_REVIEW 與 PENDING_CHAIR 會留著
--
-- 列舉值沒有資料使用時不影響舊版。之後重新套用 035 也不會出錯（ADD VALUE IF NOT EXISTS）。
--
-- 只要有變更申請目前停在這兩個狀態，或狀態歷程曾經走過，舊版程式就無法讀取，
-- 本檔會中止且不做任何變更。這些紀錄屬於審查歷程，不可為了退回而刪改。
\set ON_ERROR_STOP on

BEGIN;

DO $$
DECLARE
    current_version bigint;
    amendment_count bigint;
    history_count bigint;
BEGIN
    SELECT max(version) INTO current_version FROM public._sqlx_migrations;
    IF current_version IS DISTINCT FROM 35 THEN
        RAISE EXCEPTION '目前資料庫版本是 %，不是 35，不能執行 035 的退回檔', current_version;
    END IF;

    SELECT count(*) INTO amendment_count
    FROM public.amendments WHERE status::text IN ('VET_REVIEW', 'PENDING_CHAIR');
    SELECT count(*) INTO history_count
    FROM public.amendment_status_history
    WHERE from_status::text IN ('VET_REVIEW', 'PENDING_CHAIR')
       OR to_status::text IN ('VET_REVIEW', 'PENDING_CHAIR');
    IF amendment_count > 0 OR history_count > 0 THEN
        RAISE EXCEPTION '有 % 筆變更申請停在獸醫審查或待召集人簽核，% 筆狀態歷程用到這兩個狀態，舊版程式無法讀取，中止退回',
            amendment_count, history_count;
    END IF;
END
$$;

DELETE FROM public._sqlx_migrations WHERE version = 35;

COMMIT;
