// 動物管理服務模組
//
// 將原 animal.rs 拆分為以下子模組：
// - core: 動物 CRUD、列表、批次分配
// - blood_test: 血液檢測模板與面板管理
// - medical: 病歷紀錄、疫苗、獸醫建議
// - surgery: 手術紀錄
// - observation: 觀察紀錄
// - weight: 體重紀錄
// - source: 動物來源管理
// - import_export: 動物資料匯入匯出

mod blood_test;
pub(crate) mod byproduct_sample;
pub mod care_record;
mod core;
pub mod excel_export;
mod exit_correction;
pub(crate) mod field_correction;
pub(crate) mod iacuc_event_date;
mod import_export;
pub(crate) mod medical;
pub(crate) mod observation;
pub mod pen_alignment;
pub(crate) mod quarantine;
pub mod sacrifice_backfill;
mod source;
pub(crate) mod species_link;
pub(crate) mod surgery;
pub mod surgery_flag_backfill;
mod transfer;
pub mod utils;
pub(crate) mod vet_advice;
pub(crate) mod vet_patrol;
pub(crate) mod weight;

pub use blood_test::AnimalBloodTestService;
pub use byproduct_sample::{
    ByproductMonthlyRow, ByproductSample, ByproductSampleService, CreateByproductSampleRequest,
    UpdateByproductSampleRequest,
};

pub use import_export::AnimalImportExportService;
pub use medical::AnimalMedicalService;
pub use observation::AnimalObservationService;
pub use source::AnimalSourceService;
pub use surgery::AnimalSurgeryService;
pub use transfer::AnimalTransferService;
pub use vet_advice::AnimalVetAdviceService;
pub use vet_patrol::VetPatrolReportService;
pub use weight::AnimalWeightService;

pub struct AnimalService;
