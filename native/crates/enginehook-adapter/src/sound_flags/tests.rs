use std::ffi::c_void;

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::decode;
use super::*;

const ROWS: &str = include_str!("../../sites/sound-flags.toml");
const PLACES: [usize; 2] = [0x43d_440e, 0x43d_491b];
const MASK: usize = 0x617_d4f0;
const ROW: usize = 19;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

/// Reserved like the image; only the pages the rows stand on have memory.
struct Image(usize);

impl Image {
    fn new(table: &SiteTable) -> Image {
        // SAFETY: a fresh reservation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), MASK + 0x1000, MEM_RESERVE, PAGE_EXECUTE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let image = Image(base);
        for site in &table.sites {
            let rva = site.rva.unwrap() as usize;
            // SAFETY: inside the reservation.
            assert!(!unsafe { VirtualAlloc((base + rva) as *const c_void, site.bytes.len() + 1, MEM_COMMIT, PAGE_EXECUTE_READWRITE) }.is_null());
            image.put(rva, &site.bytes);
        }
        image
    }

    fn put(&self, rva: usize, bytes: &[u8]) {
        // SAFETY: on a committed page of a row.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.0 + rva) as *mut u8, bytes.len()) };
    }

    fn rows(&self, table: &SiteTable) -> Vec<Vec<u8>> {
        let at = |rva: u64, len| (self.0 + rva as usize, len);
        let spans = table.sites.iter().map(|site| at(site.rva.unwrap(), site.bytes.len()));
        // SAFETY: committed pages.
        spans.map(|(at, len)| unsafe { std::slice::from_raw_parts(at as *const u8, len) }.to_vec()).collect()
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: the reservation made in `new`.
        unsafe { VirtualFree(self.0 as *mut c_void, 0, MEM_RELEASE) };
    }
}

/// Runs the three instructions at `place` with `flags` as the title gives them
/// (`vmovd xmm0, ebp`) and `loaded` at the address the last one reads.
/// Returns xmm1 and xmm0 after them.
#[inline(never)]
fn run(image: &Image, place: usize, flags: u32, loaded: u32) -> ([u8; 16], [u8; 16]) {
    let words = [loaded; 8];
    let (mut one, mut zero) = ([0u8; 16], [0u8; 16]);
    // SAFETY: a leaf of its own convention; what it changes is named, and it
    // reads at most 14 bytes past rdi.
    unsafe {
        std::arch::asm!(
            "vmovd xmm0, {flags:e}",
            "call {code}",
            "vmovdqu [{one}], xmm1",
            "vmovdqu [{zero}], xmm0",
            flags = in(reg) flags, code = in(reg) image.0 + place, one = in(reg) one.as_mut_ptr(), zero = in(reg) zero.as_mut_ptr(),
            in("rdi") words.as_ptr(), out("xmm0") _, out("xmm1") _,
        );
    }
    (one, zero)
}

#[test]
fn the_new_instruction_gives_the_title_the_same_two_flags() {
    let table = table();
    let (title, ours) = (Image::new(&table), Image::new(&table));
    install_table(&table, ours.0, &table.image).expect("installed");
    for place in PLACES {
        for image in [&title, &ours] {
            image.put(place + ROW, &[0xC3]);
        }
        for low in 0..=255u8 {
            // The title's register holds other things above the flags' byte.
            for above in [0u32, 0xFFFF_FF00, 0x0402_0400, 0x5A5A_A500] {
                let flags = above | u32::from(low);
                let mut wanted = [0u8; 16];
                (wanted[0], wanted[1]) = (low & 2, low & 4);
                let loaded = 0x1234_5678 ^ flags;
                // The displacements 7 and 10 are not whole words of the eight.
                let shift = 8 * if place == PLACES[0] { 2 } else { 3 };
                let mut after = [0u8; 16];
                after[..4].copy_from_slice(&loaded.rotate_right(shift).to_le_bytes());
                assert_eq!(run(&ours, place, flags, loaded), (wanted, after), "{place:#x} {flags:#x}");
                if std::arch::is_x86_feature_detected!("sse4a") {
                    assert_eq!(run(&title, place, flags, loaded), (wanted, after), "{place:#x} {flags:#x}, the title's");
                }
            }
        }
    }
}

#[test]
fn install_writes_the_two_instructions_and_nothing_else_in_the_rows() {
    let table = table();
    let image = Image::new(&table);
    let mut wanted = image.rows(&table);
    install_table(&table, image.0, &table.image).expect("installed");
    wanted[..2].iter_mut().for_each(|row| row[..PLAIN.len()].copy_from_slice(&PLAIN));
    assert_eq!(image.rows(&table), wanted);
}

/// Why the loader cannot do these two when they fault.
#[test]
fn both_places_lie_across_two_blocks_of_sixteen_bytes() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rvas: Vec<_> = table.sites.iter().map(|site| decode(site).unwrap().rva).collect();
    assert_eq!(rvas, [PLACES[0], PLACES[1], MASK]);
    assert!(PLACES.iter().all(|at| at % 16 + TITLE.len() > 16));
}

#[test]
fn other_code_or_another_mask_is_refused_and_nothing_is_written() {
    let table = table();
    for at in [PLACES[0], PLACES[1] + ROW - 1, MASK, MASK + 15] {
        let image = Image::new(&table);
        image.put(at, &[0xCC]);
        let before = image.rows(&table);
        assert_eq!(install_table(&table, image.0, &table.image).unwrap_err().name(), "sound-flags-site-bytes");
        assert_eq!(image.rows(&table), before);
    }
}

#[test]
fn rows_that_do_not_fit_together_are_refused() {
    let refused = |change: &dyn Fn(&mut SiteTable)| {
        let (title, mut table) = (table(), table());
        let image = Image::new(&title);
        let before = image.rows(&title);
        change(&mut table);
        let name = install_table(&table, image.0, &title.image).unwrap_err().name();
        assert_eq!(image.rows(&title), before);
        name
    };
    let row = "sound-flags-site-row";
    assert_eq!(refused(&|t| drop(t.sites[0].fields.insert("mask_rva".into(), Field::Int(0x617_d500)))), row);
    assert_eq!(refused(&|t| drop(t.sites[0].fields.insert("form".into(), Field::Str("mask".into())))), row);
    assert_eq!(refused(&|t| drop(t.sites[2].fields.remove("form"))), row);
    assert_eq!(refused(&|t| t.sites[2].rva = Some(MASK as u64 + 16)), row);
    assert_eq!(refused(&|t| t.sites.swap(1, 2)), row);
    assert_eq!(refused(&|t| drop(t.sites.pop())), row);
    assert_eq!(refused(&|t| t.image.blake3 = "0".repeat(64)), "sound-flags-image-mismatch");
}
