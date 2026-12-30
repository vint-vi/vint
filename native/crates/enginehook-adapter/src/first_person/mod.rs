//! Seam `policy/first-person`: a key of the player's switches the title's own
//! first person view, on foot and in vehicles.
//!
//! The title has the whole view and no input for it. Its view update asks each
//! frame whether the toggle was pressed; the call that asks comes here, and a
//! press of our key makes the answer yes. What follows is the title's own: when
//! it may not enter, its fade, its camera in a vehicle, what it hides of the
//! player, and the distance it goes back to. How wide the view sees is changed
//! in the frame's own copy of the camera ([`lens`]); the black of a switch is left
//! out where nothing switches ([`flash`]).

mod flash;
mod install;
mod lens;
#[cfg(test)]
mod tests;
mod view;

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Instant;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_settings::hub;

use view::{Told, View};

pub use install::{audit, install, install_table};

/// Seam of the first person view.
pub const SEAM: &str = "policy/first-person";

const NOT_INSTALLED: Refusal = Refusal::new("first-person-hook-without-install");

/// The title's view object: its state, and why it does not enter.
const STATE: usize = 0x98;
const REFUSED_NOW: usize = 0xD3;
const REFUSED_BY_PLAYER: usize = 0xDE;
const FORCED: usize = 0xD6;

/// A press waits this long for an update of the view: one from before a pause
/// or a loading screen is forgotten.
const FRESH_MS: u64 = 500;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);
/// When the key went down, in milliseconds from 1; 0: no press waits.
static PRESSED: AtomicU64 = AtomicU64::new(0);

static VIEW: Mutex<View> = Mutex::new(View::REST);
/// [`VIEW`] follows something: read before its lock is taken.
static FOLLOWS: AtomicBool = AtomicBool::new(false);

/// The title's "was this action pressed", set by `install`.
static ASKED: AtomicUsize = AtomicUsize::new(0);

fn now_ms() -> u64 {
    START.elapsed().as_millis() as u64 + 1
}

/// The key went down.
pub fn press() {
    if hub::first_person() {
        PRESSED.store(now_ms(), Ordering::Release);
    }
}

/// Takes the press that waits, if it is not too old at `now`.
fn take_press(now: u64) -> bool {
    PRESSED.load(Ordering::Relaxed) != 0
        && now.saturating_sub(PRESSED.swap(0, Ordering::AcqRel)) <= FRESH_MS
}

/// In place of the view update's question about the toggle, on the title's
/// thread; `view` is the object it updates.
extern "system" fn toggle_query(count: u32, pressed: usize, action: u32, view: usize) -> u8 {
    let asked = ASKED.load(Ordering::Acquire);
    if asked == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    // SAFETY: the function this call named, with the call's own arguments.
    let title = unsafe { std::mem::transmute::<usize, extern "system" fn(u32, usize, u32) -> u8>(asked) }(count, pressed, action) != 0;
    let on = hub::first_person();
    if !on && !FOLLOWS.load(Ordering::Relaxed) {
        return u8::from(title);
    }
    let now = now_ms();
    let key = take_press(now);
    // SAFETY: a field of the object the title updates on this thread.
    let state = unsafe { ((view + STATE) as *const u32).read() };
    let told = {
        let mut held = VIEW.lock().unwrap_or_else(PoisonError::into_inner);
        let told = held.step(on, title, state, key);
        FOLLOWS.store(*held != View::REST, Ordering::Relaxed);
        flash::follow(held.ours, now);
        told
    };
    if key || told.entered.is_some() {
        // SAFETY: as above.
        let why = [REFUSED_NOW, REFUSED_BY_PLAYER, FORCED].map(|at| unsafe { ((view + at) as *const u8).read() });
        say(told, state, why);
    }
    u8::from(told.toggle)
}

/// One line for a press, and one for what the title did with it.
#[cold]
fn say(told: Told, state: u32, [now, player, forced]: [u8; 3]) {
    if let Some(entered) = told.entered {
        tracing::info!(entered, now, player, forced, "first-person: the title's answer to the key");
    }
    if told.toggle {
        tracing::info!(state, "first-person: the key asks for the title's toggle");
    }
}
