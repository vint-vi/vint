//! Invariant checks for the diagnostic build: after a native create, view
//! write, copy or list, the host side is compared with the engine record and a
//! mismatch is an **error line with both sides**, never a silent fallback.
//!
//! The checks are cheap string comparisons and run only where a seam calls
//! them; nothing here is on the release hot path. A caller formats both sides
//! once and calls [`check`]. The first [`LOG_LIMIT`] mismatches log whole; the
//! rest still move the counter, so a systematic defect is counted and named
//! once instead of filling the log.

use std::sync::atomic::{AtomicU64, Ordering};

/// The mismatches that log a line; the counter keeps counting past it.
pub const LOG_LIMIT: u64 = 64;

static MISMATCHES: AtomicU64 = AtomicU64::new(0);

/// The mismatches this process saw, including the ones past [`LOG_LIMIT`].
pub fn mismatches() -> u64 {
    MISMATCHES.load(Ordering::Relaxed)
}

fn side(value: &str) -> String {
    let mut out = String::with_capacity(value.len().min(160));
    for ch in value.chars() {
        if out.len() >= 160 {
            out.push('~');
            break;
        }
        out.push(match ch {
            c if c.is_ascii_whitespace() || c.is_control() => '_',
            '=' => '_',
            c if c.is_ascii() => c,
            _ => '?',
        });
    }
    if out.is_empty() {
        out.push('-');
    }
    out
}

/// Compares the host side with the engine record. Returns `true` when equal.
///
/// On a mismatch the line carries both sides and the seam/kind/record, and the
/// counter moves. The caller does **not** fall back: a mismatch is a result the
/// next fix reads, not something a fallback may hide.
pub fn check(
    frame: u64,
    seam: &str,
    kind: &str,
    record_id: &str,
    expected: &str,
    actual: &str,
) -> bool {
    if expected == actual {
        return true;
    }
    let count = MISMATCHES.fetch_add(1, Ordering::Relaxed) + 1;
    if count <= LOG_LIMIT {
        tracing::error!(
            "enginehook invariant mismatch frame={frame} seam={} kind={} record={} expected={} actual={}",
            side(seam),
            side(kind),
            side(record_id),
            side(expected),
            side(actual),
        );
    } else if count == LOG_LIMIT + 1 {
        tracing::error!(
            "enginehook invariant mismatch: more than {LOG_LIMIT} this process; the counter keeps the total"
        );
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_equal_pair_is_not_a_mismatch() {
        let before = mismatches();
        assert!(check(1, "create/texture", "create-desc", "0x1", "a=1,b=2", "a=1,b=2"));
        assert_eq!(mismatches(), before);
    }

    #[test]
    fn a_differing_pair_moves_the_counter() {
        let before = mismatches();
        assert!(!check(2, "create/buffer", "create-desc", "0x2", "size=4096", "size=8192"));
        assert_eq!(mismatches(), before + 1);
    }

    #[test]
    fn a_side_is_one_token_with_equals_and_spaces_underscored() {
        assert_eq!(side("dim=3 w=640"), "dim_3_w_640");
        assert_eq!(side("a\tb\nc"), "a_b_c");
    }

    #[test]
    fn both_sides_are_one_token() {
        // The formatter is what the log line uses; the check must not panic on
        // a value with spaces, tabs or a newline.
        assert!(!check(
            3,
            "update/buffer",
            "descriptor",
            "0x3",
            "format 42\tflags 3",
            "format=42\nflags=4",
        ));
    }
}
