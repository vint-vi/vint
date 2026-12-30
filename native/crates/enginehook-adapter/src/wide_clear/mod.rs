//! The title's clear of the effects' visibility target, left out while the
//! target still holds the zero of an earlier clear, and the work that reads
//! the target, left out while it holds nothing but zero.
//!
//! One pass of the title clears the target and then draws the effects of the
//! frame into it; nothing else writes it. The pass begins by setting the
//! title's own two counts of effect draws to zero, so at that call they hold
//! what the pass before drew. A pass that found the set of effects empty and
//! counted no draw left the target as it was: zero.
//!
//! The title records its clear through a function that takes "clear or not"
//! as an argument and passes "not" itself when it runs twice in a frame. The
//! hook passes the same "not"; targets, barriers and list state are the
//! title's.
//!
//! Right after the pass the title sorts the screen's tiles by what the target
//! holds and shades the tiles that have an effect. With a target of zeros
//! there is no such tile, so the whole call is left out.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::sync::atomic::{AtomicU32, AtomicUsize};

pub use install::{audit, install, install_table};

/// Seam of the visibility target's clear.
pub const SEAM: &str = "policy/wide-clear";

enginehook_telemetry::counters! {
    // Clears the title recorded.
    pub CLEARED = "policy/wide-clear/cleared";
    // Clears left out.
    pub LEFT_OUT = "policy/wide-clear/left-out";
    // Passes that drew although the set was empty when they began.
    pub DRAWN_FROM_EMPTY = "policy/wide-clear/draws-from-an-empty-set";
    // Calls that read the target, made.
    pub READ = "policy/wide-clear/read";
    // Calls that read the target, left out because it held only zero.
    pub READ_LEFT_OUT = "policy/wide-clear/read-left-out";
}

/// Engine render target: its texture object.
const TARGET_TEXTURE: usize = 0x8;

/// The engine functions and globals (absolute), set by `install`.
static BEGIN: AtomicUsize = AtomicUsize::new(0);
static CLEAR: AtomicUsize = AtomicUsize::new(0);
static MAKE: AtomicUsize = AtomicUsize::new(0);
static READ_CALL: AtomicUsize = AtomicUsize::new(0);
static ENTRIES: AtomicUsize = AtomicUsize::new(0);
static DRAWN: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

static ZERO: Zero = Zero::new();

/// Which texture holds zero. The words are written by the thread that records
/// the pass, and by [`Zero::forget`] when the title makes the target again,
/// which it does while no pass is recorded.
struct Zero {
    /// The texture cleared last, 0 once something may have been drawn into it.
    texture: AtomicUsize,
    /// Effects in the set when the last pass began.
    effects: AtomicU32,
}

impl Zero {
    const fn new() -> Self {
        Self { texture: AtomicUsize::new(0), effects: AtomicU32::new(0) }
    }

    /// A pass begins with `effects` in the set; `drew` is what the title
    /// counted since the last one began. Returns how many effects the set had
    /// when that one began.
    fn begins(&self, drew: bool, effects: u32) -> u32 {
        let before = self.effects.swap(effects, Relaxed);
        if drew || before != 0 {
            self.texture.store(0, Relaxed);
        }
        before
    }

    /// Whether `texture` holds zero already at the title's clear of it.
    /// After this call it does, either way.
    fn clearing(&self, texture: usize) -> bool {
        self.texture.swap(texture, Relaxed) == texture && texture != 0
    }

    /// Whether the target holds only zero once the pass is over: it was zero
    /// at the pass's clear, the set was empty when the pass began, and the
    /// title counted no draw since (`drew`).
    fn still(&self, drew: bool) -> bool {
        !drew && self.effects.load(Relaxed) == 0 && self.texture.load(Relaxed) != 0
    }

    /// The target is made again: its content is unknown.
    fn forget(&self) {
        self.texture.store(0, Relaxed);
    }
}

/// Reads the 32-bit global whose address `install` put in `slot`.
fn global(slot: &AtomicUsize) -> u32 {
    // SAFETY: a verified global of the loaded image, stored before the calls
    // were redirected.
    unsafe { (slot.load(Relaxed) as *const u32).read_volatile() }
}

/// Whether the title counted an effect draw since it last set its counts to 0.
fn drew() -> bool {
    DRAWN.iter().any(|count| global(count) != 0)
}

type Pass = extern "system" fn(usize, usize, usize, usize) -> usize;
type Clear = extern "system" fn(usize, u32, *const usize, usize, u8, u8, u8) -> usize;

/// The hook at the start of the pass, where the title sets its counts of
/// effect draws to zero.
extern "system" fn pass_begins(a1: usize, a2: usize, a3: usize, a4: usize) -> usize {
    let drew = drew();
    let effects_before = ZERO.begins(drew, global(&ENTRIES));
    if effects_before == 0 && drew {
        enginehook_telemetry::count!(DRAWN_FROM_EMPTY);
    }
    // SAFETY: `install` stored the verified call's target before it patched it.
    let run = unsafe { std::mem::transmute::<usize, Pass>(BEGIN.load(Acquire)) };
    run(a1, a2, a3, a4)
}

/// The hook at the call that binds the target and clears it (`colour`, 1).
extern "system" fn bind_and_clear(
    list: usize,
    count: u32,
    targets: *const usize,
    depth: usize,
    colour: u8,
    clear_depth: u8,
    read_only: u8,
) -> usize {
    // SAFETY: the title's array of one target, null when it has none.
    let texture = match unsafe { targets.read() } {
        0 => 0,
        // SAFETY: a live render target of the title.
        target => unsafe { ((target + TARGET_TEXTURE) as *const usize).read() },
    };
    let holds_zero = ZERO.clearing(texture);
    let leave_out = holds_zero && enginehook_telemetry::ab_on!("wide-clear", true);
    if leave_out {
        enginehook_telemetry::count!(LEFT_OUT);
    } else {
        enginehook_telemetry::count!(CLEARED);
    }
    // SAFETY: as in `pass_begins`; the title's own arguments, with the "no
    // clear" it passes itself in its other branch.
    let run = unsafe { std::mem::transmute::<usize, Clear>(CLEAR.load(Acquire)) };
    run(list, count, targets, depth, if leave_out { 0 } else { colour }, clear_depth, read_only)
}

/// The hook in the function that makes the target.
extern "system" fn target_made(a1: usize, a2: usize, a3: usize, a4: usize) -> usize {
    ZERO.forget();
    // SAFETY: as in `pass_begins`.
    let run = unsafe { std::mem::transmute::<usize, Pass>(MAKE.load(Acquire)) };
    run(a1, a2, a3, a4)
}

/// The hook at the call, right after the pass, of the work that reads the
/// target. The title uses no result of it.
extern "system" fn target_read(a1: usize, a2: usize, a3: usize, a4: usize) -> usize {
    if ZERO.still(drew()) && enginehook_telemetry::ab_on!("wide-clear-readers", true) {
        enginehook_telemetry::count!(READ_LEFT_OUT);
        return 0;
    }
    enginehook_telemetry::count!(READ);
    // SAFETY: as in `pass_begins`.
    let run = unsafe { std::mem::transmute::<usize, Pass>(READ_CALL.load(Acquire)) };
    run(a1, a2, a3, a4)
}
