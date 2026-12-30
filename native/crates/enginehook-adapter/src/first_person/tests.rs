use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

use super::flash::needless;
use super::install::{What, decode, stub};
use super::lens::{ours, widened};
use super::view::FIRST_PERSON;
use super::*;

const ROWS: &str = include_str!("../../sites/first-person.toml");
const THIRD: u32 = 0;

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn row<'t>(table: &'t SiteTable, name: &str) -> &'t enginehook_seam::sitetable::SiteEntry {
    table.sites.iter().find(|row| row.name == name).expect("a row")
}

#[test]
fn the_question_about_the_toggle_is_the_call_we_take() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let query = decode(row(&table, "toggle_query")).unwrap();
    assert_eq!((query.rva, query.what), (0x42242de, What::CallWithView(0x14c9a0)));
}

#[test]
fn the_camera_is_taken_where_it_is_handed_over() {
    let table = table();
    let what = |name| decode(row(&table, name)).map(|row| row.what).unwrap();
    assert_eq!(what("camera_hand_over"), What::CallRedirect(0xf51cb0));
    let globals = ["camera_class", "camera_count", "director_count"].map(what);
    assert_eq!(globals, [0x98c1590, 0x98c15b4, 0x98c14f4].map(What::Global));
}

#[test]
fn a_view_on_foot_sees_as_wide_as_asked_and_a_scope_keeps_its_zoom() {
    let across = |angle: f32| (2.0 * ((angle.to_radians() / 2.0).tan() * 16.0 / 9.0).atan()).to_degrees();
    for asked in [90.0, 100.0, 120.0] {
        assert!((across(widened(54.0, asked)) - asked).abs() < 0.01, "{asked}");
        assert_eq!((widened(20.0, asked), widened(6.0, asked)), (20.0, 6.0));
        // One way only: a narrower title view stays narrower.
        let all: Vec<f32> = (20..=80).map(|angle| widened(angle as f32, asked)).collect();
        assert!(all.is_sorted() && all.iter().all(|angle| angle.is_finite()), "{asked}");
    }
    assert!((across(54.0) - 84.35).abs() < 0.01);
    assert_eq!(widened(140.0, 120.0), 140.0);
    assert!(widened(f32::NAN, 100.0).is_nan());
}

#[test]
fn only_the_first_person_camera_alone_is_widened() {
    assert!(ours(0xA2E9_2989, 1, 1));
    for (class, cameras, directors) in [(0x1F13_C983, 1, 1), (0, 0, 0), (0xA2E9_2989, 2, 1), (0xA2E9_2989, 1, 2)] {
        assert!(!ours(class, cameras, directors));
    }
}

#[test]
fn only_the_black_of_a_switch_that_is_long_over_is_left_out() {
    let table = table();
    let what = |name| decode(row(&table, name)).map(|row| row.what).unwrap();
    assert_eq!([what("camera_effect"), what("camera_manager")], [What::CallRedirect(0xb2cb00), What::Global(0x99fece8)]);
    assert!(needless(500, 1500, 0x11, 7, 7));
    for (since, now, layer, effect, switch) in
        [(0, 9000, 0x11, 7, 7), (500, 1499, 0x11, 7, 7), (500, 1500, 0x10, 7, 7), (500, 1500, 0x11, 8, 7), (500, 1500, 0x11, 0, 0)]
    {
        assert!(!needless(since, now, layer, effect, switch), "{since} {now} {layer} {effect}");
    }
}

#[test]
fn a_changed_row_a_missing_one_and_another_image_are_refused() {
    let mut changed = table();
    changed.sites[0].bytes[1] ^= 1;
    assert_eq!(decode(&changed.sites[0]).unwrap_err().name(), "first-person-site-row");
    let mut short = table();
    short.sites.remove(0);
    assert_eq!(install_table(&short, 0, &short.image).unwrap_err().name(), "first-person-site-row");
    let table = table();
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(install_table(&table, 0, &other).unwrap_err().name(), "first-person-image-mismatch");
}

#[test]
fn the_stub_hands_the_view_on_and_goes_to_the_hook() {
    let code = stub(0x1122_3344_5566_7788);
    assert_eq!(code, [0x49, 0x89, 0xF1, 0x48, 0xB8, 0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11, 0xFF, 0xE0]);
}

fn told(toggle: bool, entered: Option<bool>) -> Told {
    Told { toggle, entered }
}

#[test]
fn the_key_enters_and_leaves_and_the_title_does_the_rest() {
    let mut view = View::REST;
    assert_eq!(view.step(true, false, THIRD, false), told(false, None));
    assert_eq!(view.step(true, false, THIRD, true), told(true, None));
    assert_eq!(view.step(true, false, FIRST_PERSON, false), told(false, Some(true)));
    assert_eq!(view.step(true, false, FIRST_PERSON, true), told(true, None));
    assert_eq!(view.step(true, false, THIRD, false), told(false, None));
    assert_eq!(view, View::REST);
}

