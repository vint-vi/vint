//! The SRV route rows against the title image and a fake image.

use std::ffi::c_void;
use std::path::PathBuf;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::views::{BRANCH_SITES, RETARGET_SITES, ROWS, decode, install_table};

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

/// `(rva, jb bytes, 0x90-arm target)` read from the PE with capstone.
const EXPECTED: [(usize, &str, usize); BRANCH_SITES] = [
    (0x501f67b, "0f82d2000000", 0x501f753),
    (0x4ecc5e6, "0f82e9010000", 0x4ecc7d5),
    (0x4ecc6b6, "0f821dffffff", 0x4ecc5d9),
    (0x15e6ce3, "0f8297000000", 0x15e6d80),
    (0x5bdb9e3, "0f82ac000000", 0x5bdba95),
    (0x4ec5afd, "0f8297000000", 0x4ec5b9a),
    (0x4ec5c73, "0f82a1000000", 0x4ec5d1a),
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn rows_carry_the_branches_and_keep_their_targets() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert_eq!(table.sites.len(), BRANCH_SITES + RETARGET_SITES);
    for (rva, bytes, target) in EXPECTED {
        let entry = table.sites.iter().find(|r| r.rva == Some(rva as u64)).expect("row");
        let row = decode(entry).unwrap();
        assert_eq!(hex(row.bytes), bytes, "{rva:#x}");
        let disp = |b: &[u8]| i32::from_le_bytes(b[2..6].try_into().unwrap()) as i64;
        // jb: target = rva + 6 + d; nop; jmp: the jmp at rva + 1 ends at rva + 6.
        assert_eq!(rva as i64 + 6 + disp(row.bytes), target as i64);
        assert_eq!(&row.new[..2], &[0x90, 0xE9]);
        assert_eq!(rva as i64 + 6 + disp(&row.new), target as i64);
    }
    // The format-override arm: its jump gets a new target.
    let entry = table.sites.iter().find(|r| r.rva == Some(0x501f82d)).expect("override row");
    let row = decode(entry).unwrap();
    assert_eq!(hex(row.bytes), "e954feffff");
    assert_eq!(0x501f82d + 5 + i64::from(i32::from_le_bytes(row.bytes[1..5].try_into().unwrap())), 0x501f686);
    assert_eq!(hex(&row.new), "e921ffffff");
}

fn image_file() -> Option<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let path = root.join("game/title/game_scarlett_master.exe");
    path.exists().then_some(path)
}

fn image_bytes(file: &[u8], rva: usize, len: usize) -> Option<&[u8]> {
    let u16_at = |at: usize| u16::from_le_bytes(file[at..at + 2].try_into().unwrap()) as usize;
    let u32_at = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
    let nt = u32_at(0x3C);
    let table = nt + 24 + u16_at(nt + 20);
    (0..u16_at(nt + 6)).find_map(|i| {
        let at = table + 40 * i;
        let (virtual_size, va, raw_size, raw) = (u32_at(at + 8), u32_at(at + 12), u32_at(at + 16), u32_at(at + 20));
        (rva >= va && rva + len <= va + virtual_size.min(raw_size)).then(|| &file[raw + rva - va..raw + rva - va + len])
    })
}

#[test]
fn every_row_matches_the_title_image_when_it_is_present() {
    let Some(path) = image_file() else {
        eprintln!("title image not found: skipped");
        return;
    };
    let file = std::fs::read(path).expect("the image reads");
    for row in &table().sites {
        let live = image_bytes(&file, row.rva.unwrap() as usize, row.bytes.len()).expect("inside the sections");
        assert_eq!(live, &row.bytes[..], "{}", row.name);
    }
}

struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0600_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            // SAFETY: inside the allocation.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    row.bytes.as_ptr(),
                    (base + row.rva.unwrap() as usize) as *mut u8,
                    row.bytes.len(),
                )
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
fn install_rewrites_exactly_the_branches_and_undo_restores_them() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    let installed = install_table(&table, image.base, &table.image).expect("installed");
    let after = image.bytes().to_vec();
    for row in table.sites.iter().filter(|row| row.bytes.len() == 6) {
        let rva = row.rva.unwrap() as usize;
        assert_eq!(&after[rva..rva + 2], &[0x90, 0xE9], "{}", row.name);
        assert_eq!(&after[rva + 2..rva + 6], &row.bytes[2..6], "{}", row.name);
    }
    assert_eq!(&after[0x501f82d..0x501f832], &[0xE9, 0x21, 0xFF, 0xFF, 0xFF]);
    let changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
    // Two bytes per branch row; the retarget changes two displacement bytes
    // (54 fe -> 21 ff).
    assert_eq!(changed, 2 * BRANCH_SITES + 2);
    installed.undo();
    assert_eq!(image.bytes(), &before[..]);
}

#[test]
fn a_mismatch_or_a_missing_row_patches_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    let row = table.sites[3].rva.unwrap() as usize;
    // SAFETY: inside the allocation.
    unsafe { ((image.base + row + 1) as *mut u8).write(0x83) };
    let before = image.bytes().to_vec();
    let refusal = install_table(&table, image.base, &table.image).err().unwrap();
    assert_eq!(refusal.name(), "texture-view-site-bytes");
    let mut short = table.clone();
    short.sites.pop();
    let refusal = install_table(&short, image.base, &short.image).err().unwrap();
    assert_eq!(refusal.name(), "texture-view-site-row");
    assert_eq!(image.bytes(), &before[..]);
}
