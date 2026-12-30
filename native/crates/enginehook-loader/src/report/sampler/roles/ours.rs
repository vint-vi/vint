//! The role sampler's close look at functions of this program: where inside
//! them the running samples fall, by address of the image, with the source
//! line the symbols give for it.
//!
//! The items of `ENGINEHOOK_SAMPLER_FOCUS` that are no range of the title's
//! image ([`super::focus`]) name them, each by a part of the function's name
//! (`descriptors::walk::walk`). They ask for one more file and change nothing
//! else:
//!
//! - `profile-ours-addresses.tsv`: each address of such a function found on a
//!   running stack. `leaf` 1: the sample was at that instruction. `leaf` 0: a
//!   return address less one, inside the call the thread was in. `address`
//!   counts from the image's start: it stays valid for the same program file.
//!   `line` is the function's own line; where the compiler put another
//!   function's code there, `llvm-symbolizer --relative-address` over the same
//!   program file and its symbols names the whole chain.
//!
//! A processor that waits for memory is stopped at the instruction that needs
//! the value, so a hot address most often stands right after its load.

use std::collections::BTreeMap;

/// The parts of names in `text`: its items but the pairs of hex numbers.
pub(super) fn names(text: &str) -> Vec<String> {
    let hex = |s: &str| u64::from_str_radix(s.trim().trim_start_matches("0x"), 16).is_ok();
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty() && !item.split_once('-').is_some_and(|(start, end)| hex(start) && hex(end)))
        .map(str::to_owned)
        .collect()
}

/// Samples by `(function, address, leaf)`, each with its source line.
pub(super) type Addresses = BTreeMap<(String, u64, bool), (u64, String)>;

/// Adds `n` samples of one frame.
pub(super) fn add(into: &mut Addresses, function: String, at: u64, leaf: bool, line: String, n: u64) {
    into.entry((function, at, leaf)).or_insert((0, line)).0 += n;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_no_range_of_the_title_is_a_name() {
        assert_eq!(names(" walk::walk, 0x100-0x200,30-30,,fill::plan_record"), ["walk::walk", "fill::plan_record"]);
        assert!(names(" , 16ef290-16f2b5e").is_empty());
    }

    #[test]
    fn samples_of_one_instruction_are_summed_and_leaves_kept_apart() {
        let mut found = Addresses::new();
        for (leaf, n) in [(true, 3), (true, 2), (false, 1)] {
            add(&mut found, "f".into(), 0x10, leaf, "a/b.rs:7".into(), n);
        }
        let rows: Vec<_> = found.into_iter().collect();
        assert_eq!(rows, [(("f".into(), 0x10, false), (1, "a/b.rs:7".into())), (("f".into(), 0x10, true), (5, "a/b.rs:7".into()))]);
    }
}
