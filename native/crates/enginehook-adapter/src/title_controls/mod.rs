//! Seam `policy/title-controls`: a key gives one of the title's own controls
//! its value, where no pad button means only that control.
//!
//! Decision; the control manager's lock is held. The hook says the wanted values
//! through the engine's own function ("this control has this value in the next
//! frame", what the title's scripts call), then runs the engine's commit. The
//! engine makes the press and release edges, and a control the title has switched
//! off stays off.
//!
//! It also reads which pad button the title's current pad layout gives a few
//! controls: the player chooses that layout in the title, and it moves
//! reload, jump, sprint and crouch to other buttons. And it reads which
//! stick moves a few other controls, those the title turns on only for a
//! task of the hands: a control that is on says that the task is. A stick the
//! title wants turned is turned here, a step each frame ([`steer`]). It asks the
//! title whom it would switch to ([`partner`]). Last, two calls in the update of
//! the title's prompts tell which controls it offers on the screen ([`offered`]).

mod install;
mod offered;
mod on;
mod reel;
mod steer;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use enginehook_contract::refusal::{Refusal, stop};

pub use install::{audit, install, install_table};
pub use offered::{MOST_OFFERED, Offered, look_for, offered};
pub use on::{MOST_ASKED, ask, asked};
pub use reel::{HOLD, NO_ROD, TILT, TURN, asks as reel_asks, reel_with};
pub use steer::steer;

/// Seam of the commit call and of the functions the hook calls.
pub const SEAM: &str = "policy/title-controls";

enginehook_telemetry::counters! {
    pub SET_CALLS = "title-controls/set-calls";
}

const UNRESOLVED: Refusal = Refusal::new("title-controls-hook-without-install");

/// Most controls [`want`] takes of each kind.
pub const MOST: usize = 24;

/// The controls whose pad button [`buttons`] tells, by the hash of their name.
pub const WATCHED: usize = 5;

/// How the engine names a control: its place in the table and the manager's
/// generation.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ControlId {
    index: u16,
    generation: u8,
    zero: u8,
}

/// An unknown name is all zero.
type Find = extern "system" fn(usize, *mut ControlId, u32);
type Set = extern "system" fn(usize, *const ControlId, f32);

/// The image's addresses, set by `install` before any byte is patched.
pub(crate) struct Engine {
    pub(crate) manager: AtomicUsize,
    pub(crate) find: AtomicUsize,
    pub(crate) set: AtomicUsize,
    pub(crate) commit: AtomicUsize,
    pub(crate) reel_setting: AtomicUsize,
    pub(crate) partner: AtomicUsize,
}

pub(crate) static ENGINE: Engine = Engine {
    manager: AtomicUsize::new(0),
    find: AtomicUsize::new(0),
    set: AtomicUsize::new(0),
    commit: AtomicUsize::new(0),
    reel_setting: AtomicUsize::new(0),
    partner: AtomicUsize::new(0),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Names {
    all: [u32; MOST],
    count: usize,
}

impl Names {
    const NONE: Names = Names { all: [0; MOST], count: 0 };

    fn of(names: &[u32]) -> Names {
        let mut new = Names::NONE;
        for (to, &name) in new.all.iter_mut().zip(names) {
            *to = name;
        }
        new.count = names.len().min(MOST);
        new
    }

    fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.all[..self.count].iter().copied()
    }
}

#[derive(Clone, Copy)]
struct Wanted {
    pressed: Names,
    held_back: Names,
}

static WANTED: Mutex<Wanted> = Mutex::new(Wanted { pressed: Names::NONE, held_back: Names::NONE });

/// The names [`buttons`] is asked about, and the last answers.
static NAMES: [AtomicU32; WATCHED] = [const { AtomicU32::new(0) }; WATCHED];
static BUTTONS: [AtomicU32; WATCHED] = [const { AtomicU32::new(0) }; WATCHED];

