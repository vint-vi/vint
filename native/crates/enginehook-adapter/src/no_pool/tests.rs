use std::ffi::c_void;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::*;

const ROWS: &str = include_str!("../../sites/page-pool.toml");
const SEAMS: [&str; 4] = [SEAM_POOL, SEAM_ROUTE, SEAM_BUDGET, SEAM_ARENA];

/// The title image the rows were read from.
const IMAGE_PATH: &str = "../../../game/title/game_scarlett_master.exe";

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn rows(table: &SiteTable) -> Vec<&enginehook_seam::sitetable::SiteEntry> {
    SEAMS.iter().flat_map(|seam| table.by_seam(seam)).collect()
}

#[test]
fn the_rows_parse_and_every_digest_matches_its_bytes() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows = rows(&table);
    assert_eq!(rows.len(), install::ROW_COUNT);
    assert_eq!(
        table.sites.len(),
        install::ROW_COUNT,
        "no row outside the three seams"
    );
    for row in &rows {
        assert_eq!(
            row.blake3,
            blake3::hash(&row.bytes).to_hex().to_string(),
            "{}",
            row.name
        );
        assert!(!row.fields.contains_key("lever"));
    }
    assert!(table.image.is_known());
}

#[test]
fn the_rows_are_the_bytes_of_the_image_when_it_is_present() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(IMAGE_PATH);
    let Ok(image) = std::fs::read(&path) else {
        eprintln!("image not present, row/image comparison skipped");
        return;
    };
    let pe = u32::from_le_bytes(image[0x3c..0x40].try_into().unwrap()) as usize;
    let sections = u16::from_le_bytes(image[pe + 6..pe + 8].try_into().unwrap()) as usize;
    let optional = u16::from_le_bytes(image[pe + 20..pe + 22].try_into().unwrap()) as usize;
    let first = pe + 24 + optional;
    let word = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap()) as usize;
    let file_offset = |rva: usize| {
        (0..sections).find_map(|i| {
            let s = first + 40 * i;
            let (size, va, raw, ptr) = (word(s + 8), word(s + 12), word(s + 16), word(s + 20));
            (va <= rva && rva < va + size.max(raw)).then(|| ptr + rva - va)
        })
    };
    let table = table();
    for row in rows(&table) {
        let at = file_offset(row.rva.unwrap() as usize).expect("rva in a section");
        assert_eq!(
            &image[at..at + row.bytes.len()],
            &row.bytes[..],
            "{}",
            row.name
        );
    }
}

#[test]
fn the_forms_are_one_boot_skip_one_thunk_two_getters_two_tripwires() {
    let table = table();
    let rows = rows(&table);
    let forms = |form: &str| {
        rows.iter()
            .filter(|row| row.fields["form"].as_str() == Some(form))
            .count()
    };
    assert_eq!(forms("never-taken"), 1);
    assert_eq!(forms("answer-zero"), 1);
    assert_eq!(forms("getter-redirect"), 2);
    assert_eq!(forms("entry-tripwire"), 3);
}

#[test]
fn the_budget_is_published_or_refused_by_name() {
    assert_eq!(
        published_budget(0).unwrap_err().name(),
        "budget-unavailable"
    );
    assert_eq!(published_budget(8 << 30), Ok(8 << 30));
    // Usage is only valid once the budget is: no default for either.
    assert_eq!(
        published_used(0, 123).unwrap_err().name(),
        "budget-unavailable"
    );
    let used = |value, clamped| Ok(super::Used { value, clamped });
    assert_eq!(published_used(8 << 30, 0), used(0, false));
    assert_eq!(published_used(8 << 30, 3 << 30), used(3 << 30, false));
    assert_eq!(published_used(8 << 30, 8 << 30), used(8 << 30, false));
    // Over-subscription never wraps the engine's `size - used`.
    assert_eq!(published_used(8 << 30, 9 << 30), used(8 << 30, true));
}

