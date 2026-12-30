use std::ffi::c_void;

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, PAGE_WRITECOMBINE, VirtualAlloc, VirtualFree,
};

use super::install::{decode, written};
use super::*;

const ROWS: &str = include_str!("../../sites/batch-list-fill.toml");
const RVA: usize = 0x25d8888;
const AT: usize = 0x25d88cd;
/// The code after the loop.
const AFTER: usize = 0x25d8925;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

/// The title's code from the set-up to the code after the loop.
fn title(table: &SiteTable) -> Vec<u8> {
    table.sites.iter().flat_map(|site| site.bytes.clone()).collect()
}

/// Memory of its own, freed at the end.
struct Pages {
    base: usize,
    len: usize,
}

impl Pages {
    fn new(len: usize, protection: u32) -> Pages {
        // SAFETY: a fresh allocation of `len` bytes.
        let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT, protection) } as usize;
        assert_ne!(base, 0);
        Pages { base, len }
    }

    fn put(&self, at: usize, bytes: &[u8]) {
        assert!(at + bytes.len() <= self.len);
        // SAFETY: inside the allocation.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.base + at) as *mut u8, bytes.len()) };
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts(self.base as *const u8, self.len) }
    }

    fn image(table: &SiteTable) -> Pages {
        let image = Pages::new(RVA + 0x1000, PAGE_READWRITE);
        image.put(RVA, &title(table));
        image
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

/// Code from the loop's start to the code after it, then `ret`.
fn code(bytes: &[u8]) -> Pages {
    let page = Pages::new(0x1000, PAGE_EXECUTE_READWRITE);
    page.put(0, bytes);
    page.put(bytes.len(), &[0xC3]);
    page
}

/// The title's loop and ours, each as it stands in the title.
fn both() -> (Pages, Pages) {
    let old = title(&table()).split_off(AT - RVA);
    let mut new = old.clone();
    new[..WRITTEN].copy_from_slice(&plain_loop());
    (code(&old), code(&new))
}

/// Runs the loop with the registers the title's set-up gives it. Returns what
/// the code after it reads, and a live register neither loop may change.
#[inline(never)]
fn run(code: &Pages, to: usize, n: u32, value: u32) -> (u64, usize, u64) {
    let last = u64::from(n).wrapping_sub(1) ^ (1 << 63);
    let (sign, last) = ([1u64 << 63; 4], [last; 4]);
    let (low, high, ones, values) = ([0u64, 1, 2, 3], [4u64, 5, 6, 7], [u64::MAX; 4], [value; 8]);
    let mark = 0x0123_4567_89AB_CDEFu64;
    let (rcx, r14, live): (u64, usize, u64);
    // SAFETY: a leaf function of its own convention, called with every
    // register it reads; what either loop changes is named.
    unsafe {
        std::arch::asm!(
            "vmovdqu ymm0, [{values}]",
            "vmovdqu ymm1, [{last}]",
            "vmovdqu ymm4, [{low}]",
            "vmovdqu ymm5, [{high}]",
            "vmovdqu ymm7, [{sign}]",
            "vmovdqu ymm8, [{ones}]",
            "vmovq xmm6, {mark}",
            "call {code}",
            "vmovq {live}, xmm6",
            "vzeroupper",
            values = in(reg) values.as_ptr(), last = in(reg) last.as_ptr(), low = in(reg) low.as_ptr(), high = in(reg) high.as_ptr(),
            sign = in(reg) sign.as_ptr(), ones = in(reg) ones.as_ptr(), mark = in(reg) mark, code = in(reg) code.base, live = lateout(reg) live,
            inout("rcx") u64::from(n) => rcx, inout("r14") to => r14,
            inout("rax") 0u64 => _, inout("rdx") (u64::from(n) + 7) & !7 => _,
            out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _, out("xmm6") _, out("xmm7") _, out("xmm8") _,
        );
    }
    (rcx, r14, live)
}

#[test]
fn the_rows_are_the_whole_loop_and_the_new_one_fits_in_it() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|site| decode(site).unwrap()).collect();
    let title = title(&table);
    assert_eq!((rows[0].rva, title.len()), (RVA, AFTER - RVA));
    let (at, old) = written(&rows).unwrap();
    assert_eq!((at, old), (AT, &title[AT - RVA..AT - RVA + WRITTEN]));
    // The loop ends in its own backward branch, to its first byte.
    assert_eq!(title[AT - RVA + LOOP - 2..AT - RVA + LOOP], [0x75, 0u8.wrapping_sub(LOOP as u8)]);
    let new = plain_loop();
    assert_eq!(new[..PLAIN.len()], PLAIN);
    assert!(new[PLAIN.len()..].iter().all(|&b| b == FILL));
    // Both ways out, the `je` at 27 and the `jmp` at 43, lead to the code after the loop.
    assert_eq!((AT + 29 + usize::from(PLAIN[28]), AT + 45 + usize::from(PLAIN[44])), (AFTER, AFTER));
}

