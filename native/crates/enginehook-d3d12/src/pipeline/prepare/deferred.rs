//! Which creates of the title are answered "not yet".
//!
//! The title asks for some 50,000 pipelines and draws with a few thousand, so a
//! create may be answered "not yet" and made by the first draw that wants it,
//! which waits for it and is never left out. That is done only for a
//! create nobody waits for, of a pipeline an earlier session asked for, that
//! the driver has compiled ahead and that no session drew with. Everything
//! else is made at once: without a history that is every create.
//!
//! The adapter's seam `create/pipeline-deferred` runs the title's create
//! inside [`asked`]; the device's `0x2B0` slot asks [`not_yet`] once it has the
//! key of what is asked for, and answers `E_PENDING` with nothing written.

use std::cell::Cell;
use std::sync::OnceLock;

/// The device's answer "not yet": `E_PENDING`.
pub const NOT_YET: i32 = 0x8000_000Au32 as i32;

/// What earlier sessions on this PC left, by pipeline key. Read at the start,
/// the same for the whole session.
pub trait History: Send + Sync {
    /// Whether a session has ended with its use written down.
    fn any(&self) -> bool;
    /// Whether an earlier session asked for this pipeline and this driver has
    /// compiled it ahead of the game.
    fn prepared(&self, key: u128) -> bool;
    /// Whether an earlier session drew with it.
    fn drawn(&self, key: u128) -> bool;
}

static HISTORY: OnceLock<&'static dyn History> = OnceLock::new();

/// Gives the history, once, before the title's first create. Until then there
/// is none, and every create is made at once.
pub fn join(history: &'static dyn History) {
    let _ = HISTORY.set(history);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// Somebody waits for it, or a draw wants it.
    Now,
    MayWait,
    NotYet,
}

thread_local! {
    static ASKED: Cell<Asked> = const { Cell::new(Asked::Now) };
}

/// Runs `create`, the title's own create of one pipeline. `may_wait`: the
/// title posted it as a job and no draw wants it. Answers whether the device
/// said "not yet".
pub fn asked<R>(may_wait: bool, create: impl FnOnce() -> R) -> (R, bool) {
    let before = ASKED.replace(if may_wait { Asked::MayWait } else { Asked::Now });
    let answer = create();
    (answer, ASKED.replace(before) == Asked::NotYet)
}

/// Whether the create that runs on this thread, of the pipeline `key`, is to
/// be answered "not yet".
pub fn not_yet(key: u128) -> bool {
    let leave = leave(ASKED.get(), HISTORY.get().copied(), key);
    if leave {
        ASKED.set(Asked::NotYet);
    }
    leave
}

fn leave(asked: Asked, history: Option<&dyn History>, key: u128) -> bool {
    asked == Asked::MayWait && history.is_some_and(|h| h.any() && h.prepared(key) && !h.drawn(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Told {
        any: bool,
        prepared: bool,
        drawn: bool,
    }

    impl History for Told {
        fn any(&self) -> bool {
            self.any
        }
        fn prepared(&self, _: u128) -> bool {
            self.prepared
        }
        fn drawn(&self, _: u128) -> bool {
            self.drawn
        }
    }

    #[test]
    fn only_a_prepared_undrawn_pipeline_nobody_waits_for_is_left() {
        let mut left = Vec::new();
        for n in 0..16u32 {
            let bit = |at: u32| n >> at & 1 == 1;
            let told = Told { any: bit(0), prepared: bit(1), drawn: bit(2) };
            if leave(if bit(3) { Asked::MayWait } else { Asked::Now }, Some(&told), 7) {
                left.push(n);
            }
        }
        assert_eq!(left, [0b1011]);
        assert!(!leave(Asked::MayWait, None, 7), "without a history");
    }

    /// The one test that gives the process a history.
    #[test]
    fn the_answer_reaches_the_seam_and_no_other_create() {
        static TOLD: Told = Told { any: true, prepared: true, drawn: false };
        assert_eq!(asked(true, || not_yet(1)), (false, false), "no history");
        join(&TOLD);
        assert!(!not_yet(1), "outside a create of the title");
        assert_eq!(asked(true, || not_yet(1)), (true, true));
        assert_eq!(asked(false, || not_yet(1)), (false, false));
        // A create inside another has an answer of its own.
        assert_eq!(asked(true, || asked(false, || not_yet(1))), ((false, false), false));
        assert_eq!(asked(false, || asked(true, || not_yet(1))), ((true, true), false));
    }
}
