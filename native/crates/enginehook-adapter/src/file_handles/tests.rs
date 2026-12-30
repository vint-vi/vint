use std::ffi::c_void;

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::{Form, decode, lea_target, mov_edx, shape as rows_shape};
use super::*;

const ROWS: &str = include_str!("../../sites/file-handles.toml");
const LIST_RVA: usize = 0x78f6a10;
const BLOCK: usize = 0x10030;
const TAKE_RVA: usize = 0x15dbed3;
const GIVE_RVA: usize = 0x9df7c3;
/// The argument instructions as in the image: `(rva, bytes)`.
const TAKE_LEA: (usize, [u8; 7]) = (0x15dbec7, [0x48, 0x8d, 0x0d, 0x42, 0xab, 0x31, 0x06]);
const TAKE_SIZE: (usize, [u8; 5]) = (0x15dbece, [0xba, 0x30, 0x00, 0x01, 0x00]);
const GIVE_LEA: (usize, [u8; 7]) = (0x9df7b9, [0x48, 0x8d, 0x0d, 0x50, 0x72, 0xf1, 0x06]);

const EXPECTED: Shape = Shape { list: 0x7000_0000, size: BLOCK };

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_parse_and_name_the_list_and_the_block_size() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|entry| decode(entry).unwrap()).collect();
    assert!(rows_shape(&rows).is_ok());
    assert_eq!((rows[0].rva, rows[0].list_rva, rows[0].list_lea_rva), (TAKE_RVA, LIST_RVA, TAKE_LEA.0));
    assert_eq!(rows[0].form, Form::Take { size_rva: TAKE_SIZE.0, size: BLOCK });
    assert_eq!((rows[1].rva, rows[1].list_rva, rows[1].list_lea_rva), (GIVE_RVA, LIST_RVA, GIVE_LEA.0));
    assert_eq!(rows[1].form, Form::Give);
    assert_eq!(lea_target(TAKE_LEA.0, &TAKE_LEA.1), Some(LIST_RVA));
    assert_eq!(lea_target(GIVE_LEA.0, &GIVE_LEA.1), Some(LIST_RVA));
    assert_eq!(mov_edx(&TAKE_SIZE.1), Some(BLOCK));
}

#[test]
fn an_unknown_form_a_missing_field_or_another_instruction_is_refused() {
    let name = |table: &SiteTable, index: usize| decode(&table.sites[index]).err().map(|r| r.name());
    let mut t = table();
    t.sites[0].fields.insert("form".into(), Field::Str("call-redirect".into()));
    assert_eq!(name(&t, 0), Some("file-handle-block-site-row"));
    for key in ["list_rva", "list_lea_rva", "size_rva", "element_size"] {
        let mut t = table();
        t.sites[0].fields.remove(key);
        assert_eq!(name(&t, 0), Some("file-handle-block-site-row"), "{key}");
    }
    let mut t = table();
    t.sites[0].fields.insert("element_size".into(), Field::Int(0));
    assert_eq!(name(&t, 0), Some("file-handle-block-site-row"));
    let mut t = table();
    t.sites[1].bytes = vec![0xE9, 0xb8, 0x63, 0x4c, 0x04];
    assert!(decode(&t.sites[1]).is_err());
}

#[test]
fn two_takes_or_two_lists_are_refused() {
    let t = table();
    let take = || decode(&t.sites[0]).unwrap();
    assert_eq!(rows_shape(&[take(), take()]).unwrap_err().name(), "file-handle-block-site-row");
    assert_eq!(rows_shape(&[take()]).unwrap_err().name(), "file-handle-block-site-row");
    let mut give = decode(&t.sites[1]).unwrap();
    give.list_rva += 0x10;
    assert_eq!(rows_shape(&[take(), give]).unwrap_err().name(), "file-handle-block-site-row");
}

#[test]
fn a_block_is_writable_end_to_end_and_freed_by_the_close() {
    let block = take(EXPECTED, EXPECTED.list, BLOCK).expect("a block");
    assert!(!block.is_null());
    assert_eq!(block as usize % 16, 0);
    // SAFETY: `BLOCK` bytes of the allocation just made.
    unsafe {
        block.write(0xA5);
        block.add(BLOCK - 1).write(0x5A);
        assert_eq!((block.read(), block.add(BLOCK - 1).read()), (0xA5, 0x5A));
        give(EXPECTED, EXPECTED.list, block).expect("freed");
    }
}

