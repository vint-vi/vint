use std::ffi::c_void;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::install::{Form, NOP5, decode, shape};
use super::*;

const ROWS: &str = include_str!("../../sites/cpu-alloc-sites.toml");
const HEAP_SIZE: usize = 0x140_0000;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_engine_heap_shape_decodes_to_its_size() {
    assert_eq!(validate(0, HEAP_SIZE, 0x2040_3000, 0x181, 4), Ok(HEAP_SIZE));
}

#[test]
fn every_other_heap_shape_is_a_named_refusal() {
    let case = |addr, size, type_, flags, protect| {
        validate(addr, size, type_, flags, protect)
            .expect_err("a refusal")
            .name()
    };
    assert_eq!(case(0x1000, HEAP_SIZE, 0x2040_3000, 0x181, 4), "streaming-cpu-heap-address-hint");
    assert_eq!(case(0, HEAP_SIZE, 0x2000_3000, 0x181, 4), "streaming-cpu-heap-unexpected-type");
    assert_eq!(case(0, HEAP_SIZE, 0x2040_3000, 0x183, 4), "streaming-cpu-heap-unexpected-flags");
    // A console GPU/write-combine protect is not this CPU heap.
    assert_eq!(case(0, HEAP_SIZE, 0x2040_3000, 0x181, 0x2404), "streaming-cpu-heap-unexpected-protect");
    assert_eq!(case(0, 0, 0x2040_3000, 0x181, 4), "streaming-cpu-heap-zero-size");
}

#[test]
fn release_shape_is_checked() {
    assert!(validate_free(0, 0x8000).is_ok());
    assert_eq!(validate_free(4096, 0x8000).unwrap_err().name(), "streaming-cpu-heap-unexpected-free");
    assert_eq!(validate_free(0, 0x4000).unwrap_err().name(), "streaming-cpu-heap-unexpected-free");
}


/// The whole heap lifetime in one test: the book is process-global.
#[test]
fn the_heap_is_booked_once_writable_and_released_by_the_engine_free() {
    // A refused request books nothing.
    assert!(alloc(0, HEAP_SIZE, 0x2040_3000, 0x999, 4).is_err());
    assert_eq!(booked_bytes(), 0);

    let base = alloc(0, HEAP_SIZE, 0x2040_3000, 0x181, 4).expect("allocated") as usize;
    assert_ne!(base, 0);
    assert_eq!(base % crate::cpu_heaps::ARENA_ALIGNMENT, 0);
    // SAFETY: committed read-write memory of HEAP_SIZE bytes.
    unsafe {
        (base as *mut u8).write(0xA5);
        ((base + HEAP_SIZE - 1) as *mut u8).write(0x5A);
        assert_eq!(((base + HEAP_SIZE - 1) as *const u8).read(), 0x5A);
    }
    assert_eq!(booked_bytes(), HEAP_SIZE);
    // One allocation per process: a second request is refused.
    assert_eq!(
        alloc(0, HEAP_SIZE, 0x2040_3000, 0x181, 4).unwrap_err().name(),
        "streaming-cpu-heap-already-booked"
    );

    // A base the seam did not hand out is refused and survives.
    // SAFETY: a fresh allocation, released below.
    let foreign = unsafe {
        VirtualAlloc(std::ptr::null(), 0x10000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE)
    };
    assert!(!foreign.is_null());
    assert_eq!(
        release(foreign as usize, 0, 0x8000).unwrap_err().name(),
        "streaming-cpu-heap-unknown-base"
    );
    // SAFETY: the allocation made above.
    assert_ne!(unsafe { VirtualFree(foreign, 0, MEM_RELEASE) }, 0);

    assert_eq!(heap_free(base, 0, 0x8000), 1);
    assert_eq!(booked_bytes(), 0);
    assert_eq!(release(base, 0, 0x8000).unwrap_err().name(), "streaming-cpu-heap-unknown-base");
}

#[test]
fn the_rows_decode_to_one_of_each_form() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert!(table.image.is_known());
    let rows: Vec<_> = table.sites.iter().map(|entry| decode(entry).expect("decodes")).collect();
    assert!(shape(&rows).is_ok());
    let rva = |form| rows.iter().find(|row| row.form == form).unwrap().rva;
    assert_eq!(rva(Form::HeapAlloc), 0x5ba6c30);
    assert_eq!(rva(Form::HeapFree), 0x28b7ace);
    assert_eq!(rva(Form::PagesSkip), 0x1d488bf);
    assert_eq!(rva(Form::ScratchAlloc), 0x374f3b4);
    assert_eq!(rva(Form::ScratchFree), 0x1eb9ffb);
    assert_eq!(rva(Form::FxdbAlloc), 0x5cac859);
    assert_eq!(rva(Form::FxdbFree), 0x5cac8dc);
    assert_eq!(rva(Form::ArenaAlloc), 0x1962d61);
    assert_eq!(rva(Form::ArenaFree), 0x186cd84);
    let audio_rvas = |form| {
        let mut all: Vec<_> = rows.iter().filter(|row| row.form == form).map(|row| row.rva).collect();
        all.sort_unstable();
        all
    };
    assert_eq!(audio_rvas(Form::AudioAlloc), [0x1d6e64f, 0x1d6e67a]);
    assert_eq!(audio_rvas(Form::AudioFree), [0x3e1a8c8, 0x3e1a8de]);
    for entry in &table.sites {
        assert_eq!(entry.blake3, blake3::hash(&entry.bytes).to_hex().to_string(), "{}", entry.name);
        assert!(!entry.fields.contains_key("lever"));
    }
    // Missing a row is a shape refusal.
    assert_eq!(shape(&rows[..rows.len() - 1]).unwrap_err().name(), "cpu-alloc-sites-site-row");
}

