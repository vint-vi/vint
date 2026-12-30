use std::ffi::c_void;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::{call_target, decode};
use super::*;

const ROWS: &str = include_str!("../../sites/loading-screens.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the row parses")
}

const RVAS: [usize; 4] = [0x1d5d188, 0x1d675c7, 0x2257209, 0x11f78a];

#[test]
fn the_rows_parse_and_reach_the_one_setter() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert_eq!(table.sites.len(), install::CALLERS);
    for (entry, rva) in table.sites.iter().zip(RVAS) {
        let row = decode(entry).unwrap();
        assert_eq!((row.rva, row.setter_rva), (rva, 0x22572d0));
        assert_eq!(call_target(row.rva, row.bytes), Some(0x22572d0));
    }
}

#[test]
fn a_call_to_another_function_is_refused() {
    let mut table = table();
    table.sites[0].bytes = vec![0xE8, 0x44, 0xA1, 0x4F, 0x00];
    assert!(decode(&table.sites[0]).is_err());
    let mut table = self::table();
    table.sites[0].bytes = vec![0xE9, 0x43, 0xA1, 0x4F, 0x00];
    assert!(decode(&table.sites[0]).is_err());
}

#[test]
fn a_missing_caller_is_refused_before_any_write() {
    let mut table = table();
    table.sites.pop();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image).unwrap_err();
    assert_eq!(refusal.name(), "loading-screens-site-row");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn only_context_none_is_inactive() {
    assert!(!active(0));
    for context in 1..=10 {
        assert!(active(context));
    }
}

struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0250_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len()) };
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
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation.
    unsafe { ((image.base + RVAS[3] + 2) as *mut u8).write(0x77) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image).unwrap_err();
    assert_eq!(refusal.name(), "loading-screens-site-bytes");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn another_image_refuses_before_reading_the_code() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &other).unwrap_err().name(), "loading-screens-image-mismatch");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn install_redirects_every_call_to_the_hook() {
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.base, &table.image).expect("installed");
    for (entry, rva) in table.sites.iter().zip(RVAS) {
        let new = &image.bytes()[rva..rva + 5];
        assert_eq!(new[0], 0xE8);
        assert_ne!(new, &entry.bytes[..]);
    }
}
