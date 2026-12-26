-- 場區 3D 圖的內部標記（電箱、器材、監視器、倉儲區）
--
-- 每次上傳新增一列，最新一列為現用版本，舊版保留供查核。
-- 內容屬場內安全資訊，只能由系統內上傳，不得寫進 migration 或測試。

CREATE TABLE facility_map_versions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    data jsonb NOT NULL CHECK (jsonb_typeof(data) = 'object'),
    created_by uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_facility_map_versions_created_at ON facility_map_versions (created_at DESC);

COMMENT ON TABLE facility_map_versions IS '場區 3D 圖內部標記的歷次版本，created_at 最新者為現用版本';
COMMENT ON COLUMN facility_map_versions.data IS '標記內容：electrical、equipment、cameras、storage 四個陣列，格式由 3D 網站定義';