/// From now on, every frame: `pressed` are controls held down, `held_back`
/// are kept at rest though a pad button of theirs is down.
pub fn want(pressed: &[u32], held_back: &[u32]) {
    let new = Wanted { pressed: Names::of(pressed), held_back: Names::of(held_back) };
    *WANTED.lock().unwrap_or_else(PoisonError::into_inner) = new;
}

/// Watches the pad buttons of these controls.
pub fn watch(names: [u32; WATCHED]) {
    for (to, name) in NAMES.iter().zip(names) {
        to.store(name, Ordering::Release);
    }
}

/// The title's code (`0x3000..`) of the pad button that each watched control
/// has in the player's pad layout; 0 while none was read.
pub fn buttons() -> [u32; WATCHED] {
    std::array::from_fn(|i| BUTTONS[i].load(Ordering::Acquire))
}

static PARTNER: AtomicU32 = AtomicU32::new(0);

/// The character the title would switch to, by the hash of the name, in the
/// last frame; 0: nobody, or not read yet.
pub fn partner() -> u32 {
    PARTNER.load(Ordering::Acquire)
}

/// The hook at the commit call.
pub extern "system" fn commit() {
    let engine = [&ENGINE.manager, &ENGINE.find, &ENGINE.set, &ENGINE.commit, &ENGINE.reel_setting, &ENGINE.partner]
        .map(|a| a.load(Ordering::Acquire));
    let [manager, find, set, commit, reel_setting, partner] = engine;
    if engine.contains(&0) {
        stop(SEAM, UNRESOLVED);
    }
    // SAFETY: `install` decoded the addresses from the verified rows of this
    // image; the signatures are those the engine's own callers use.
    let (find, set, commit, reel_setting, partner) = unsafe {
        (
            std::mem::transmute::<usize, Find>(find),
            std::mem::transmute::<usize, Set>(set),
            std::mem::transmute::<usize, extern "system" fn()>(commit),
            std::mem::transmute::<usize, reel::Setting>(reel_setting),
            std::mem::transmute::<usize, extern "system" fn() -> u32>(partner),
        )
    };
    let wanted = *WANTED.lock().unwrap_or_else(PoisonError::into_inner);
    let id = |name| {
        let mut id = ControlId::default();
        find(manager, &raw mut id, name);
        id
    };
    apply(&wanted, id, |id, value| set(manager, &raw const id, value));
    // SAFETY: as below.
    unsafe { on::read(manager, id) };
    // SAFETY: as below.
    unsafe { offered::read(manager, id) };
    // SAFETY: as below. The title asks for the setting each frame too, as long
    // as the rod is out.
    unsafe { reel::read(manager, id, || reel_setting()) };
    // SAFETY: as below.
    unsafe { steer::step(manager, id, |id, value| set(manager, &raw const id, value)) };
    PARTNER.store(partner(), Ordering::Release);
    static FRAMES: AtomicU32 = AtomicU32::new(0);
    if FRAMES.fetch_add(1, Ordering::Relaxed) % 32 == 0 {
        for (name, button) in NAMES.iter().zip(&BUTTONS) {
            let name = name.load(Ordering::Acquire);
            // SAFETY: the manager's lock is held and its control table is the
            // engine's own; `id` comes from the engine's lookup.
            let read = (name != 0).then(|| unsafe { pad_button(manager, id(name)) }).flatten();
            // A control without an active mapping now keeps its last button.
            if let Some(code) = read
                && button.swap(code, Ordering::AcqRel) != code
            {
                tracing::info!(name = format_args!("{name:#010x}"), code = format_args!("{code:#x}"), "title-controls: pad button of a control");
            }
        }
    }
    commit();
}

/// A held-back control is given its rest value first, so that one that is
/// pressed too ends up pressed.
fn apply(wanted: &Wanted, id: impl Fn(u32) -> ControlId, set: impl Fn(ControlId, f32)) {
    for (names, value) in [(&wanted.held_back, 0.0), (&wanted.pressed, 1.0)] {
        for name in names.iter() {
            let id = id(name);
            // Not in the title's table (yet): nothing to press.
            if id.index != 0 {
                enginehook_telemetry::count!(SET_CALLS);
                set(id, value);
            }
        }
    }
}