#[test]
fn a_row_on_the_wrong_seam_or_form_is_refused() {
    let bad = ROWS.replace("form = \"call-skip\"", "form = \"call-redirect\"");
    let table = SiteTable::parse(&bad).expect("parses");
    let refused = table.sites.iter().filter(|entry| decode(entry).is_err()).count();
    assert_eq!(refused, 1);
}

#[test]
fn scratch_heap_shape_and_refusals() {
    use super::scratch::{alloc, booked_bytes, release, scratch_free, validate};
    assert_eq!(validate(0x3840_0000, 1), Ok(0x3840_0000));
    assert_eq!(validate(0x3840_0000, 3).unwrap_err().name(), "streaming-scratch-heap-unexpected-kind");
    assert_eq!(validate(0, 1).unwrap_err().name(), "streaming-scratch-heap-zero-size");
    let size = 0x40_0000;
    let base = alloc(size, 1).expect("committed") as usize;
    assert_eq!(base % 0x20_0000, 0);
    assert_eq!(booked_bytes(), size);
    assert_eq!(alloc(size, 1).unwrap_err().name(), "streaming-scratch-heap-already-booked");
    // SAFETY: first and last byte of the committed block.
    unsafe {
        (base as *mut u8).write(1);
        ((base + size - 1) as *mut u8).write(2);
    }
    assert_eq!(release(base + 16).unwrap_err().name(), "streaming-scratch-heap-unknown-base");
    assert!(release(0).is_ok(), "null is the engine's own no-op");
    scratch_free(base);
    assert_eq!(booked_bytes(), 0);
    assert_eq!(release(base).unwrap_err().name(), "streaming-scratch-heap-unknown-base");
}

#[test]
fn audio_blocks_shape_refusals_and_lifetime() {
    use super::audio::{alloc, audio_free, booked_bytes, release, validate};
    let size = 0xD0_0000;
    assert_eq!(validate(0, size, 0x2040_3000, 0x181, 4), Ok(size));
    let case = |addr, size, type_, flags, protect| {
        validate(addr, size, type_, flags, protect).expect_err("a refusal").name()
    };
    assert_eq!(case(0x1000, size, 0x2040_3000, 0x181, 4), "audio-cpu-buffers-address-hint");
    assert_eq!(case(0, size, 0x2040_4000, 0x181, 4), "audio-cpu-buffers-unexpected-type");
    assert_eq!(case(0, size, 0x2040_3000, 0x21, 4), "audio-cpu-buffers-unexpected-flags");
    assert_eq!(case(0, size, 0x2040_3000, 0x181, 0x2404), "audio-cpu-buffers-unexpected-protect");
    assert_eq!(case(0, 0, 0x2040_3000, 0x181, 4), "audio-cpu-buffers-zero-size");
    assert_eq!(release(0, 4096, 0x8000).unwrap_err().name(), "audio-cpu-buffers-unexpected-free");
    assert_eq!(release(0, 0, 0x4000).unwrap_err().name(), "audio-cpu-buffers-unexpected-free");
    assert_eq!(release(0, 0, 0x8000).unwrap_err().name(), "audio-cpu-buffers-unknown-base");

    // A refused request books nothing.
    assert!(alloc(0, size, 0x2040_3000, 0x999, 4).is_err());
    assert_eq!(booked_bytes(), 0);
    let first = alloc(0, size, 0x2040_3000, 0x181, 4).expect("first") as usize;
    let second = alloc(0, 0x10_0000, 0x2040_3000, 0x181, 4).expect("second") as usize;
    assert_eq!(booked_bytes(), size + 0x10_0000);
    // SAFETY: first and last byte of the committed blocks.
    unsafe {
        (first as *mut u8).write(1);
        ((first + size - 1) as *mut u8).write(2);
        (second as *mut u8).write(3);
    }
    assert_eq!(
        alloc(0, size, 0x2040_3000, 0x181, 4).unwrap_err().name(),
        "audio-cpu-buffers-too-many"
    );
    assert_eq!(release(first + 16, 0, 0x8000).unwrap_err().name(), "audio-cpu-buffers-unknown-base");
    assert_eq!(booked_bytes(), size + 0x10_0000, "a refused release forgets nothing");
    // The engine frees the second, then the first.
    assert_eq!(audio_free(second, 0, 0x8000), 1);
    assert_eq!(audio_free(first, 0, 0x8000), 1);
    assert_eq!(booked_bytes(), 0);
    assert_eq!(release(first, 0, 0x8000).unwrap_err().name(), "audio-cpu-buffers-unknown-base");
}