/// What the engine's pool term (`size - used`, unsigned) sees from the gauge
/// the backend publishes: the OS budget less the margin against the process's
/// whole local usage; at or over it the engine's headroom is 0 (no admission),
/// never a wrapped huge number.
#[test]
fn the_engine_sees_no_headroom_once_the_process_reaches_its_budget() {
    use enginehook_core::budget::{Gauge, engine_budget};
    const GIB: u64 = 1 << 30;
    let headroom = |g: &Gauge| {
        let size = published_budget(g.budget()).unwrap();
        size - published_used(g.budget(), g.used()).unwrap().value
    };
    let g = Gauge::new();
    let os = 22 * GIB + GIB / 2;
    g.publish_query(os, 12 * GIB, 10 * GIB);
    assert_eq!(headroom(&g), engine_budget(os) - 12 * GIB);
    // The allocator grows by 9 GiB between two OS readings: the estimate
    // passes the engine budget and the headroom closes.
    g.publish_heap(19 * GIB);
    assert_eq!(g.used(), 21 * GIB);
    assert!(g.used() > g.budget());
    assert_eq!(headroom(&g), 0);
    let seen = published_used(g.budget(), g.used()).unwrap();
    assert!(seen.clamped);
    assert_eq!(seen.value, g.budget(), "used() answers size(): size - used = 0");
    // The OS usage alone (heaps the allocator does not own) closes it too.
    g.publish_query(os, os, 10 * GIB);
    assert_eq!(headroom(&g), 0);
}

#[test]
fn the_getters_answer_the_published_gauge() {
    // A gauge of its own: other tests write the process's one meanwhile.
    let gauge = Gauge::new();
    gauge.publish(10 << 30, 2 << 30);
    assert_eq!(size_of_gauge(&gauge), 10 << 30);
    assert_eq!(used_of_gauge(&gauge), 2 << 30);
    gauge.publish(6 << 30, 0);
    assert_eq!(size_of_gauge(&gauge), 6 << 30);
    assert_eq!(used_of_gauge(&gauge), 0);
}

#[test]
fn every_tripwire_has_its_own_refusal_and_seam() {
    assert_eq!(TRIPWIRES[0], (SEAM_POOL, POOL_INIT_REACHED));
    assert_eq!(TRIPWIRES[1].1.name(), "page-in-enqueue-reached");
    assert_eq!(TRIPWIRES.len(), 3, "the texture create is not a tripwire (texture.toml)");
    assert_eq!(POOL_INIT_REACHED.name(), "page-pool-reached");
    let table = table();
    for row in rows(&table)
        .iter()
        .filter(|row| row.fields["form"].as_str() == Some("entry-tripwire"))
    {
        let index = row.fields["tripwire"].as_int().unwrap() as usize;
        assert_eq!(row.seam, TRIPWIRES[index].0, "{}", row.name);
    }
}

#[test]
fn the_patch_images_are_what_the_contract_says() {
    // D1: same length as the `jnz rel32`, and a no-op of that length.
    assert_eq!(install::NOP6.len(), 6);
    // `nop word/dword` multi-byte NOP: 66 0f 1f 44 00 00.
    assert_eq!(install::NOP6, [0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00]);
    // D2: xor eax,eax; ret (+ traps up to the thunk's five bytes).
    assert_eq!(install::ANSWER_ZERO, [0x31, 0xC0, 0xC3, 0xCC, 0xCC]);
}

/// A committed buffer standing in for the loaded image, with the rows' bytes
/// written at their RVAs (and the 0xCC padding the image has after the
/// getters and the thunk).
struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0250_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                len,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        } as usize;
        assert_ne!(base, 0);
        for row in rows(table) {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe {
                std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len());
                std::ptr::write_bytes((at + row.bytes.len()) as *mut u8, 0xCC, 8);
            }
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
    let last = rows(&table).into_iter().last().unwrap();
    // SAFETY: inside the allocation.
    unsafe { ((image.base + last.rva.unwrap() as usize + 3) as *mut u8).write(0x77) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image).unwrap_err();
    assert_eq!(refusal.name(), "page-pool-site-bytes");
    assert_eq!(image.bytes(), &before[..], "no site was patched");
}