const CONTROL_COUNT: usize = 0x44;
const CONTROLS: usize = 0x48;
const CONTROL_SIZE: usize = 0x160;
/// A source that stands alone has this one beside it.
const NO_SOURCE: u32 = 0xF000;
const PAD_SOURCES: std::ops::Range<u32> = 0x3000..0x3010;
/// Left stick across and up, then the right one.
const STICK_SOURCES: std::ops::Range<u32> = 0x3010..0x3014;
const CONTROL_FLAGS: usize = 0x158;
/// The title reads this control now.
const CONTROL_ON: u8 = 2;
const MAPPING_ACTIVE: usize = 0x41;

/// Whether the control is on; one the title's table does not have is not.
///
/// # Safety
/// As [`pad_button`].
unsafe fn control_on(manager: usize, id: ControlId) -> bool {
    // SAFETY: the caller's; the flags are inside the control.
    unsafe { control(manager, id).is_some_and(|control| *((control + CONTROL_FLAGS) as *const u8) & CONTROL_ON != 0) }
}

/// The pad button of the control's active mapping.
///
/// # Safety
/// `manager` is the title's control manager (or a copy of its shape), under
/// its lock.
unsafe fn pad_button(manager: usize, id: ControlId) -> Option<u32> {
    // SAFETY: the caller's.
    unsafe { active_source(control(manager, id)?, |[one, other]| (PAD_SOURCES.contains(&one) && other == NO_SOURCE).then_some(one)) }
}

/// The stick axis of the active mapping of a control that is on.
///
/// # Safety
/// As [`pad_button`].
unsafe fn stick_axis(manager: usize, id: ControlId) -> Option<u32> {
    // SAFETY: the caller's; the flags are inside the control.
    unsafe {
        let control = control(manager, id)?;
        if *((control + CONTROL_FLAGS) as *const u8) & CONTROL_ON == 0 {
            return None;
        }
        active_source(control, |two| two.into_iter().find(|source| STICK_SOURCES.contains(source)))
    }
}

/// Where the control `id` is.
unsafe fn control(manager: usize, id: ControlId) -> Option<usize> {
    // SAFETY: the caller's: the table has the manager's count of controls.
    let (count, controls) =
        unsafe { (*((manager + CONTROL_COUNT) as *const u32), *((manager + CONTROLS) as *const usize)) };
    (controls != 0 && id.index != 0 && u32::from(id.index) < count)
        .then(|| controls + usize::from(id.index) * CONTROL_SIZE)
}

/// The first source `wanted` takes in the control's active mappings: a mapping
/// `{+0x10 sources, +0x41 active}` in the control's list `{+4 count, +8
/// mappings}`, sources `{+4 count, +8 of 12 bytes: source, second source}`.
unsafe fn active_source(control: usize, wanted: impl Fn([u32; 2]) -> Option<u32>) -> Option<u32> {
    // SAFETY: the caller's; every table is read inside its own count.
    unsafe {
        list::<usize>(control)
            .iter()
            .filter(|&&mapping| *((mapping + MAPPING_ACTIVE) as *const u8) == 1)
            .flat_map(|&mapping| list::<[u32; 3]>(*((mapping + 0x10) as *const usize)))
            .find_map(|&[one, other, _]| wanted([one, other]))
    }
}

/// The engine's array `{u32 capacity, u32 count, T* items}` at `at`.
unsafe fn list<'a, T>(at: usize) -> &'a [T] {
    // SAFETY: the caller's: `at` is such an array, or null.
    unsafe {
        if at == 0 {
            return &[];
        }
        let (count, items) = (*((at + 4) as *const u32), *((at + 8) as *const *const T));
        if items.is_null() { &[] } else { std::slice::from_raw_parts(items, count as usize) }
    }
}
