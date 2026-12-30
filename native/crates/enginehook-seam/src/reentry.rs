//! Seam re-entry detection: one depth per **entry key** on each thread.
//!
//! A seam handler can run engine code (a trampoline to the engine's own code,
//! a node builder, a create), and that engine call can land back in the **same
//! entry on the same thread**. That is a shape the contract does not model, so
//! it is a named refusal: `seam-reentry`, and the product stops.
//!
//! The key is the concrete entry, not the seam family: a normal call from one
//! entry (`renderer_init`) into another (`content_pass`) on the same thread is
//! **not** a re-entry. The wiring passes the entry's site name.
//!
//! The guard is RAII, so the depth is decremented on every return path,
//! including an unwinding panic. The cost on the hot path is one thread-local
//! lookup and a linear scan of the (few) entries live on the thread.
//!
//! ```
//! fn handler() {
//!     let _entry = enginehook_seam::reentry::enter("example-entry");
//!     // ... the entry body, including any engine call inside it.
//! }
//! ```

use std::cell::RefCell;

use enginehook_contract::refusal::{Refusal, Value, stop_with};

/// The named refusal for the same entry entered twice on one thread.
pub const SEAM_REENTRY: Refusal = Refusal::new("seam-reentry");

thread_local! {
    /// `(key, depth)` for the entries live on this thread. Linear on purpose: a
    /// thread nests only a handful of entries, and a scan of a few `&'static
    /// str` pointers is cheaper than a hash.
    static DEPTHS: RefCell<Vec<(&'static str, u32)>> = const { RefCell::new(Vec::new()) };
}

/// One entry. Dropping it leaves the entry.
#[must_use = "the guard holds the entry's depth; bind it for the length of the handler"]
pub struct Entry {
    key: &'static str,
    /// The depth this entry made: `1` is the outermost call of the entry on
    /// this thread.
    pub depth: u32,
}

impl Drop for Entry {
    fn drop(&mut self) {
        DEPTHS.with(|depths| {
            let mut depths = depths.borrow_mut();
            if let Some((_, depth)) = depths.iter_mut().find(|(key, _)| *key == self.key) {
                *depth = depth.saturating_sub(1);
            }
        });
    }
}

/// Enters `key` on this thread. The key is the concrete entry (its site name),
/// never the seam family. The returned guard must live for the entry's whole
/// body; dropping it (or unwinding past it) leaves the entry. Entering the
/// same key again on this thread is `seam-reentry`: the product stops.
pub fn enter(key: &'static str) -> Entry {
    let depth = DEPTHS.with(|depths| {
        let mut depths = depths.borrow_mut();
        match depths.iter_mut().find(|(id, _)| *id == key) {
            Some((_, depth)) => {
                *depth = depth.saturating_add(1);
                *depth
            }
            None => {
                depths.push((key, 1));
                1
            }
        }
    });
    let entry = Entry { key, depth };
    if depth > 1 {
        // The guard exists before the stop, so the unwind releases the depth.
        stop_with(key, SEAM_REENTRY, &[("depth", Value::U(u64::from(depth)))]);
    }
    entry
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    const RENDERER: &str = "rage_ui_enginehook_test_family_renderer_init";
    const CONTENT: &str = "rage_ui_enginehook_test_family_content_pass";
    const LUT: &str = "rage_gfx_enginehook_test_family_lut_init";

    /// One entry calling another entry (same family or not) is the normal
    /// shape: each key has its own depth.
    #[test]
    fn another_entry_is_not_a_reentry() {
        let renderer = enter(RENDERER);
        assert_eq!(renderer.depth, 1);
        let content = enter(CONTENT);
        assert_eq!(content.depth, 1, "a different entry has its own depth");
        let lut = enter(LUT);
        assert_eq!(lut.depth, 1, "another family too");
        drop((content, lut));
        drop(renderer);
        assert_eq!(enter(RENDERER).depth, 1, "the depth is released with the guard");
    }

    /// The same entry re-entering stops with `seam-reentry`; the unwind leaves
    /// the guards, so the outer entry is intact and the key is reusable.
    #[test]
    fn the_same_entry_stops() {
        const KEY: &str = "rage_ui_enginehook_test_stop_renderer_init";
        let outer = enter(KEY);
        let stopped = catch_unwind(AssertUnwindSafe(|| {
            let _ = enter(KEY);
        }));
        let payload = stopped.expect_err("re-entry stops the entry");
        let line = payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default();
        assert!(line.contains("refusal=seam-reentry"), "the stop names the refusal: {line}");
        assert_eq!(outer.depth, 1);
        drop(outer);
        assert_eq!(enter(KEY).depth, 1, "the unwound re-entry released its depth");
    }

    /// The depth is released when the handler unwinds: a panic between entry
    /// and return must not leave the entry at depth 1 for the next call.
    #[test]
    fn an_unwinding_handler_releases_the_depth() {
        const KEY: &str = "rage_ui_enginehook_test_unwind_content_pass";
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _inner = enter(KEY);
            panic!("the entry body unwinds");
        }));
        assert_eq!(enter(KEY).depth, 1, "the unwound entry released its depth");
    }
}
