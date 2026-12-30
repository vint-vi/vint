use std::ffi::c_void;
use std::sync::Mutex;

use enginehook_seam::sitetable::{Field, SiteTable};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::install::{Form, decode};
use super::*;

const ROWS: &str = include_str!("../../sites/frame-start.toml");
const STATE: usize = 0x53ebfe0;
const READER: usize = 0x3eaf5d0;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

/// The image's address range, with the pages of the two rows committed.
struct FakeImage {
    base: usize,
}

impl FakeImage {
    const LEN: usize = 0x0600_0000;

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
fn the_rows_decode_and_are_the_two_forms() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let forms: Vec<Form> = table.sites.iter().map(|row| decode(row).unwrap().form).collect();
    assert_eq!(forms, [Form::State, Form::Reader]);
    let audit = audit(&[], &table.image);
    assert!(audit.whole.is_ok());
    assert!(!audit.accepted(), "an empty image holds none of the bytes");
}

#[test]
fn a_row_of_another_form_is_refused() {
    for site in table().sites {
        let mut row = site.clone();
        row.fields.insert("form".to_owned(), Field::Str("patch".to_owned()));
        assert_eq!(decode(&row).unwrap_err().name(), "frame-start-site-row");
    }
}

#[test]
fn other_bytes_and_another_image_write_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, image.base, &other).unwrap_err().name(), "frame-start-image-mismatch");
    assert!(image.untouched(&table));
    // SAFETY: a committed row.
    unsafe { ((image.base + READER + 3) as *mut u8).write(0x77) };
    assert_eq!(install_table(&table, image.base, &table.image).unwrap_err().name(), "frame-start-site-bytes");
    assert_eq!(image.at(STATE, 7), &table.sites[0].bytes[..], "checked before the first write");
}

/// Both hooks go in; the state hook calls the title's own with its arguments
/// and result, and says which state runs.
#[test]
fn the_hook_goes_on_with_the_titles_own() {
    static SEEN: Mutex<Vec<(usize, i32, usize, i32)>> = Mutex::new(Vec::new());
    extern "system" fn own(machine: usize, state: i32, event: usize, kind: i32) -> usize {
        SEEN.lock().unwrap().push((machine, state, event, kind));
        machine + 1
    }
    let table = table();
    let image = FakeImage::new(&table);
    install_table(&table, image.base, &table.image).expect("installed");
    assert_ne!(image.at(STATE, 1), [0x56]);
    assert_ne!(image.at(READER, 1), [0x8B]);

    pacer::set_period_source(|| None);
    ORIGINAL.store(own as *const () as usize, Ordering::Release);
    assert_eq!(title_state(7, 2, usize::MAX, UPDATE), 8);
    assert_eq!(title_state(7, IN_GAME, 0, 0), 8);
    assert_eq!(title_state(7, IN_GAME, usize::MAX, UPDATE), 8);
    assert_eq!(*SEEN.lock().unwrap(), [(7, 2, usize::MAX, 1), (7, 3, 0, 0), (7, 3, usize::MAX, 1)]);
}

#[test]
fn the_scripts_are_told_the_cap_rounded_up() {
    use enginehook_settings::cap::{FpsCap, STEPS};
    use enginehook_settings::model::PresentMode;
    let told = |cap: FpsCap| whole_fps(cap.period_ns(PresentMode::Vsync, None));
    for fps in STEPS.into_iter().chain([20, 141, 500, 999, 1000]) {
        assert_eq!(told(FpsCap::whole(fps)), fps);
    }
    assert_eq!((told(FpsCap::Fps(59_940)), told(FpsCap::Fps(71_991))), (60, 72));
    assert_eq!((told(FpsCap::Uncapped), whole_fps(Some(1))), (1000, 1000));
}
