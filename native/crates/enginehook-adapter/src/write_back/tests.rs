use std::ffi::c_void;

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::decode;
use super::*;

const ROWS: &str = include_str!("../../sites/write-back.toml");
const RVA: usize = 0x4e4b670;
/// `clwb byte ptr [rcx]`, the instruction the loader rewrites at its first
/// fault on a processor without it.
const CLWB: [u8; 4] = [0x66, 0x0f, 0xae, 0x31];

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the row parses")
}

struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = RVA + 0x1000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let row = &table.sites[0];
        // SAFETY: the span is inside the allocation.
        unsafe { std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), (base + RVA) as *mut u8, row.bytes.len()) };
        FakeImage { base, len }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts(self.base as *const u8, self.len) }
    }

    fn function(&self) -> &[u8] {
        &self.bytes()[RVA..RVA + 30]
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn the_row_is_the_whole_loop_and_names_the_instruction_after_the_range_end() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert_eq!(table.sites.len(), 1);
    let row = decode(&table.sites[0]).unwrap();
    assert_eq!((row.rva, row.bytes.len(), row.ret_offset, row.ret_len), (RVA, 30, 5, 4));
    // `lea rax, [rdx+rcx-1]` stays in front; `and rcx, -40h` is the one replaced.
    assert_eq!(&row.bytes[..5], [0x48, 0x8d, 0x44, 0x0a, 0xff]);
    assert_eq!(row.old(), [0x48, 0x83, 0xe1, 0xc0]);
    // The loop's write-back instruction lies behind the new `ret`, apart from it.
    let clwb = row.bytes.windows(4).position(|w| w == CLWB).unwrap();
    assert!(clwb >= row.ret_offset + row.ret_len);
    assert_eq!(early_return(4), [0xc3, 0xcc, 0xcc, 0xcc]);
    assert_eq!(early_return(1), [0xc3]);
}

#[test]
fn install_writes_the_one_instruction_and_nothing_else() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image, true).expect("installed");
    let changed: Vec<usize> = (0..image.len).filter(|&i| image.bytes()[i] != before[i]).collect();
    assert_eq!(changed, vec![RVA + 5, RVA + 6, RVA + 7, RVA + 8]);
    assert_eq!(&image.function()[5..9], [0xc3, 0xcc, 0xcc, 0xcc]);
    // What the loader would rewrite on a processor without the instruction is as it was.
    assert_eq!(&image.function()[0x10..0x14], CLWB);
}

#[test]
fn the_switch_held_off_compares_the_row_and_writes_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image, false).expect("compared");
    assert_eq!(image.bytes(), &before[..]);
    // SAFETY: inside the allocation.
    unsafe { ((image.base + RVA + 0x10) as *mut u8).write(0x90) };
    assert_eq!(install_table(&table, image.base, &table.image, false).unwrap_err().name(), "cache-write-back-site-bytes");
}

#[test]
fn a_loop_whose_bytes_differ_anywhere_is_refused_and_nothing_is_written() {
    let table = table();
    // The loader's own rewrite of the `clwb` (four `nop`) and a changed first instruction.
    for (at, byte) in [(0x10, 0x90), (0x00, 0x49), (0x1d, 0xcc)] {
        let image = FakeImage::new(&table);
        // SAFETY: inside the allocation.
        unsafe { ((image.base + RVA + at) as *mut u8).write(byte) };
        let before = image.bytes().to_vec();
        let refusal = install_table(&table, image.base, &table.image, true).unwrap_err();
        assert_eq!(refusal.name(), "cache-write-back-site-bytes");
        assert_eq!(image.bytes(), &before[..]);
    }
}

#[test]
fn a_row_that_is_not_this_form_or_does_not_end_in_a_return_is_refused() {
    let refused = |change: &dyn Fn(&mut SiteTable)| {
        let mut table = table();
        change(&mut table);
        decode(&table.sites[0]).err().map(|r| r.name())
    };
    assert_eq!(refused(&|t| drop(t.sites[0].fields.insert("form".into(), Field::Str("other".into())))), Some("cache-write-back-site-row"));
    assert_eq!(refused(&|t| drop(t.sites[0].fields.insert("ret_len".into(), Field::Int(0)))), Some("cache-write-back-site-row"));
    // The new `ret` may not stand in the function's own last byte or past it.
    assert_eq!(refused(&|t| drop(t.sites[0].fields.insert("ret_offset".into(), Field::Int(26)))), Some("cache-write-back-site-row"));
    assert_eq!(refused(&|t| drop(t.sites[0].fields.insert("ret_offset".into(), Field::Int(-1)))), Some("cache-write-back-site-row"));
    assert_eq!(refused(&|t| drop(t.sites[0].fields.remove("ret_offset"))), Some("cache-write-back-site-row"));
}

#[test]
fn another_image_refuses_before_reading_the_loop() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &other, true).unwrap_err();
    assert_eq!(refusal.name(), "cache-write-back-image-mismatch");
    assert_eq!(image.bytes(), &before[..]);
}
