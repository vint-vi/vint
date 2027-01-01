// VINT, 2027-01-01. Keep the main menu waiting while pipelines are prepared.
//! The main menu takes no input while pipelines are still being prepared.
//!
//! Most of the preparation is over before the title starts. What is left for
//! the running game (pipelines the last session met first, compiles of the
//! title's own) is counted here by the renderer, and the input thread asks once
//! a poll whether the title may have its input ([`poll`]).
//!
//! The title gets its input back for the rest of the session ([`Ended`]) when
//! nothing is left, when the player holds the skip key or button for
//! [`SKIP_MS`], when nothing has moved for [`STALL_MS`], or when the menu is
//! gone. Without a renderer that reports ([`watch`]) nothing is ever held, so a
//! failed preparation cannot lock anyone out.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

/// How long the skip key or button is held. A tap would be one meant for the
/// pictures before the menu.
pub const SKIP_MS: u64 = 1_000;
/// Without any progress for this long the wait ends by itself.
pub const STALL_MS: u64 = 60_000;
/// Nothing may be left for this long: the title asks for pipelines in bursts.
const QUIET_MS: u64 = 500;

/// What the renderer does now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// The title shows its own frames: loading is over.
    pub shown: bool,
    /// The driver compiles something now.
    pub compiling: bool,
}

/// Why the title has its input again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Prepared,
    Skipped,
    Stalled,
    LeftTheMenu,
}

/// One poll of the input thread.
#[derive(Clone, Copy, Debug, Default)]
struct Look {
    now: u64,
    menu: bool,
    skip: bool,
    compiling: bool,
    done: u64,
    total: u64,
}

#[derive(Clone, Copy, Debug)]
struct Holding {
    /// The last time the count or the compiling changed.
    moved: u64,
    seen: (u64, u64, bool),
    idle_since: Option<u64>,
    skip_since: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default)]
enum Hold {
    /// The main menu has not been there yet.
    #[default]
    Before,
    Holding(Holding),
    Over(Ended),
}

impl Hold {
    fn look(&mut self, look: Look) {
        let busy = look.compiling || look.done < look.total;
        let seen = (look.done, look.total, look.compiling);
        match self {
            Hold::Over(_) => {}
            Hold::Before if !look.menu => {}
            Hold::Before if !busy => *self = Hold::Over(Ended::Prepared),
            Hold::Before => *self = Hold::Holding(Holding { moved: look.now, seen, idle_since: None, skip_since: None }),
            Hold::Holding(holding) => {
                let since = |at: &mut Option<u64>, on: bool| {
                    *at = on.then(|| at.unwrap_or(look.now));
                    at.map_or(0, |at| look.now.saturating_sub(at))
                };
                let skipped = since(&mut holding.skip_since, look.skip) >= SKIP_MS;
                let quiet = since(&mut holding.idle_since, !busy) >= QUIET_MS;
                if holding.seen != seen {
                    (holding.seen, holding.moved) = (seen, look.now);
                }
                let stalled = look.now.saturating_sub(holding.moved) >= STALL_MS;
                let ended = match () {
                    () if !look.menu => Ended::LeftTheMenu,
                    () if quiet => Ended::Prepared,
                    () if skipped => Ended::Skipped,
                    () if stalled => Ended::Stalled,
                    () => return,
                };
                *self = Hold::Over(ended);
            }
        }
    }

    const fn holds(&self) -> bool {
        matches!(self, Hold::Holding(_))
    }
}

static WATCH: OnceLock<fn() -> Work> = OnceLock::new();
static HOLD: Mutex<Hold> = Mutex::new(Hold::Before);
static HELD: AtomicBool = AtomicBool::new(false);
static OFF: AtomicBool = AtomicBool::new(false);
static BY_PAD: AtomicBool = AtomicBool::new(false);
static TOTAL: AtomicU64 = AtomicU64::new(0);
static DONE: AtomicU64 = AtomicU64::new(0);

/// The renderer reports from now on.
pub fn watch(work: fn() -> Work) {
    let _ = WATCH.set(work);
}

/// `n` more pipelines are to be prepared.
pub fn queue(n: u64) {
    TOTAL.fetch_add(n, Relaxed);
}

/// One of them is settled: made, left alone or refused.
pub fn settled() {
    DONE.fetch_add(1, Relaxed);
}

/// A run without a player (a benchmark, a replay) never waits.
pub fn turn_off() {
    OFF.store(true, Relaxed);
}

/// Whether the title gets no input now.
#[inline]
pub fn held() -> bool {
    HELD.load(Relaxed)
}

/// Whether the player's hands are on a pad: the on-screen display names the
/// skip of the device in use.
pub fn note_pad(used: bool) {
    BY_PAD.store(used, Relaxed);
}

/// See [`note_pad`].
pub fn by_pad() -> bool {
    BY_PAD.load(Relaxed)
}

/// Settled and queued pipelines.
pub fn progress() -> (u64, u64) {
    // The smaller one first: it never passes the other.
    let done = DONE.load(Relaxed);
    (done, TOTAL.load(Relaxed).max(done))
}

/// Once a poll, at `now` ms. `menu`: the main menu is up; `skip`: the skip key
/// or button is down. Answers [`held`].
pub fn poll(now: u64, menu: bool, skip: bool) -> bool {
    let mut hold = HOLD.lock().unwrap_or_else(PoisonError::into_inner);
    if matches!(*hold, Hold::Over(_)) {
        return false;
    }
    let Some(work) = WATCH.get().filter(|_| !OFF.load(Relaxed)).map(|work| work()) else {
        HELD.store(false, Relaxed);
        return false;
    };
    let (done, total) = progress();
    let before = hold.holds();
    hold.look(Look { now, menu: menu && work.shown, skip, compiling: work.compiling, done, total });
    let holds = hold.holds();
    HELD.store(holds, Relaxed);
    match *hold {
        Hold::Holding(_) if !before => tracing::info!(done, total, compiling = work.compiling, "main menu: input waits for the pipelines"),
        Hold::Over(why) => tracing::info!(?why, waited = before, done, total, "main menu: the title has its input"),
        _ => {}
    }
    holds
}

#[cfg(test)]
#[path = "menu_hold_tests.rs"]
mod tests;
