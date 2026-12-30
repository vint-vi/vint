//! The role sampler's close look at chosen title functions: where inside them
//! the running samples fall, by address of the image, and every function seen
//! under them, with no limit of rows.
//!
//! `ENGINEHOOK_SAMPLER_FOCUS` names the functions as ranges of the title image,
//! `start-end` in hex, separated by commas. It asks for two more files and
//! changes nothing else:
//!
//! - `profile-focus-addresses.tsv`: for each range, each address of it found on
//!   a running stack. `leaf` 1: the sample was at that instruction (the range's
//!   own time). `leaf` 0: the address is a return address less one, inside the
//!   call the thread was in (the time of what the range called there).
//! - `profile-focus-stacks.tsv`: the `own` and `inside` tables of
//!   `profile-stacks.tsv` over the stacks that pass through any range, whole.

use std::collections::BTreeMap;

/// The ranges `text` names: `start-end` pairs of hex numbers, `end` not
/// included; a pair that does not read, or is empty, is left out.
pub(super) fn ranges(text: &str) -> Vec<(u64, u64)> {
    let hex = |s: &str| u64::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok();
    text.split(',')
        .filter_map(|pair| {
            let (start, end) = pair.split_once('-')?;
            Some((hex(start)?, hex(end)?))
        })
        .filter(|(start, end)| start < end)
        .collect()
}

/// The range that holds `at`, by its start.
fn range_of(ranges: &[(u64, u64)], at: u64) -> Option<u64> {
    ranges.iter().find(|(start, end)| (*start..*end).contains(&at)).map(|(start, _)| *start)
}

/// Whether a stack passes through any range. `frames` are the stack's
/// addresses in the title image, innermost first, a return address less one;
/// `None` for a frame outside the image.
pub(super) fn through(ranges: &[(u64, u64)], frames: &[Option<u64>]) -> bool {
    frames.iter().flatten().any(|at| range_of(ranges, *at).is_some())
}

/// Samples by `(range start, address, leaf)`.
pub(super) type Addresses = BTreeMap<(u64, u64, bool), u64>;

/// Adds a stack seen `n` times: each of its frames inside a range, once.
pub(super) fn add(ranges: &[(u64, u64)], frames: &[Option<u64>], n: u64, into: &mut Addresses) {
    for (depth, at) in frames.iter().enumerate() {
        if let Some(at) = *at
            && let Some(start) = range_of(ranges, at)
        {
            *into.entry((start, at, depth == 0)).or_default() += n;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_read_as_hex_pairs_and_bad_ones_left_out() {
        assert_eq!(ranges("16ef290-16f2b5e, 0x3261fd0-0x326605b"), [(0x16ef290, 0x16f2b5e), (0x3261fd0, 0x326605b)]);
        assert_eq!(ranges("10-10,20-1f,zz-30,40"), []);
        assert_eq!(ranges(""), []);
    }

    #[test]
    fn a_stack_counts_once_per_frame_inside_a_range() {
        let r = [(0x100, 0x200), (0x300, 0x400)];
        let leaf = [Some(0x310), Some(0x150), None, Some(0x900)];
        let called = [None, Some(0x1ff), Some(0x200)];
        let outside = [Some(0x250), None];
        assert!(through(&r, &leaf) && through(&r, &called) && !through(&r, &outside));
        let mut found = Addresses::new();
        add(&r, &leaf, 3, &mut found);
        add(&r, &called, 2, &mut found);
        add(&r, &outside, 9, &mut found);
        add(&r, &leaf, 1, &mut found);
        let rows: Vec<_> = found.into_iter().collect();
        assert_eq!(rows, [((0x100, 0x150, false), 4), ((0x100, 0x1ff, false), 2), ((0x300, 0x310, true), 4)]);
    }
}