#[test]
fn a_refused_press_is_told_once_and_not_repeated() {
    let mut view = View::REST;
    view.step(true, false, THIRD, true);
    assert_eq!(view.step(true, false, THIRD, false), told(false, Some(false)));
    assert_eq!(view.step(true, false, THIRD, false), told(false, None));
}

#[test]
fn switched_off_it_leaves_only_a_view_of_ours() {
    let mut view = View::REST;
    view.step(true, false, THIRD, true);
    // The title takes no press at first: asked again until it does.
    assert!(view.step(false, false, FIRST_PERSON, false).toggle);
    assert!(view.step(false, false, FIRST_PERSON, false).toggle);
    assert!(!view.step(false, false, THIRD, false).toggle);
    assert_eq!(view, View::REST);
    // The title's own first person, a phone's for one, is not ours to end.
    assert!(!view.step(false, false, FIRST_PERSON, false).toggle);
    assert!(!view.step(true, false, FIRST_PERSON, false).toggle);
    assert!(!view.step(false, false, FIRST_PERSON, false).toggle);
}

#[test]
fn the_titles_own_toggle_stands() {
    let mut view = View::REST;
    assert_eq!(view.step(true, true, THIRD, false), told(true, None));
    assert_eq!(view.step(true, true, THIRD, true), told(true, None), "one press, not two");
    assert_eq!(view.step(false, true, THIRD, false), told(true, None));
}

/// Memory with the bytes of every row, given back at the end.
struct FakeImage(usize);

impl FakeImage {
    const LEN: usize = 0x0600_0000;

    fn new(table: &SiteTable) -> FakeImage {
        // SAFETY: a fresh read-write allocation, larger than the last row.
        let base = unsafe { VirtualAlloc(std::ptr::null(), Self::LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            // SAFETY: inside the allocation.
            unsafe { std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), (base + row.rva.unwrap() as usize) as *mut u8, row.bytes.len()) };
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
        // SAFETY: the allocation of `new`.
        unsafe { VirtualFree(self.0 as *mut _, 0, MEM_RELEASE) };
    }
}

/// The one test of the shared state: the installation, then the hook over a
/// made-up view.
#[test]
fn off_the_title_answers_and_an_old_press_is_forgotten() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut wrong = table.image.clone();
    wrong.size = wrong.size.map(|size| size + 1);
    assert!(install_table(&table, image.0, &wrong).is_err());
    assert_eq!(image.at(0x42242de, 5), &row(&table, "toggle_query").bytes[..], "nothing written");
    install_table(&table, image.0, &table.image).unwrap();
    assert_eq!(ASKED.load(Ordering::Acquire), image.0 + 0x14c9a0);
    assert_eq!(lens::ENGINE.class.load(Ordering::Acquire), image.0 + 0x98c1590);
    assert_ne!(image.at(0xc6cb20, 5), &row(&table, "camera_hand_over").bytes[..]);
    assert_eq!(image.at(0xc6caf5, 6), &row(&table, "camera_class").bytes[..], "only read");
    let call = image.at(0x42242de, 5);
    let to = i32::from_le_bytes(call[1..].try_into().unwrap());
    let to = (image.0 + 0x42242de + 5).wrapping_add_signed(to as isize);
    // SAFETY: the stub just placed there.
    let placed = unsafe { std::slice::from_raw_parts(to as *const u8, 15) };
    assert_eq!((call[0], placed), (0xE8, &stub(toggle_query as *const () as usize)[..]));
    assert_eq!(install_table(&table, image.0, &table.image).unwrap_err().name(), "first-person-site-bytes");

    extern "system" fn title(count: u32, _pressed: usize, _action: u32) -> u8 {
        count as u8
    }
    ASKED.store(title as *const () as usize, Ordering::Release);
    let view = [0u8; 0x100];
    let ask = |count| toggle_query(count, 0, 0, view.as_ptr() as usize);
    assert!(!hub::first_person(), "the setting is off without a file");
    press();
    assert_eq!(PRESSED.load(Ordering::Acquire), 0, "off: the key does nothing");
    assert_eq!((ask(0), ask(1)), (0, 1));
    PRESSED.store(1, Ordering::Release);
    assert!(!take_press(1 + FRESH_MS + 1));
    assert_eq!(PRESSED.load(Ordering::Acquire), 0);
    PRESSED.store(1, Ordering::Release);
    assert!(take_press(1 + FRESH_MS) && !take_press(1 + FRESH_MS));
}
