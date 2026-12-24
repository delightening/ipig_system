//! cargo-fuzz 的入口。只在 `--cfg fuzzing` 下編譯，不會進正式 binary。
//!
//! 這裡只轉呼叫**產品程式碼**的解析器。不要在 fuzz target 裡重寫一份解析邏輯，
//! 那樣測到的是複製品。

use crate::services::{data_import, holiday, product_parser, AnimalImportExportService};

/// 動物基本資料與體重匯入（Excel / CSV）。
pub fn animal_import(data: &[u8]) {
    AnimalImportExportService::fuzz_parse_import(data);
}

/// 產品匯入（Excel / CSV）。
pub fn product_import(data: &[u8]) {
    let _ = product_parser::parse_product_csv(data);
    let _ = product_parser::parse_product_excel(data);
}

/// IDXF 還原用的 NDJSON，以及外部來源的假日 JSON。
pub fn json_import(data: &[u8]) {
    let _ = data_import::parse_ndjson(data);
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = holiday::parse::parse_holiday_year(text);
    }
}
