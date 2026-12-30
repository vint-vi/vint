//! The hooks on a screen of the title's shape, with its functions stood in for.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use enginehook_settings::hub;
use enginehook_settings::knobs::{KNOBS, by_key};

use super::super::decode::*;
use super::super::hooks::{self, ENGINE, Engine, Entry, ROW_STATE};
use super::super::texts;
use super::{AT, table};

static SCREEN: AtomicUsize = AtomicUsize::new(0);
static STATE: AtomicU8 = AtomicU8::new(0);
static CALLS: Mutex<Vec<(&str, usize)>> = Mutex::new(Vec::new());

fn called(what: &'static str, with: usize) {
    CALLS.lock().unwrap().push((what, with));
}

fn calls() -> Vec<(&'static str, usize)> {
    std::mem::take(&mut CALLS.lock().unwrap())
}

extern "system" fn title_add_tab(_screen: *mut u8, id: *const u32, _name: u32, _title: u32, layout: u32) {
    // SAFETY: the hook's caller and the hook pass a live id.
    called("tab", unsafe { *id } as usize + layout as usize);
}

extern "system" fn title_state(row: *mut u8) -> u8 {
    let state = STATE.load(Ordering::Relaxed);
    // SAFETY: a test row, large enough.
    unsafe { row.add(0x38).write(state) };
    u8::from(state != 2)
}

extern "system" fn title_changed(_screen: *mut u8, member: *mut u8) -> u64 {
    called("changed", member as usize);
    0
}

extern "system" fn title_restore(what: *const [usize; 3]) -> u64 {
    // SAFETY: the test's three words.
    called("restore", unsafe { (*what)[2] });
    0
}

extern "system" fn title_request(_manager: *mut u8, _asked: *mut u8) -> u64 {
    called("request", 0);
    1
}

static TITLES_TEXT: u64 = 0;

extern "system" fn title_text(_manager: *mut u8, key: u32, _raw: u8, _out: *mut u8) -> *const Entry {
    if key == 5 { (&raw const TITLES_TEXT).cast() } else { std::ptr::null() }
}

fn engine() -> Engine {
    let table = table();
    let rows: Vec<_> = table.sites.iter().map(|row| decode(row).unwrap().what).collect();
    let tab = super::tab();
    let mut engine = Engine {
        add_tab: title_add_tab as *const () as usize,
        text: title_text as *const () as usize,
        changed: title_changed as *const () as usize,
        restore: title_restore as *const () as usize,
        request: title_request as *const () as usize,
        screen: (&raw const SCREEN) as usize,
        tab,
        row: RowLayout { title: 0, description: 0, state: 0, member: 0, member_data: 0, name_hash: 0, value: 0 },
        layout: ScreenLayout { working: 0, opened_with: 0, refresh: 0, collection: 0, wrapper_len: 0 },
        manager: ManagerLayout { current: 0, queued: 0, queued_flag: 0, parked: 0, parked_flag: 0 },
        texts: texts::all(&tab).into_iter().map(|(key, text)| (key, Entry::new(text))).collect(),
    };
    for what in rows {
        match what {
            What::RowState(row) => engine.row = row,
            What::Screen { layout, .. } => engine.layout = layout,
            What::RequestThunk { manager, .. } => engine.manager = manager,
            What::Redirect { .. } => {}
        }
    }
    engine
}

/// The title's Settings screen, in memory of ours.
struct Fake {
    screen: Vec<u64>,
}

impl Fake {
    fn at(&mut self) -> *mut u8 {
        self.screen.as_mut_ptr().cast()
    }

    /// The setting's place in the working wrapper, or the one opened with.
    fn place(&mut self, wrapper: usize, index: usize) -> *mut u32 {
        // SAFETY: inside the screen's own bytes.
        unsafe { self.at().add(wrapper + AT + KNOBS[index].offset as usize).cast() }
    }

    fn values(&mut self, index: usize) -> (u32, u32) {
        // SAFETY: as above; the members used here are aligned.
        unsafe { (*self.place(0x10, index), *self.place(0x708, index)) }
    }

    fn set_both(&mut self, index: usize, value: u32) {
        for wrapper in [0x10, 0x708] {
            // SAFETY: as above.
            unsafe { self.place(wrapper, index).write(value) };
        }
    }

    /// The user moves the row to `value`.
    fn change(&mut self, index: usize, value: u32) {
        let place = self.place(0x10, index);
        // SAFETY: as above.
        unsafe { place.write(value) };
        hooks::changed(self.at(), place.cast());
    }

