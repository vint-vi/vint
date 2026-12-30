//! The hooks. All but the text ones run on the title's update thread, from its
//! open Settings screen.

use std::collections::HashMap;
use std::ffi::{CString, c_char};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use enginehook_contract::refusal::stop;
use enginehook_settings::hub::title_menu;
use enginehook_settings::knobs::KNOBS;

use super::decode::{ManagerLayout, RowLayout, ScreenLayout, Tab, at_offset, keep_ours, members, read, step, write};
use super::{NOT_INSTALLED, SEAM, texts};

pub(super) static ROW_STATE: AtomicUsize = AtomicUsize::new(0);
/// Everything else, set before any byte is patched.
pub(super) static ENGINE: OnceLock<Engine> = OnceLock::new();

pub(super) struct Engine {
    pub add_tab: usize,
    pub text: usize,
    pub changed: usize,
    pub restore: usize,
    pub request: usize,
    /// The address of the open screen's global.
    pub screen: usize,
    pub tab: Tab,
    pub row: RowLayout,
    pub layout: ScreenLayout,
    pub manager: ManagerLayout,
    pub texts: HashMap<u32, Entry>,
}

fn engine() -> &'static Engine {
    ENGINE.get().unwrap_or_else(|| stop(SEAM, NOT_INSTALLED))
}

/// A row greyed by the title's own rule.
const GREYED: u8 = 1;
/// A row the title does not show.
const HIDDEN: u8 = 2;

/// The open screen's two wrappers.
struct Screen {
    at: *mut u8,
    layout: ScreenLayout,
}

impl Screen {
    fn open(engine: &Engine) -> Option<Screen> {
        // SAFETY: the title's own aligned pointer (row `open_screen`).
        let at = unsafe { (engine.screen as *const *mut u8).read_volatile() };
        (!at.is_null()).then_some(Screen { at, layout: engine.layout })
    }

    fn wrapper(&mut self, at: usize) -> &mut [u8] {
        // SAFETY: the live screen holds a whole wrapper there (row fields); the
        // caller is on the thread that owns it.
        unsafe { std::slice::from_raw_parts_mut(self.at.add(at), self.layout.wrapper_len) }
    }

    /// The setting whose value the screen's working wrapper keeps at `member`.
    fn setting(&self, member: usize) -> Option<usize> {
        at_offset(member.checked_sub(self.at as usize + self.layout.working + self.layout.collection)?)
    }

    fn working(&mut self, index: usize) -> u32 {
        let (at, collection) = (self.layout.working, self.layout.collection);
        read(self.wrapper(at), collection, index).unwrap_or_default()
    }

    fn opened_with(&mut self, index: usize) -> u32 {
        let (at, collection) = (self.layout.opened_with, self.layout.collection);
        read(self.wrapper(at), collection, index).unwrap_or_default()
    }

    /// Both wrappers get `value`: the screen sees nothing left to apply.
    fn put(&mut self, index: usize, value: u32) {
        let collection = self.layout.collection;
        for at in [self.layout.working, self.layout.opened_with] {
            write(self.wrapper(at), collection, index, value);
        }
    }

    /// The stored value goes on the screen, which shows it at its next tick.
    fn refresh(&mut self, index: usize) {
        let value = title_menu::value(index).unwrap_or_else(|| self.opened_with(index));
        self.put(index, value);
        // SAFETY: a byte of the live screen the engine sets for the same end.
        unsafe { self.at.add(self.layout.refresh).write(1) };
    }
}

/// The Display tab's own call, then ours beside it.
pub(super) extern "system" fn add_tab(screen: *mut u8, id: *const u32, name: u32, title: u32, layout: u32) {
    let engine = engine();
    // SAFETY: the engine's own function, the signature its callers use.
    let add: extern "system" fn(*mut u8, *const u32, u32, u32, u32) = unsafe { std::mem::transmute(engine.add_tab) };
    add(screen, id, name, title, layout);
    add(screen, &raw const engine.tab.id, engine.tab.name, engine.tab.title, layout);
}

/// The title's own answer, then what the table says.
pub(super) extern "system" fn row_state(row: *mut u8) -> u8 {
    let original = ROW_STATE.load(Ordering::Acquire);
    if original == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    // SAFETY: the detour stored the function as it was.
    let state: extern "system" fn(*mut u8) -> u8 = unsafe { std::mem::transmute(original) };
    let shown = state(row);
    let engine = engine();
    if let Some(mut screen) = Screen::open(engine) {
        // SAFETY: the engine's live row, on its own thread.
        unsafe { dress(row, &engine.row, &mut screen) };
    }
    shown
}

/// Texts, value and state of a row that is one of the tab's settings.
///
/// # Safety
/// `row` is a live row of the open screen.
unsafe fn dress(row: *mut u8, at: &RowLayout, screen: &mut Screen) {
    // SAFETY: the caller's; the fields are the row's (row fields), and a row's
    // member and its data live as long as the image.
    unsafe {
        let field = |offset: usize| row.add(offset);
        let member = field(at.member).cast::<*const u8>().read();
        if member.is_null() || field(at.state).read() == HIDDEN {
            return;
        }
        let data = member.add(at.member_data).cast::<*const u8>().read();
        let Some(index) = screen.setting(field(at.value).cast::<usize>().read()) else { return };
        if data.is_null() || data.add(at.name_hash).cast::<u32>().read() != KNOBS[index].hash {
            return;
        }
        if let Some(value) = title_menu::value(index) {
            screen.put(index, value);
        }
        if !title_menu::open(index) {
            field(at.state).write(GREYED);
        }
        let choice = KNOBS[index].kind.choice_of_bits(screen.working(index));
        field(at.title).cast::<u32>().write(texts::name_key(index));
        field(at.description).cast::<u32>().write(texts::about_key(index, choice));
    }
}

