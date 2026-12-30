use std::ffi::c_void;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::{decode, lea_target};
use super::*;

const ROWS: &str = include_str!("../../sites/job-workers.toml");
const ROW_RVA: usize = 0x6188d40;
const READER_RVA: usize = 0x221ee85;
/// The title's reader as in the image: `lea rdx, [rip+0x3f69eb4]`.
const READER: [u8; 7] = [0x48, 0x8d, 0x15, 0xb4, 0x9e, 0xf6, 0x03];

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the row parses")
}

#[test]
fn the_clamp_keeps_two_processors_free_between_title_count_and_maximum() {
    assert_eq!(worker_count(16, 5, 8), 8);
    assert_eq!(worker_count(10, 5, 8), 8);
    assert_eq!(worker_count(9, 5, 8), 7);
    assert_eq!(worker_count(8, 5, 8), 6);
    assert_eq!(worker_count(7, 5, 8), 5);
    assert_eq!(worker_count(4, 5, 8), 5);
    assert_eq!(worker_count(1, 5, 8), 5);
    assert_eq!(worker_count(0, 5, 8), 5);
    assert_eq!(worker_count(usize::MAX, 5, 8), 8);
}

#[test]
fn the_row_parses_and_names_its_reader() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert_eq!(table.sites.len(), 1);
    let row = decode(&table.sites[0]).unwrap();
    assert_eq!((row.rva, row.reader_rva, row.workers_offset), (ROW_RVA, READER_RVA, 4));
    assert_eq!((row.title_workers, row.max_workers), (5, 8));
    assert_eq!(lea_target(READER_RVA, &READER), Some(ROW_RVA));
}

#[test]
fn a_maximum_below_the_title_count_is_refused() {
    let mut table = table();
    table.sites[0].fields.insert("max_workers".into(), enginehook_seam::sitetable::Field::Int(4));
    assert_eq!(decode(&table.sites[0]).err().map(|r| r.name()), Some("queue1-workers-row"));
}

struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0620_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let row = &table.sites[0];
        // SAFETY: both spans are inside the allocation.
        unsafe {
            std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), (base + ROW_RVA) as *mut u8, row.bytes.len());
            std::ptr::copy_nonoverlapping(READER.as_ptr(), (base + READER_RVA) as *mut u8, READER.len());
        }
        FakeImage { base, len }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts(self.base as *const u8, self.len) }
    }

    fn workers(&self) -> u32 {
        let at = ROW_RVA + 4;
        u32::from_le_bytes(self.bytes()[at..at + 4].try_into().unwrap())
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

/// A host with no processors to spare keeps the title's own 5 workers: the
/// installer verifies the row and writes nothing.
#[test]
fn a_small_host_keeps_the_title_count_and_writes_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image, 6).expect("installed");
    assert_eq!(image.workers(), 5);
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn install_writes_the_host_count_up_to_the_maximum_and_nothing_else() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image, 16).expect("installed");
    assert_eq!(image.workers(), 8);
    let changed: Vec<usize> = (0..image.len).filter(|&i| image.bytes()[i] != before[i]).collect();
    assert_eq!(changed, vec![ROW_RVA + 4]);
}

#[test]
fn a_row_byte_mismatch_refuses_and_writes_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation.
    unsafe { ((image.base + ROW_RVA + 4) as *mut u8).write(6) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image, 16).unwrap_err();
    assert_eq!(refusal.name(), "queue1-workers-row-bytes");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn a_reader_that_does_not_reach_the_row_refuses() {
    let table = table();
    let image = FakeImage::new(&table);
    // SAFETY: inside the allocation.
    unsafe { ((image.base + READER_RVA + 3) as *mut u8).write(0xb5) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image, 16).unwrap_err();
    assert_eq!(refusal.name(), "queue1-workers-row-bytes");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn another_image_refuses_before_reading_the_row() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let refusal = install_table(&table, image.base, &other, 16).unwrap_err();
    assert_eq!(refusal.name(), "queue1-workers-row-image-mismatch");
    assert_eq!(image.workers(), 5);
}
