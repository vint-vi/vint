use std::path::PathBuf;

use super::super::ffx::{LOADER_DLL, Sdk, UPSCALER_DLL};
use super::super::model::file_blake3;
use super::*;

fn vendored() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../vendor/fidelityfx-sdk-2.4.0/Kits/FidelityFX/signedbin")
}

/// A PE header with one section: `0x40` bytes at RVA `0x1000`, file `0x200`.
fn small_file(code: &[u8]) -> Vec<u8> {
    let mut file = vec![0u8; 0x240];
    let mut put = |at: usize, value: u32| file[at..at + 4].copy_from_slice(&value.to_le_bytes());
    put(0x3C, 0x40);
    put(0x40 + 6, 1);
    put(0x40 + 20, 0);
    put(0x58 + 12, 0x1000);
    put(0x58 + 16, 0x40);
    put(0x58 + 20, 0x200);
    file[0x200..0x200 + code.len()].copy_from_slice(code);
    file
}

#[test]
fn the_shipped_files_are_the_known_ones_and_load_unchanged() {
    assert_eq!(file_blake3(&vendored().join(LOADER_DLL)).as_deref(), Some(SHIPPED_LOADER));
    assert!(build_of(&file_blake3(&vendored().join(UPSCALER_DLL)).expect("the file")).is_some());
    let sdk = Sdk::load(&vendored()).expect("the vendored DLLs load");
    assert_eq!(sdk.origin, Origin::Shipped);
}

#[test]
fn a_jump_written_over_an_entry_is_seen() {
    let code: Vec<u8> = (1..=0x20).collect();
    let file = small_file(&code);
    // The module as it stands in memory: the section at its address.
    let mut memory = vec![0u8; 0x1040];
    memory[0x1000..0x1020].copy_from_slice(&code);
    let base = memory.as_mut_ptr() as usize;
    let module = |entry: usize| Loaded { base, file: &file, blake3: "", entries: [base + 0x1000, entry, base + 0x1000, base + 0x1000] };
    // SAFETY: `memory` holds the section the header names.
    unsafe {
        assert!(!taken_over(&module(base + 0x1008)));
        assert!(taken_over(&module(base.wrapping_sub(0x10))), "an entry before the module");
        assert!(taken_over(&module(base + 0x9000)), "an entry past it");
        (base as *mut u8).add(0x1008).write(0xE9);
        assert!(taken_over(&module(base + 0x1008)), "a jump in its place");
    }
}

#[test]
fn another_file_is_the_users_own() {
    let shipped = super::super::model::BUILDS[0].blake3;
    let module = |blake3| Loaded { base: 0, file: &[], blake3, entries: [0; 4] };
    let other = "0".repeat(64);
    // SAFETY: refused by the hash before anything is read.
    unsafe {
        assert_eq!(of(&module(&other), &module(shipped)), Origin::OtherFiles);
        assert_eq!(of(&module(SHIPPED_LOADER), &module(&other)), Origin::OtherFiles);
    }
    assert!(Origin::OtherFiles.is_own() && Origin::TakenOver.is_own() && !Origin::Shipped.is_own());
}