/// The user changed a row.
pub(super) extern "system" fn changed(at: *mut u8, member: *mut u8) -> u64 {
    let engine = engine();
    let mut screen = Screen { at, layout: engine.layout };
    if let Some(index) = screen.setting(member as usize) {
        let (from, to) = (screen.opened_with(index), screen.working(index));
        if let Some(choice) = step(KNOBS[index].kind, from, to) {
            title_menu::set(index, Some(choice));
        }
        screen.refresh(index);
    }
    // SAFETY: the engine's own function, the signature its one caller uses.
    let changed: extern "system" fn(*mut u8, *mut u8) -> u64 = unsafe { std::mem::transmute(engine.changed) };
    changed(at, member)
}

/// A row goes back to its default. Ours is the title's own value; a greyed row
/// stays.
pub(super) extern "system" fn restore(what: *const [usize; 3]) -> u64 {
    let engine = engine();
    // SAFETY: the reference the engine's caller made: three words.
    let value = unsafe { (*what)[2] };
    if let Some(mut screen) = Screen::open(engine)
        && let Some(index) = screen.setting(value)
    {
        title_menu::set(index, None);
        screen.refresh(index);
        return 1;
    }
    // SAFETY: the engine's own function, the signature its callers use.
    let restore: extern "system" fn(*const [usize; 3]) -> u64 = unsafe { std::mem::transmute(engine.restore) };
    restore(what)
}

/// Vtable slot +0x40 of the settings manager: a request of the title's own.
pub(super) extern "system" fn request(manager: *mut u8, asked: *mut u8) -> u64 {
    let engine = engine();
    if Screen::open(engine).is_some() {
        let (at, len) = (&engine.manager, engine.layout.wrapper_len);
        // SAFETY: the live manager and the wrapper its caller made for this call (the
        // screen's working one or a copy), on the caller's thread; sizes and places
        // are the rows'.
        unsafe {
            let wrapper = |offset: usize| std::slice::from_raw_parts(manager.add(offset), len);
            let waits = |flag: usize| manager.add(flag).read_volatile() != 0;
            let inside = (manager as usize..manager as usize + at.parked + len).contains(&(asked as usize));
            if !inside {
                keep_ours(
                    std::slice::from_raw_parts_mut(asked, len),
                    wrapper(at.current),
                    waits(at.queued_flag).then(|| wrapper(at.queued)),
                    waits(at.parked_flag).then(|| wrapper(at.parked)),
                    engine.layout.collection,
                );
            }
        }
    }
    // SAFETY: what the replaced `jmp` reached, same arguments.
    let request: extern "system" fn(*mut u8, *mut u8) -> u64 = unsafe { std::mem::transmute(engine.request) };
    request(manager, asked)
}

/// The settings of the tab the image offers, for the boot's log.
pub(super) fn count() -> usize {
    members().count()
}

/// A text entry as the engine's lookup returns one.
#[repr(C)]
pub(super) struct Entry {
    interface: &'static Interface,
    text: CString,
}

#[repr(C)]
struct Interface {
    /// Never called: the lookup's callers own no entry.
    drop: extern "system" fn(*const Entry) -> *const Entry,
    get: extern "system" fn(*const Entry, u8, *mut Text) -> u8,
    flags: [extern "system" fn(*const Entry) -> u8; 4],
}

/// What `get` fills: 24 bytes the caller cleared, then the text.
#[repr(C)]
pub(super) struct Text {
    pub cleared: [u64; 3],
    pub text: *const c_char,
}

static INTERFACE: Interface = Interface { drop: entry_drop, get: entry_get, flags: [entry_flag; 4] };

extern "system" fn entry_drop(entry: *const Entry) -> *const Entry {
    entry
}

extern "system" fn entry_get(entry: *const Entry, _variant: u8, out: *mut Text) -> u8 {
    // SAFETY: an entry of `Engine::texts`, kept for the whole run; `out` is
    // the caller's.
    unsafe { (*out).text = (*entry).text.as_ptr() };
    1
}

extern "system" fn entry_flag(_entry: *const Entry) -> u8 {
    0
}

impl Entry {
    pub(super) fn new(text: CString) -> Entry {
        Entry { interface: &INTERFACE, text }
    }

    #[cfg(test)]
    pub(super) fn ask(&self) -> (u8, *const c_char, [u8; 4]) {
        let mut out = Text { cleared: [0; 3], text: std::ptr::null() };
        let got = (self.interface.get)(self, 0, &raw mut out);
        (got, out.text, self.interface.flags.map(|flag| flag(self)))
    }
}

/// The title's text, else ours.
pub(super) extern "system" fn text(manager: *mut u8, key: u32, raw: u8, out: *mut u8) -> *const Entry {
    let engine = engine();
    // SAFETY: the engine's own function, the signature its two callers use.
    let text: extern "system" fn(*mut u8, u32, u8, *mut u8) -> *const Entry = unsafe { std::mem::transmute(engine.text) };
    let own = text(manager, key, raw, out);
    if !own.is_null() {
        return own;
    }
    let Some(entry) = engine.texts.get(&key) else {
        // A row of the tab may use a text nobody has: the log names the first.
        static SAID: AtomicU32 = AtomicU32::new(0);
        if key != 0 && SAID.load(Ordering::Relaxed) < 16 && Screen::open(engine).is_some() {
            SAID.fetch_add(1, Ordering::Relaxed);
            tracing::info!(key = format_args!("{key:#010x}"), "title-graphics-tab: no text for a key while Settings is open");
        }
        return own;
    };
    entry
}
