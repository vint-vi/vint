//! The installer against a fake image in plain memory.

use std::ffi::c_void;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::install::install_table;

const ROWS: &str = include_str!("../../sites/root-srv.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0560_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe {
            VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE)
        } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe {
                std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len())
            };
        }
        FakeImage { base, len }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts(self.base as *const u8, self.len) }
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn a_byte_mismatch_refuses_and_patches_nothing() {
    let table = table();
    for victim in [
        "load_call_33f1d",
        "load_call_325a359",
        "node_call_555e5a7",
        "callee_store_4f80286",
        "callee_store_248ffb8",
    ] {
        let image = FakeImage::new(&table);
        let row = table.entry(victim).unwrap();
        // SAFETY: inside the allocation.
        unsafe { ((image.base + row.rva.unwrap() as usize + 1) as *mut u8).write(0x77) };
        let before = image.bytes().to_vec();
        let refusal = install_table(&table, image.base, &table.image).unwrap_err();
        assert_eq!(refusal.name(), "root-srv-site-bytes", "{victim}");
        assert_eq!(image.bytes(), &before[..], "{victim}: nothing patched");
    }
}

#[test]
fn another_image_refuses_before_reading_the_code() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &other).unwrap_err().name(),
        "root-srv-image-mismatch"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn a_table_missing_a_row_refuses_whole() {
    let mut table = table();
    table.sites.pop();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &table.image).unwrap_err().name(),
        "root-srv-site-row"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn a_table_without_the_compute_producer_row_refuses_whole() {
    for missing in ["load_call_325a359", "callee_store_248ffb8"] {
        let mut table = table();
        table.sites.retain(|row| row.name != missing);
        let image = FakeImage::new(&table);
        let before = image.bytes().to_vec();
        assert_eq!(
            install_table(&table, image.base, &table.image).unwrap_err().name(),
            "root-srv-site-row",
            "{missing}"
        );
        assert_eq!(image.bytes(), &before[..], "{missing}: nothing patched");
    }
}

#[test]
fn install_rewrites_only_the_disp_bytes_and_the_node_call() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image).expect("installed");
    let after = image.bytes();
    let mut disps = 0;
    for row in &table.sites {
        let rva = row.rva.unwrap() as usize;
        let new = &after[rva..rva + row.bytes.len()];
        match row.fields.get("form").and_then(|f| f.as_str()).unwrap() {
            "load-disp" => {
                let at = row.fields.get("load_len").and_then(|f| f.as_int()).unwrap() as usize - 1;
                let mut want = row.bytes.clone();
                want[at] = 0x38;
                assert_eq!(new, &want[..], "{}", row.name);
                disps += 1;
            }
            "node-forward" => {
                assert_eq!(new[0], 0xE8);
                assert_ne!(new, &row.bytes[..]);
                let callee = row.fields.get("callee_rva").and_then(|f| f.as_int()).unwrap() as usize;
                assert_eq!(
                    super::hooks::CALLEE.load(std::sync::atomic::Ordering::Acquire),
                    image.base + callee,
                    "the setter is recorded before the call is redirected"
                );
            }
            _ => assert_eq!(new, &row.bytes[..], "{} is not patched", row.name),
        }
    }
    assert_eq!(disps, 13);
    let changed = before.iter().zip(after).filter(|(a, b)| a != b).count();
    assert!(changed <= 13 + 5, "only the disp bytes and the call changed ({changed})");
}
