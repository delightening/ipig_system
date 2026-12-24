#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| erp_backend::fuzzing::json_import(data));
