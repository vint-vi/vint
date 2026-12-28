//! Adapted from Macko/hustler-amd beta-8, emit/by_hash/loop_in_two.rs
//! (651340dc, GPL-3.0, based on RYUKI's split2). The first pass without
//! samples takes a uniform far jump. From there the pass index only grows
//! and no sample counts can change. Clone the clear-only tail, retaining
//! the original comparison, store order, pass setup and final exit.
use super::{Feed, code_key};
use std::sync::OnceLock;

const LEN: usize = 333_760;
const FNV: u64 = 0x8631_d364_a1b0_2e46;
const TARGET: usize = 0x1000;
const CLEAR: std::ops::Range<usize> = 0x50ce8..0x50d6c;
const SETUP: std::ops::Range<usize> = 0xfec..0xff4;
const EXIT: usize = 0x50d84;

fn selected(code: &[u8]) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    code.len() == LEN
        && *ON.get_or_init(|| std::env::var("VINT_HUSTLER_PROBE").as_deref() == Ok("1"))
        && code_key(code) == FNV
        && code[TARGET..TARGET + 4] == ((CLEAR.start + 4 - TARGET) as u32).to_le_bytes()
}

pub(super) fn feed(code: &[u8], feed: &mut Feed) -> bool {
    if !selected(code) {
        return false;
    }
    feed.0.update(b"hustler-probe-v1");
    feed.0.update(include_bytes!("hustler_probe.rs"));
    true
}

fn branch(op: u32, from: usize, to: usize) -> [u8; 4] {
    let rel = i16::try_from((to as isize - from as isize - 4) / 4).expect("local branch");
    (op | u32::from(rel as u16)).to_le_bytes()
}

fn append(code: &mut Vec<u8>) {
    let tail = code.len();
    code.extend_from_within(CLEAR);
    code.extend(branch(0xbf85_0000, code.len(), EXIT));
    code.extend_from_within(SETUP);
    code.extend(branch(0xbf82_0000, code.len(), tail));
    code[TARGET..TARGET + 4].copy_from_slice(&((tail + 4 - TARGET) as u32).to_le_bytes());
}

pub(super) fn split(code: &mut Vec<u8>) {
    if selected(code) {
        append(code);
    }
}

// Adapted from Macko/hustler-amd beta-8 by_hash::apply_code_rules,
// via Tempo (GPL-3.0-or-later). Patches refer to original offsets. Long
// sequences branch out and resume immediately after the reserved range.
pub(super) fn expand(code: &mut Vec<u8>, rule: &super::Code) -> bool {
    if 4 * rule.words.len() <= rule.to - rule.from {
        return false;
    }
    let tail = code.len();
    code[rule.from..rule.from + 4].copy_from_slice(&branch(0xbf82_0000, rule.from, tail));
    for slot in code[rule.from + 4..rule.to].chunks_exact_mut(4) {
        slot.copy_from_slice(&super::S_NOP.to_le_bytes());
    }
    code.extend(rule.words.iter().flat_map(|w| w.to_le_bytes()));
    code.extend(branch(0xbf82_0000, code.len(), rule.to));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_tail_preserves_initial_path_and_returns_only_to_clear_or_exit() {
        let mut code: Vec<u8> = (0..LEN).map(|n| n as u8).collect();
        assert!(!selected(&code));
        let old = code.clone();
        append(&mut code);
        assert_eq!(&code[..TARGET], &old[..TARGET]);
        assert_eq!(&code[TARGET + 4..LEN], &old[TARGET + 4..]);
        let literal = u32::from_le_bytes(code[TARGET..TARGET + 4].try_into().unwrap());
        assert_eq!(TARGET - 4 + literal as usize, LEN);
        let jump = LEN + CLEAR.len();
        assert_eq!(&code[LEN..jump], &old[CLEAR]);
        assert_eq!(&code[jump + 4..code.len() - 4], &old[SETUP]);
        for (at, op, target) in [(jump, 0xbf85, EXIT), (code.len() - 4, 0xbf82, LEN)] {
            let ins = u32::from_le_bytes(code[at..at + 4].try_into().unwrap());
            assert_eq!(ins >> 16, op);
            assert_eq!(
                at.checked_add_signed(4 + 4 * (ins as i16 as isize)),
                Some(target)
            );
        }
        assert!(!selected(&code));
    }
}
