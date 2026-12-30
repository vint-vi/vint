use std::ffi::c_void;
use std::sync::Mutex;

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::decode;
use super::*;

const ROWS: &str = include_str!("../../sites/frame-marks.toml");
const MARK: usize = 0xa1c290;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

/// The image's address range, with the page of the row committed.
struct FakeImage {
    base: usize,
}

impl FakeImage {
    const LEN: usize = 0x0100_0000;

    fn new(table: &SiteTable) -> FakeImage {
        // SAFETY: a fresh reservation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), Self::LEN, MEM_RESERVE, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the reservation, committed just before the write.
            unsafe {
                assert!(!VirtualAlloc(at as *const c_void, 64, MEM_COMMIT, PAGE_READWRITE).is_null());
                std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len());
            }
        }
        FakeImage { base }
    }

    fn at(&self, rva: usize, len: usize) -> &[u8] {
        // SAFETY: a committed row.
        unsafe { std::slice::from_raw_parts((self.base + rva) as *const u8, len) }
    }

    fn untouched(&self, table: &SiteTable) -> bool {
        table.sites.iter().all(|row| self.at(row.rva.unwrap() as usize, row.bytes.len()) == &row.bytes[..])
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the reservation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn the_row_decodes() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    assert_eq!(table.sites.iter().map(|row| decode(row).unwrap().rva).collect::<Vec<_>>(), [MARK]);
    let audit = audit(&[], &table.image);
    assert!(audit.whole.is_ok());
    assert!(!audit.accepted(), "an empty image holds none of the bytes");
}

#[test]
fn a_row_of_another_form_is_refused() {
    for site in table().sites {
        let mut row = site.clone();
        row.fields.insert("form".to_owned(), Field::Str("patch".to_owned()));
        assert_eq!(decode(&row).unwrap_err().name(), "frame-marks-site-row");
    }
}

#[test]
fn other_bytes_and_another_image_write_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.base, &other).unwrap_err().name(), "frame-marks-image-mismatch");
    assert!(image.untouched(&table));
    // SAFETY: a committed row.
    unsafe { ((image.base + MARK + 3) as *mut u8).write(0x77) };
    assert_eq!(install_table(&table, image.base, &table.image).unwrap_err().name(), "frame-marks-site-bytes");
    assert_eq!(image.at(MARK, 3), [0x56, 0x57, 0x53], "nothing written");
}

/// The hook calls the title's own with its arguments and result.
#[test]
fn the_hook_goes_on_with_the_titles_own() {
    static SEEN: Mutex<Vec<(u64, u8, u64)>> = Mutex::new(Vec::new());
    extern "system" fn own(id: u64, kind: u8, value: u64) -> u8 {
        SEEN.lock().unwrap().push((id, kind, value));
        kind + 1
    }
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.base, &table.image).expect("installed");
    assert_ne!(image.at(MARK, 1), [0x56]);

    ORIGINAL.store(own as *const () as usize, Ordering::Release);
    let calls = [(41, INPUT, 0), (41, 11, 7), (41, PRESENT, 0), (u64::MAX, INPUT, 0)];
    for (id, kind, value) in calls {
        assert_eq!(frame_mark(id, kind, value), kind + 1);
    }
    assert_eq!(*SEEN.lock().unwrap(), calls);
}
