-- 出勤、訓練與設備規則（使用者 2026-12-24 決定）
--
-- 編號 035：033、034 由 PR 384（變更申請分級與安樂死在場人員）使用。
-- 合併順序：須在 PR 384 之後。
--
-- 1. 加班照實際分鐘計算：時數欄位加大小數位（原本 2 位，25 分鐘會存成 0.42）。
-- 2. 假日分成「值班」與「加班」：新增 work_kind，平日不能登錄值班。
--    既有資料一律視為加班（畫面原本就顯示為加班），不回頭改時數或倍率。
-- 3. 加班送出後只通知負責人，不再廣播給行政與管理員。
-- 4. 訓練紀錄：核對人與核對時間；有核對時間即鎖定。
-- 5. 不符合事項記錄來源校正紀錄，一筆校正最多自動開立一張。

ALTER TABLE overtime_records
    ALTER COLUMN hours TYPE numeric(9,4),
    ALTER COLUMN tier1_hours TYPE numeric(9,4),
    ALTER COLUMN tier2_hours TYPE numeric(9,4),
    ALTER COLUMN weighted_hours TYPE numeric(10,4),
    ADD COLUMN work_kind varchar(20) NOT NULL DEFAULT 'overtime';

ALTER TABLE overtime_records
    ADD CONSTRAINT chk_overtime_work_kind CHECK (work_kind IN ('overtime', 'duty')),
    ADD CONSTRAINT chk_overtime_duty_not_weekday
        CHECK (work_kind <> 'duty' OR overtime_type <> 'A');

COMMENT ON COLUMN overtime_records.work_kind IS
    '工作性質：overtime=加班（依倍率）；duty=值班（另計值班費，仍記實際起訖與時數）';
COMMENT ON COLUMN overtime_records.calc_unit IS
    '計費單位：hour=加班按時數；day=值班。035 之前的 B/C/D 加班也是 day';
COMMENT ON COLUMN overtime_records.tier1_hours IS '平日加班前 2 小時時數（×4/3）';
COMMENT ON COLUMN overtime_records.tier2_hours IS '平日加班超過 2 小時時數（×5/3）';
COMMENT ON COLUMN overtime_records.weighted_hours IS
    '時數乘倍率：平日 tier1×(4/3) + tier2×(5/3)；假日加班 ×2；值班為 0。035 之前的平日以 1.33、1.66 計，B/C/D 為 0';

DELETE FROM notification_routing
WHERE event_type = 'overtime_submitted'
  AND target_kind = 'role'
  AND target_value IN ('ADMIN_STAFF', 'admin');

INSERT INTO notification_routing (event_type, role_code, channel, description, target_kind, target_value)
VALUES ('overtime_submitted', NULL, 'in_app', '加班待核准（通知負責人）',
        'resolver', 'overtime_current_stage_approvers')
ON CONFLICT DO NOTHING;

ALTER TABLE training_records
    ADD COLUMN verified_by uuid REFERENCES users(id),
    ADD COLUMN verified_at timestamptz,
    ADD CONSTRAINT chk_training_verified_pair
        CHECK ((verified_by IS NULL) = (verified_at IS NULL)),
    ADD CONSTRAINT chk_training_not_self_verified
        CHECK (verified_by IS NULL OR verified_by <> user_id);

COMMENT ON COLUMN training_records.verified_at IS '主管核對時間；有值即鎖定，不可再修改';

ALTER TABLE qa_non_conformances
    ADD COLUMN related_calibration_id uuid UNIQUE REFERENCES equipment_calibrations(id);

COMMENT ON COLUMN qa_non_conformances.related_calibration_id IS
    '由校正不合格自動開立時的來源校正紀錄；被引用的校正紀錄不可刪除';

COMMENT ON COLUMN overtime_records.start_time IS
    '開始時間：台灣當地時刻直接標成 UTC（使用者 2026-12-24 決定不換算既有資料），顯示時取字面時分；與 attendance_records 的真實 UTC 差 8 小時';
COMMENT ON COLUMN overtime_records.end_time IS
    '結束時間：存法同 start_time；跨夜時日期為 overtime_date 的隔天';