/// More handles than the title's list of 16 ever held, all distinct, all
/// freed in another order.
#[test]
fn more_blocks_than_the_title_list_held_are_live_at_once() {
    let blocks: Vec<*mut u8> = (0..40).map(|_| take(EXPECTED, EXPECTED.list, BLOCK).expect("a block")).collect();
    let mut sorted: Vec<usize> = blocks.iter().map(|b| *b as usize).collect();
    sorted.sort_unstable();
    assert!(sorted.iter().zip(&sorted[1..]).all(|(low, high)| high - low >= BLOCK));
    for block in blocks.into_iter().rev() {
        // SAFETY: a block `take` returned, given once.
        unsafe { give(EXPECTED, EXPECTED.list, block) }.expect("freed");
    }
}

#[test]
fn another_list_or_size_is_refused_and_allocates_nothing() {
    assert_eq!(take(EXPECTED, EXPECTED.list + 0x10, BLOCK).unwrap_err().name(), "file-handle-block-unexpected-list");
    assert_eq!(take(EXPECTED, EXPECTED.list, BLOCK + 1).unwrap_err().name(), "file-handle-block-unexpected-size");
    assert_eq!(take(EXPECTED, EXPECTED.list, 0).unwrap_err().name(), "file-handle-block-unexpected-size");
}

#[test]
fn a_close_of_null_of_another_list_or_of_a_foreign_block_is_refused() {
    let block = take(EXPECTED, EXPECTED.list, BLOCK).expect("a block");
    // SAFETY: null and a wrong list are refused before any read.
    unsafe {
        assert_eq!(give(EXPECTED, EXPECTED.list, std::ptr::null_mut()).unwrap_err().name(), "file-handle-block-release-null");
        assert_eq!(give(EXPECTED, EXPECTED.list + 0x10, block).unwrap_err().name(), "file-handle-block-unexpected-list");
    }
    // Memory this seam did not hand out: readable, with no state word.
    let mut foreign = vec![0u64; 8];
    // SAFETY: the word in front of `foreign[2]` is readable and is not ours.
    let refusal = unsafe { give(EXPECTED, EXPECTED.list, foreign.as_mut_ptr().add(2).cast()) }.unwrap_err();
    assert_eq!(refusal.name(), "file-handle-block-release-unknown");
    // SAFETY: the block taken above, given once.
    unsafe { give(EXPECTED, EXPECTED.list, block) }.expect("freed");
}

struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0200_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let image = FakeImage { base, len };
        for row in &table.sites {
            image.put(row.rva.unwrap() as usize, &row.bytes);
        }
        image.put(TAKE_LEA.0, &TAKE_LEA.1);
        image.put(TAKE_SIZE.0, &TAKE_SIZE.1);
        image.put(GIVE_LEA.0, &GIVE_LEA.1);
        image
    }

    fn put(&self, rva: usize, bytes: &[u8]) {
        // SAFETY: inside the allocation.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.base + rva) as *mut u8, bytes.len()) };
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

/// Each case changes one verified instruction; nothing may be written.
#[test]
fn a_changed_call_list_or_size_instruction_refuses_and_patches_nothing() {
    let table = table();
    for at in [TAKE_RVA + 1, GIVE_RVA + 1, TAKE_LEA.0 + 3, GIVE_LEA.0 + 3, TAKE_SIZE.0 + 1, TAKE_SIZE.0] {
        let image = FakeImage::new(&table);
        // SAFETY: inside the allocation.
        unsafe { ((image.base + at) as *mut u8).write(0x77) };
        let before = image.bytes().to_vec();
        let refusal = install_table(&table, image.base, &table.image).unwrap_err();
        assert_eq!(refusal.name(), "file-handle-block-site-bytes", "{at:#x}");
        assert_eq!(image.bytes(), &before[..]);
    }
}

#[test]
fn a_missing_row_is_refused_before_any_write() {
    let mut table = table();
    let image = FakeImage::new(&table);
    table.sites.pop();
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &table.image).unwrap_err().name(), "file-handle-block-site-row");
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn another_image_refuses_before_reading_the_code() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &other).unwrap_err().name(), "file-handle-block-image-mismatch");
    assert_eq!(image.bytes(), &before[..]);
}

/// The whole install in one test: the expected request is process-global.
#[test]
fn install_redirects_both_calls_and_the_hooks_serve_the_installed_list() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image).expect("installed");
    let changed: Vec<usize> = (0..image.len).filter(|&i| image.bytes()[i] != before[i]).collect();
    assert!(changed.iter().all(|&i| (TAKE_RVA + 1..TAKE_RVA + 5).contains(&i) || (GIVE_RVA + 1..GIVE_RVA + 5).contains(&i)));
    assert!(changed.iter().any(|&i| i > TAKE_RVA) && changed.iter().any(|&i| i < TAKE_RVA));
    let list = image.base + LIST_RVA;
    let block = take_block(list, BLOCK);
    assert!(!block.is_null());
    assert_eq!(give_block(list, block), 0);
}
