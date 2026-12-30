use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::decode;
use super::*;

const ROWS: &str = include_str!("../../sites/early-submit.toml");
const SITE_RVA: usize = 0x43C_3D69;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the row parses")
}

#[test]
fn the_row_decodes_and_a_row_naming_other_facts_is_refused() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let row = decode(&table.sites[0]).expect("decodes");
    assert_eq!((row.rva, row.target_rva, row.send_rva, row.group_rva), (SITE_RVA, 0x517_06A0, 0x50B_B280, 0x75E_0E98));
    assert_eq!((row.sent_offset, row.put_offset), (0x5038, 0x503C));
    for (key, value) in [
        ("target_rva", Field::Int(0x517_06A1)),
        ("send_rva", Field::Int(0x517_06A0)),
        ("put_offset", Field::Int(0x5038)),
        ("sent_offset", Field::Int(0x5039)),
        ("group_rva", Field::Int(0x75E_0E99)),
        ("form", Field::Str("send".into())),
    ] {
        let mut table = table.clone();
        table.sites[0].fields.insert(key.into(), value);
        assert_eq!(decode(&table.sites[0]).err().map(|r| r.name()), Some("early-submit-site-row"), "{key}");
    }
    let mut table = table.clone();
    table.sites[0].fields.remove("send_rva");
    assert!(decode(&table.sites[0]).is_err());
}

struct FakeImage(usize);

impl FakeImage {
    fn new(table: &SiteTable) -> Self {
        // SAFETY: a fresh read-write allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 0x43d_0000, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for site in &table.sites {
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(site.bytes.as_ptr(), (base + site.rva.unwrap() as usize) as *mut u8, site.bytes.len()) };
        }
        FakeImage(base)
    }

    fn at(&self, rva: usize, len: usize) -> &[u8] {
        // SAFETY: inside the allocation.
        unsafe { std::slice::from_raw_parts((self.0 + rva) as *const u8, len) }
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.0 as *mut _, 0, MEM_RELEASE) };
    }
}

/// A group as the title keeps it: the two counters at the row's offsets.
#[repr(C, align(8))]
struct Group([u32; 0x5040 / 4]);

static CALLS: AtomicUsize = AtomicUsize::new(0);
static ORDER: AtomicU32 = AtomicU32::new(0);

/// The title's hand-on: puts as many entries in the group as its second argument says.
extern "system" fn title_hand_on(record: usize, put: usize, _: usize, _: usize) -> usize {
    let group = GROUP.load(Relaxed) as *mut u32;
    // SAFETY: the test's group.
    unsafe {
        let at = group.add(0x503C / 4);
        at.write((at.read() + put as u32) & 0xFF);
    }
    ORDER.store(ORDER.load(Relaxed) * 10 + 1, Relaxed);
    record + 1
}

/// The title's send: the group is empty after it.
extern "system" fn title_send(group: usize, token: *mut u64, third: usize) -> i64 {
    assert_eq!((group, third), (GROUP.load(Relaxed), 0));
    // SAFETY: the test's group and the caller's word.
    unsafe {
        let words = group as *mut u32;
        words.add(0x5038 / 4).write(words.add(0x503C / 4).read());
        token.write(7);
    }
    CALLS.fetch_add(1, Relaxed);
    ORDER.store(ORDER.load(Relaxed) * 10 + 2, Relaxed);
    0
}

/// One test for everything that writes the seam's statics.
#[test]
fn refusals_write_nothing_then_the_call_is_redirected_and_sends_only_what_waits_when_on() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.0, &other).unwrap_err().name(), "early-submit-image-mismatch");
    // SAFETY: inside the allocation, here and below.
    unsafe { ((image.0 + SITE_RVA + 2) as *mut u8).write(0x00) };
    assert_eq!(install_table(&table, image.0, &table.image).unwrap_err().name(), "early-submit-site-bytes");
    assert_eq!(image.at(SITE_RVA, 2), &table.sites[0].bytes[..2]);
    unsafe { ((image.0 + SITE_RVA + 2) as *mut u8).write(table.sites[0].bytes[2]) };
    install_table(&table, image.0, &table.image).expect("installed");
    let site = image.at(SITE_RVA, 5);
    assert_eq!(site[0], 0xE8);
    assert_ne!(site[1..], table.sites[0].bytes[1..]);
    assert_eq!((SENT_AT.load(Relaxed), PUT_AT.load(Relaxed)), (0x5038, 0x503C));

    // The hook over a group of the test's and two stand-ins for the title.
    let mut group = Box::new(Group([0; 0x5040 / 4]));
    // The counters wrap at 256: 250 sent, 250 put.
    (group.0[0x5038 / 4], group.0[0x503C / 4]) = (250, 250);
    GROUP.store(group.0.as_mut_ptr() as usize, Relaxed);
    HAND_ON.store(title_hand_on as *const () as usize, Relaxed);
    SEND.store(title_send as *const () as usize, Relaxed);
    // Off: the hand-on is passed on, its answer returned, nothing sent.
    assert_eq!(hand_on(40, 3, 0, 0), 41);
    assert_eq!((CALLS.load(Relaxed), ORDER.load(Relaxed)), (0, 1));
    // SAFETY: the test's group.
    assert_eq!(unsafe { waiting(GROUP.load(Relaxed)) }, 3);
    // On: the entries that wait go, after the hand-on (9 more wrap past 255).
    ON.store(true, Relaxed);
    assert_eq!(hand_on(50, 9, 0, 0), 51);
    assert_eq!((CALLS.load(Relaxed), ORDER.load(Relaxed)), (1, 112));
    // SAFETY: as above.
    assert_eq!(unsafe { waiting(GROUP.load(Relaxed)) }, 0);
    // On and nothing in the group (the title sent it itself): no send.
    assert_eq!(hand_on(60, 0, 0, 0), 61);
    assert_eq!((CALLS.load(Relaxed), ORDER.load(Relaxed)), (1, 1121));
    ON.store(false, Relaxed);
}
