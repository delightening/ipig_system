#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| erp_backend::fuzzing::animal_import(data));