    /// The row as the title refreshes it: state, name key, description key.
    fn row(&mut self, index: usize, hash: u32) -> (u8, u32, u32) {
        let mut data = [0_u32; 8];
        data[6] = hash;
        let member = [0, data.as_ptr() as usize];
        let mut row = [0_usize; 16];
        row[8] = member.as_ptr() as usize;
        row[10] = self.place(0x10, index) as usize;
        let at = row.as_mut_ptr().cast::<u8>();
        hooks::row_state(at);
        // SAFETY: fields of the test row.
        unsafe { (*at.add(0x38), *at.add(0x1C).cast::<u32>(), *at.add(0x20).cast::<u32>()) }
    }
}

#[test]
fn the_screen_and_the_stored_value_are_one() {
    let folder = tempfile::tempdir().expect("a folder");
    hub::init(folder.path().join("settings.ini"));
    assert!(ENGINE.set(engine()).is_ok());
    ROW_STATE.store(title_state as *const () as usize, Ordering::Release);
    let [trees, rt, locked, vsync] = ["trees", "rt_sun", "textures", "vertical_sync"].map(|key| by_key(key).unwrap());

    // The text hooks: the title's own first, then ours, then nothing.
    let text = |key| hooks::text(std::ptr::null_mut(), key, 0, std::ptr::null_mut());
    assert_eq!(text(5).cast::<u64>(), &raw const TITLES_TEXT);
    assert!(!text(texts::name_key(trees)).is_null());
    assert!(text(6).is_null());

    let mut fake = Fake { screen: vec![0; 0x2000 / 8] };
    let display = 7_u32;
    hooks::add_tab(fake.at(), &raw const display, 1, 2, 100);
    assert_eq!(calls(), [("tab", 107), ("tab", super::tab().id as usize + 100)]);
    // Closed: a row is the title's alone.
    assert_eq!(fake.row(trees, KNOBS[trees].hash), (0, 0, 0));
    SCREEN.store(fake.at() as usize, Ordering::Release);

    // An open row, one that does nothing, one another setting decides.
    fake.set_both(trees, 2);
    assert_eq!(fake.row(trees, KNOBS[trees].hash), (0, texts::name_key(trees), texts::about_key(trees, None)));
    assert_eq!(fake.row(locked, KNOBS[locked].hash).0, 1);
    assert_eq!(fake.row(vsync, KNOBS[vsync].hash).0, 1);
    // Another member at the same place is not ours; a hidden row stays hidden.
    assert_eq!(fake.row(trees, 1), (0, 0, 0));
    STATE.store(2, Ordering::Relaxed);
    assert_eq!(fake.row(trees, KNOBS[trees].hash), (2, 0, 0));
    STATE.store(0, Ordering::Relaxed);

    // A change is stored and both wrappers hold it; the rows refresh.
    fake.change(trees, 1);
    assert_eq!((hub::settings().title[trees], fake.values(trees)), (Some(1), (1, 1)));
    // SAFETY: inside the test screen.
    assert_eq!(unsafe { *fake.at().add(0x1B8C) }, 1);
    let place = fake.place(0x10, trees) as usize;
    assert_eq!(calls(), [("changed", place)]);
    // Past the last level nothing changes.
    fake.change(trees, 3);
    fake.change(trees, 4);
    assert_eq!((hub::settings().title[trees], fake.values(trees)), (Some(3), (3, 3)));
    // A locked row keeps its value, whoever writes it.
    fake.set_both(locked, 2);
    fake.change(locked, 0);
    assert_eq!((hub::settings().title[locked], fake.values(locked)), (None, (2, 2)));
    calls();

    // The title's request never carries a member of the tab.
    let mut manager = vec![0_u64; 0x2490 / 8];
    let (at, asked) = (manager.as_mut_ptr().cast::<u8>(), fake.at().wrapping_add(0x10));
    // SAFETY: the current wrapper's member in the test manager.
    unsafe { at.add(0x848 + AT + KNOBS[rt].offset as usize).write(1) };
    fake.set_both(rt, 3);
    assert_eq!(hooks::request(at, asked), 1);
    assert_eq!((fake.values(rt), calls()), ((1, 3), vec![("request", 0)]));

    // Changed in F10 or the launcher: the row shows it.
    hub::title_menu::set(rt, Some(2));
    fake.row(rt, KNOBS[rt].hash);
    assert_eq!(fake.values(rt), (2, 2));

    // Restore: ours goes back to the title, a locked one stays, others are the title's.
    fake.set_both(locked, 2);
    let restore = |place: usize| {
        let what = [0, 0, place];
        hooks::restore(&raw const what)
    };
    restore(place);
    restore(fake.place(0x10, locked) as usize);
    assert_eq!((hub::settings().title[trees], fake.values(locked), calls()), (None, (2, 2), vec![]));
    let other = fake.at() as usize + 0x10 + AT + 0x20;
    restore(other);
    assert_eq!(calls(), [("restore", other)]);
    SCREEN.store(0, Ordering::Release);
}