#[test]
fn another_image_refuses_before_reading_the_code() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &other)
            .unwrap_err()
            .name(),
        "page-pool-image-mismatch"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn install_patches_each_site_and_leaves_the_rest() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image).expect("installed");
    let after = image.bytes();
    let mut window = 0;
    for row in rows(&table) {
        let rva = row.rva.unwrap();
        let new = image.at(rva, row.bytes.len());
        assert_ne!(new, &row.bytes[..], "{} was patched", row.name);
        match row.fields["form"].as_str().unwrap() {
            "never-taken" => assert_eq!(new, install::NOP6, "D1 is a 6-byte no-op"),
            "answer-zero" => assert_eq!(&new[..3], [0x31, 0xC0, 0xC3], "D2 is xor eax,eax; ret"),
            _ => {
                // A relay jump over the function's entry, traps after it.
                assert_eq!(new[0], 0xE9, "{}", row.name);
                assert!(new[5..].iter().all(|b| *b == 0xCC), "{}", row.name);
            }
        }
        window += row.bytes.len();
    }
    let changed = before.iter().zip(after).filter(|(a, b)| a != b).count();
    assert!(changed <= window, "only the rows' windows changed");
}

#[test]
fn the_boot_skip_keeps_the_rest_of_the_stream_identical() {
    let table = table();
    let image = FakeImage::new(&table);
    // The bytes around the boot test, as the image has them (cmp/test before,
    // the `lea` of the next code after).
    let (before_at, after_at) = (0x19f51a0usize, 0x19f51adusize);
    let context: Vec<u8> = vec![0xBC, 0x8E, 0x24, 0x08, 0x48, 0x85, 0xC9];
    let tail = [0x48, 0x8D, 0x74];
    // SAFETY: the writes land inside the test image this test owns.
    unsafe {
        std::ptr::copy_nonoverlapping(context.as_ptr(), (image.base + before_at) as *mut u8, 7);
        std::ptr::copy_nonoverlapping(tail.as_ptr(), (image.base + after_at) as *mut u8, 3);
    }
    let before = image.at(before_at as u64, 16).to_vec();
    install_table(&table, image.base, &table.image).expect("installed");
    let after = image.at(before_at as u64, 16).to_vec();
    assert_eq!(before[..7], after[..7], "bytes before the jnz");
    assert_eq!(before[13..], after[13..], "bytes after the jnz");
    assert_eq!(after[7..13], install::NOP6);
}

#[test]
fn the_arena_stop_names_the_asking_site() {
    IMAGE_BASE.store(0x1_4000_0000, std::sync::atomic::Ordering::Relaxed);
    // The record the engine builds: one class-B entry.
    let mut record = [0u8; 0x38];
    record[1] = 1;
    record[0x20..0x28].copy_from_slice(&0x1000u64.to_le_bytes());
    // SAFETY: a record-sized buffer.
    let request = unsafe { ArenaRequest::read(record.as_ptr()) };
    assert_eq!(request, ArenaRequest { class_a: 0, class_b: 1, sizes: [0x1000, 0, 0, 0] });
    let caught = std::panic::catch_unwind(|| arena_refusal(0x1_4501_4420, Some(request)));
    let line = caught.unwrap_err();
    let line = line.downcast_ref::<String>().expect("the stop line");
    assert!(line.contains("dstorage-arena-unported"), "{line}");
    assert!(line.contains(SEAM_ARENA), "{line}");
    assert!(line.contains("caller_rva") && line.contains("5014420"), "{line}");
    assert!(line.contains("a=0 b=1 sizes=0x1000,"), "{line}");
}

#[test]
fn a_getter_answered_twice_refuses_and_patches_nothing() {
    // Both getter rows name the size getter: the used getter would keep its
    // console body.
    let mut table = table();
    let field = enginehook_seam::sitetable::Field::Int(0);
    table.sites.iter_mut().find(|row| row.name == "budget_used_getter").unwrap().fields.insert("getter".to_owned(), field);
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image).unwrap_err();
    assert_eq!(refusal.name(), "page-pool-site-row");
    assert_eq!(image.bytes(), &before[..], "no site was patched");
}