#[test]
fn the_new_loop_writes_what_the_title_s_writes_and_leaves_the_same_registers() {
    const GUARD: u32 = 0xA5A5_5A5A;
    let (old, new) = both();
    let counts = (1..=300u32).chain([1000, 1023, 1024, 1025, 4095, 4096, 4097, 65_535, 65_543]);
    for n in counts {
        // The title's list is aligned to 4; the last two are not.
        for shift in [0usize, 4, 8, 12, 20, 28, 60, 1, 7] {
            let value = 0x8000_0001 ^ n.wrapping_mul(0x9E37_79B9);
            let filled = |code: &Pages| {
                let mut words = vec![GUARD; n as usize + 64];
                let to = words.as_mut_ptr() as usize + 64 + shift;
                assert_eq!(run(code, to, n, value), (u64::from(n), to, 0x0123_4567_89AB_CDEF), "n {n} shift {shift}");
                words
            };
            // The two buffers may stand at different places of a line, so each is told by its own content.
            let (a, b) = (filled(&old), filled(&new));
            assert!(a == b, "n {n} shift {shift}");
            let bytes: Vec<u8> = b.iter().flat_map(|w| w.to_le_bytes()).collect();
            let (from, to) = (64 + shift, 64 + shift + n as usize * 4);
            assert!(bytes[from..to].chunks_exact(4).all(|w| w == value.to_le_bytes()), "n {n} shift {shift}");
            let guard: Vec<u8> = GUARD.to_le_bytes().repeat(b.len());
            assert!(bytes[..from] == guard[..from] && bytes[to..] == guard[to..], "n {n} shift {shift}");
        }
    }
}

#[test]
fn install_writes_the_loop_and_nothing_else() {
    let table = table();
    let image = Pages::image(&table);
    let mut wanted = image.bytes().to_vec();
    install_table(&table, image.base, &table.image, true).expect("installed");
    wanted[AT..AT + WRITTEN].copy_from_slice(&plain_loop());
    assert!(image.bytes() == wanted);
}

#[test]
fn the_switch_held_off_compares_the_rows_and_writes_nothing() {
    let table = table();
    let image = Pages::image(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image, false).expect("compared");
    assert!(image.bytes() == before);
    image.put(AT, &[0x90]);
    assert_eq!(install_table(&table, image.base, &table.image, false).unwrap_err().name(), "batch-list-fill-site-bytes");
}

#[test]
fn code_that_differs_anywhere_in_the_rows_is_refused_and_nothing_is_written() {
    let table = table();
    // The first byte of the set-up, the loop's first, its last, the way out.
    for at in [RVA, AT, AT + LOOP - 1, AFTER - 1] {
        let image = Pages::image(&table);
        image.put(at, &[0xCC]);
        let before = image.bytes().to_vec();
        assert_eq!(install_table(&table, image.base, &table.image, true).unwrap_err().name(), "batch-list-fill-site-bytes");
        assert!(image.bytes() == before);
    }
}

#[test]
fn rows_of_another_form_length_or_order_are_refused() {
    let refused = |change: &dyn Fn(&mut SiteTable)| {
        let mut table = table();
        change(&mut table);
        let image = Pages::image(&table);
        let before = image.bytes().to_vec();
        let name = install_table(&table, image.base, &table.image, true).unwrap_err().name();
        assert!(image.bytes() == before);
        name
    };
    let row = "batch-list-fill-site-row";
    assert_eq!(refused(&|t| drop(t.sites[1].fields.insert("form".into(), Field::Str("other".into())))), row);
    assert_eq!(refused(&|t| drop(t.sites[1].fields.remove("form"))), row);
    // The set-up's bytes are not a loop's end, and the loop's end is no loop.
    assert_eq!(refused(&|t| drop(t.sites[0].fields.insert("form".into(), Field::Str("loop-end".into())))), row);
    assert_eq!(refused(&|t| drop(t.sites[2].fields.insert("form".into(), Field::Str("loop".into())))), row);
    assert_eq!(refused(&|t| drop(t.sites.pop())), row);
    assert_eq!(refused(&|t| t.sites.swap(0, 1)), row);
    assert_eq!(refused(&|t| t.sites[2].rva = Some(AFTER as u64)), row);
}

#[test]
fn another_image_refuses_before_reading_the_loop() {
    let table = table();
    let image = Pages::image(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    let before = image.bytes().to_vec();
    assert_eq!(install_table(&table, image.base, &other, true).unwrap_err().name(), "batch-list-fill-image-mismatch");
    assert!(image.bytes() == before);
}

/// Nanoseconds a fill, the title's loop against ours: fills of N values one
/// after the other through a list of 16 KiB, as the title lays them, with a
/// fence after each list. Ordinary memory, and RAM mapped write-combined; the
/// title's list is in card memory, which this cannot show.
#[test]
#[ignore = "a measurement; run it alone, in release"]
fn bench_the_two_loops() {
    let (old, new) = both();
    for (name, protection) in [("ordinary", PAGE_READWRITE), ("write-combined RAM", PAGE_READWRITE | PAGE_WRITECOMBINE)] {
        let list = Pages::new(16 << 10, protection);
        for n in [1u32, 2, 3, 4, 7, 8, 9, 16, 31, 64, 256] {
            let fills = 4096 / n as usize;
            let time = |code: &Pages| {
                let start = std::time::Instant::now();
                for round in 0..200u32 {
                    for i in 0..fills {
                        run(code, list.base + i * n as usize * 4, n, round);
                    }
                    // SAFETY: a fence.
                    unsafe { std::arch::x86_64::_mm_sfence() };
                }
                start.elapsed().as_secs_f64() * 1e9 / (200 * fills) as f64
            };
            // Best of nine, taken in turn.
            let mut best = [f64::MAX; 2];
            for _ in 0..9 {
                best = [best[0].min(time(&old)), best[1].min(time(&new))];
            }
            println!("{name}: N {n}: title {:.1} ns, ours {:.1} ns", best[0], best[1]);
        }
    }
}
