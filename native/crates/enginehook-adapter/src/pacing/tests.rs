use std::ffi::c_void;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::install::{Form, decode, encode};
use super::*;

const ROWS: &str = include_str!("../../sites/pacing.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_parse_and_decode() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert_eq!(table.sites.len(), install::ROW_COUNT);
    let forms: Vec<Form> = table.sites.iter().map(|s| decode(s).unwrap().form).collect();
    // All three loads are `mov eax,[reg+0x210]`: destination eax.
    assert_eq!(forms.iter().filter(|f| **f == Form::CapLoad { reg: 0 }).count(), 3);
    assert_eq!(forms.iter().filter(|f| **f == Form::GuardSkip).count(), 1);
}

#[test]
fn every_load_becomes_the_ceiling() {
    let load = |reg, modrm| encode(Form::CapLoad { reg }, &[0x8B, modrm, 0x10, 2, 0, 0]);
    assert_eq!(load(0, 0x86), [0xB8, 0xE8, 0x03, 0, 0, 0x90]);
    // Another destination register keeps its own opcode: ecx = b9.
    assert_eq!(load(1, 0x8E)[0], 0xB9);
    let guard = [0x74, 0x12, 0xE8, 0xC7, 0xA1, 0xE0, 0x02];
    assert_eq!(encode(Form::GuardSkip, &guard), [0x90, 0x90, 0xE8, 0xC7, 0xA1, 0xE0, 0x02]);
}

#[test]
fn a_load_with_another_field_or_shape_is_refused() {
    let mut table = table();
    // Field +0x214 instead of +0x210.
    table.sites[0].bytes = vec![0x8B, 0x86, 0x14, 0x02, 0x00, 0x00];
    assert!(decode(&table.sites[0]).is_err());
}

struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0250_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe {
            VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE)
        } as usize;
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

    fn at(&self, rva: u64, len: usize) -> &[u8] {
        &self.bytes()[rva as usize..rva as usize + len]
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
    let last = table.sites.last().unwrap();
    // SAFETY: inside the allocation.
    unsafe { ((image.base + last.rva.unwrap() as usize + 3) as *mut u8).write(0x77) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image).unwrap_err();
    assert_eq!(refusal.name(), "frame-cap-site-bytes");
    assert_eq!(image.bytes(), &before[..]);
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
        "frame-cap-image-mismatch"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn install_writes_the_ceiling_into_each_site() {
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.base, &table.image).expect("installed");
    for row in &table.sites {
        let new = image.at(row.rva.unwrap(), row.bytes.len());
        match row.fields["form"].as_str().unwrap() {
            "cap-load" => assert_eq!(new, [0xB8, 0xE8, 0x03, 0, 0, 0x90], "{}", row.name),
            _ => assert_eq!(new, [0x90, 0x90, 0xE8, 0xC7, 0xA1, 0xE0, 0x02]),
        }
    }
}