#[test]
fn fxdb_buffer_shape_and_refusals() {
    use super::fxdb::{alloc, booked_bytes, fxdb_free, release};
    assert_eq!(alloc(0x1000, 1).unwrap_err().name(), "fxdb-file-buffer-unexpected-class");
    assert_eq!(alloc(0, 0).unwrap_err().name(), "fxdb-file-buffer-zero-size");
    let size = 0x12345;
    let a = alloc(size, 0).expect("committed") as usize;
    let b = alloc(size * 2, 0).expect("a second load in flight") as usize;
    assert_eq!(booked_bytes(), size * 3);
    // SAFETY: first and last byte of the committed buffer.
    unsafe {
        (a as *mut u8).write(1);
        ((a + size - 1) as *mut u8).write(2);
    }
    assert_eq!(release(a + 16, size, 0).unwrap_err().name(), "fxdb-file-buffer-unknown-base");
    assert_eq!(release(a, size + 1, 0).unwrap_err().name(), "fxdb-file-buffer-size-mismatch");
    assert_eq!(release(a, size, 1).unwrap_err().name(), "fxdb-file-buffer-unexpected-class");
    assert_eq!(booked_bytes(), size * 3, "a refused release forgets nothing");
    fxdb_free(a, size, 0);
    assert_eq!(release(a, size, 0).unwrap_err().name(), "fxdb-file-buffer-unknown-base");
    fxdb_free(b, size * 2, 0);
    assert_eq!(booked_bytes(), 0);
}

#[test]
fn arena_buffers_follow_the_engine_book_and_refuse_the_rest() {
    use super::arena_buffer::{alloc, arena_free, booked_bytes, release};
    // Only the low byte of the class register is the class.
    let size = 0x2_1234;
    let a = alloc(size, 0xDEAD_BE01).expect("class 1") as usize;
    let b = alloc(16, 0).expect("class 0") as usize;
    assert_eq!((a % 0x1_0000, b % 0x1_0000), (0, 0));
    assert_eq!(booked_bytes(), size + 16);
    // SAFETY: first and last byte of the committed block.
    unsafe {
        (a as *mut u8).write(1);
        ((a + size - 1) as *mut u8).write(2);
    }
    assert_eq!(alloc(16, 2).unwrap_err().name(), "arena-cpu-buffer-unexpected-class");
    assert_eq!(release(a + 16, size, 1).unwrap_err().name(), "arena-cpu-buffer-unknown-base");
    assert_eq!(release(a, size + 1, 1).unwrap_err().name(), "arena-cpu-buffer-shape-mismatch");
    assert_eq!(release(a, size, 0).unwrap_err().name(), "arena-cpu-buffer-shape-mismatch");
    assert_eq!(booked_bytes(), size + 16, "a refused release forgets nothing");
    // An empty request still gets an address of its own, given back like any.
    let empty = alloc(0, 0).expect("empty") as usize;
    assert!(empty != 0 && empty != b);
    arena_free(empty, 0, 0);
    arena_free(a, size, 0xFFFF_FF01);
    arena_free(b, 16, 0);
    assert_eq!(booked_bytes(), 0);
    assert_eq!(release(a, size, 1).unwrap_err().name(), "arena-cpu-buffer-unknown-base");
}

/// A committed buffer standing in for the loaded image, with the rows'
/// bytes written at their RVAs.
struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x05ed_0000;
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
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn a_byte_mismatch_or_another_image_refuses_and_patches_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &other).unwrap_err().name(),
        "cpu-alloc-sites-image-mismatch"
    );
    let last = table.sites.last().unwrap();
    // SAFETY: inside the allocation.
    unsafe { ((image.base + last.rva.unwrap() as usize + 3) as *mut u8).write(0x77) };
    let before_mismatch = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &table.image).unwrap_err().name(),
        "cpu-alloc-sites-site-bytes"
    );
    assert_eq!(image.bytes(), &before_mismatch[..], "no site was patched");
    assert_ne!(before, before_mismatch);
}

#[test]
fn install_patches_every_site_and_leaves_the_rest() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image).expect("installed");
    let after = image.bytes();
    let mut touched = 0;
    for row in &table.sites {
        let rva = row.rva.unwrap() as usize;
        let new = &after[rva..rva + row.bytes.len()];
        assert_ne!(new, &row.bytes[..], "{} was patched", row.name);
        match row.fields["form"].as_str().unwrap() {
            "call-skip" => assert_eq!(new, NOP5, "{} is skipped", row.name),
            form => {
                assert_eq!(new[0], 0xE8, "{} is a call", row.name);
                if form == "indirect-call-redirect" {
                    assert_eq!(new[5], 0x90);
                }
            }
        }
        touched += row.bytes.len();
    }
    let changed = before.iter().zip(after).filter(|(a, b)| a != b).count();
    assert!(changed <= touched, "only the rows' windows changed");
}
