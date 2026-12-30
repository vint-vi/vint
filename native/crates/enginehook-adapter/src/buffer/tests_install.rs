//! The site rows and the installer: rows against the title image, install
//! against a fake image in plain memory.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::hooks::{CALLEE_NAMES, CALLEES, SLOT_CAPACITY};
use super::install::{COMPACT_SITES, FILL_END_SITES, HOLDER_SITES, install_table};
use super::*;

const ROWS: &str = include_str!("../../sites/buffer.toml");
const SEAMS: [&str; 3] = [SEAM_CREATE, SEAM_LOCK, SEAM_RELEASE];

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_rows_parse_and_every_digest_matches_its_bytes() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert!(table.image.is_known());
    for row in &table.sites {
        assert_eq!(
            row.blake3,
            blake3::hash(&row.bytes).to_hex().to_string(),
            "{}",
            row.name
        );
    }
    let count = |form: &str| {
        table
            .sites
            .iter()
            .filter(|r| r.fields.get("form").and_then(|f| f.as_str()) == Some(form))
            .count()
    };
    assert_eq!(count("holder-call"), HOLDER_SITES);
    assert_eq!(count("callee"), CALLEE_NAMES.len());
    for form in [
        "funnel-replace",
        "lock-replace",
        "release-detour",
        "bvh-readback",
        "resource-content",
        "streamed-views-build",
        "readback-write-end",
        "cpu-write-end",
    ] {
        assert_eq!(count(form), 1, "{form}");
    }
    assert_eq!(count("compact-call"), COMPACT_SITES);
    assert_eq!(count("fill-end"), FILL_END_SITES);
    assert_eq!(
        table.sites.len(),
        HOLDER_SITES + CALLEE_NAMES.len() + COMPACT_SITES + FILL_END_SITES + 8
    );
    for seam in SEAMS {
        assert!(table.by_seam(seam).next().is_some(), "{seam}");
    }
}

/// `call rel32` target of a 5-byte row.
fn target(row: &enginehook_seam::sitetable::SiteEntry) -> u64 {
    let disp = i32::from_le_bytes(row.bytes[1..5].try_into().unwrap());
    (row.rva.unwrap() as i64 + 5 + i64::from(disp)) as u64
}

#[test]
fn the_redirected_calls_name_the_factories_the_contract_lists() {
    let table = table();
    let expected = [
        (0x226c554, 0x6ebaa0),
        (0x226c5e4, 0xad0ad0),
        (0x25eeed4, 0x11bf2e0),
        (0x56ff749, 0xad0ad0),
        (0x56ff792, 0xad0ad0),
        (0x2478058, 0x4ec54f0),
        (0x4ec5491, 0x4ec54f0),
        (0x6eb51b, 0x6eb570),
        // Triangle batches: the compact create and the three fillers.
        (0xf83ee0, 0xb69420),
        (0x2e688e6, 0xb69420),
        (0x3361ca9, 0xf83bd0),
        (0xf87416, 0x9b1cc0),
        (0xf7fafc, 0xf833e0),
    ];
    for (site, factory) in expected {
        let row = table
            .sites
            .iter()
            .find(|r| r.rva == Some(site))
            .expect("row");
        assert_eq!(target(row), factory, "site {site:#x}");
    }
}

fn image_file() -> Option<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let path = root.join("game/title/game_scarlett_master.exe");
    path.exists().then_some(path)
}

/// The file bytes of `rva .. rva + len` from the PE section table.
fn image_bytes(file: &[u8], rva: usize, len: usize) -> Option<&[u8]> {
    let u16_at = |at: usize| u16::from_le_bytes(file[at..at + 2].try_into().unwrap()) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let nt = u32_at(0x3C);
    let sections = u16_at(nt + 6);
    let table = nt + 24 + u16_at(nt + 20);
    (0..sections).find_map(|i| {
        let at = table + 40 * i;
        let (virtual_size, va, raw_size, raw) = (
            u32_at(at + 8),
            u32_at(at + 12),
            u32_at(at + 16),
            u32_at(at + 20),
        );
        (rva >= va && rva + len <= va + virtual_size.min(raw_size))
            .then(|| &file[raw + rva - va..raw + rva - va + len])
    })
}

#[test]
fn every_row_matches_the_title_image_when_it_is_present() {
    let Some(path) = image_file() else {
        eprintln!("title image not found: skipped");
        return;
    };
    let file = std::fs::read(path).expect("the image reads");
    assert_eq!(file.len() as u64, table().image.size.unwrap());
    for row in &table().sites {
        let live = image_bytes(&file, row.rva.unwrap() as usize, row.bytes.len())
            .unwrap_or_else(|| panic!("{} is outside the sections", row.name));
        assert_eq!(live, &row.bytes[..], "{}", row.name);
    }
}

/// A committed buffer standing in for the loaded image, with the rows' bytes
/// written at their RVAs.
struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x05D0_0000;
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
    for victim in ["callee_view_c", "buffer_release", "holder_compact_25eeed4"] {
        let image = FakeImage::new(&table);
        let row = table.entry(victim).unwrap();
        // SAFETY: inside the allocation.
        unsafe { ((image.base + row.rva.unwrap() as usize + 2) as *mut u8).write(0x77) };
        let before = image.bytes().to_vec();
        let refusal = install_table(&table, image.base, &table.image).unwrap_err();
        assert_eq!(refusal.name(), "buffer-site-bytes", "{victim}");
        assert_eq!(image.bytes(), &before[..], "{victim}: no site was patched");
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
        install_table(&table, image.base, &other)
            .unwrap_err()
            .name(),
        "buffer-image-mismatch"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn a_table_missing_a_row_refuses_whole() {
    let mut table = table();
    let at = table
        .sites
        .iter()
        .position(|r| r.name == "holder_buffer_56ff792")
        .unwrap();
    table.sites.remove(at);
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &table.image)
            .unwrap_err()
            .name(),
        "buffer-site-row"
    );
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn install_patches_every_patching_row_and_leaves_the_rest() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image).expect("installed");
    let after = image.bytes();
    let mut allowed = 0;
    for row in &table.sites {
        let rva = row.rva.unwrap() as usize;
        let new = &after[rva..rva + row.bytes.len()];
        let callee = row.fields.get("form").and_then(|f| f.as_str()) == Some("callee");
        if callee {
            assert_eq!(new, &row.bytes[..], "{} is not patched", row.name);
        } else {
            assert_ne!(new, &row.bytes[..], "{} was patched", row.name);
            assert!(
                matches!(new[0], 0xE8 | 0xE9),
                "{}: a call or a jump",
                row.name
            );
            allowed += row.bytes.len();
        }
    }
    let changed = before.iter().zip(after).filter(|(a, b)| a != b).count();
    assert!(
        changed <= allowed,
        "only the rows' windows changed ({changed} > {allowed})"
    );
    assert_eq!(
        SLOT_CAPACITY.load(Ordering::Relaxed),
        image.base + 0xA94_3AB8
    );
    for (index, name) in CALLEE_NAMES.iter().enumerate() {
        let row = table
            .sites
            .iter()
            .find(|r| r.fields.get("callee").and_then(|f| f.as_str()) == Some(name))
            .unwrap();
        assert_eq!(
            CALLEES[index].load(Ordering::Relaxed),
            image.base + row.rva.unwrap() as usize
        );
    }
}
