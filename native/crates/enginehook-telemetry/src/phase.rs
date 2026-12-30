//! Where a frame thread is, as one word it writes itself (measuring build):
//! the last timed scope of ours it entered or left, the last wait of the
//! title it began or ended, or a mark, each with its moment.
//!
//! The stall watchdog reads the word of a thread it samples and writes it
//! beside the stack ([`stall`](crate::stall), `phase=` in the `note` column):
//! a stack says where a thread stands, the word says since when and what it
//! did last. That tells a thread that never left one call from one that ran
//! and came back to it.
//!
//! Only the roles one thread has are followed ([`FOLLOWED`]): a word shared
//! by five recording threads would name the last of them. Cost: a
//! thread-local read on every thread, and on a followed thread two relaxed
//! stores. The name is kept in one word (address in 48 bits, length in 15),
//! so a reader never joins the halves of two names. The moment is the one the caller read already. Nothing reads a
//! word to decide.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::roles::{ROLES, Role};

/// The roles with a word: each has one thread.
pub const FOLLOWED: [Role; 4] = [Role::Main, Role::Render, Role::Submit, Role::Placement];

/// Set in the name word when the thread left the scope.
const LEFT: u64 = 1 << 63;
/// Bits of a name's address: user addresses of x86-64 and AArch64 fit.
const ADDRESS: u32 = 48;
/// Bytes of a name at most; a longer one is cut.
const LONGEST: usize = (1 << 15) - 1;

/// `name` as one word: address, length, and `bit`.
#[inline(always)]
fn pack(name: &'static str, bit: u64) -> u64 {
    let len = name.len().min(LONGEST) as u64;
    (name.as_ptr() as u64 & ((1 << ADDRESS) - 1)) | len << ADDRESS | bit
}

/// The name in a word of [`pack`]; `None` for the empty word.
fn unpack(word: u64) -> Option<&'static str> {
    let address = (word & ((1 << ADDRESS) - 1)) as usize;
    let len = ((word & !LEFT) >> ADDRESS) as usize;
    if address == 0 {
        return None;
    }
    // SAFETY: the word was made by `pack` from a `&'static str` whose address
    // fits 48 bits (a user address), and `len` is at most its length.
    let bytes = unsafe { std::slice::from_raw_parts(address as *const u8, len) };
    // A cut name may end inside a character.
    Some(std::str::from_utf8(bytes).unwrap_or("?"))
}

/// One role's word, on a cache line of its own.
#[repr(align(64))]
struct Slot {
    /// The name ([`pack`]) with [`LEFT`]; 0 before the first.
    name: AtomicU64,
    /// The clock at that moment.
    at: AtomicU64,
}

static SLOTS: [Slot; ROLES] = [const { Slot { name: AtomicU64::new(0), at: AtomicU64::new(0) } }; ROLES];

#[inline(always)]
fn set(name: &'static str, bit: u64, at: u64) {
    let role = crate::roles::current();
    if !FOLLOWED.contains(&role) {
        return;
    }
    let slot = &SLOTS[role as usize];
    slot.name.store(pack(name, bit), Relaxed);
    slot.at.store(at, Relaxed);
}

/// The calling thread entered `name` at clock `at`.
#[inline(always)]
pub fn enter(name: &'static str, at: u64) {
    set(name, 0, at);
}

/// The calling thread left `name` at clock `at`.
#[inline(always)]
pub fn leave(name: &'static str, at: u64) {
    set(name, LEFT, at);
}

/// What a followed thread did last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Phase {
    pub name: &'static str,
    /// The thread left `name`; else it is inside it, or `name` is a mark.
    pub left: bool,
    /// The clock when it did.
    pub at: u64,
}

/// The word of `role`; `None` for a role that is not followed or has none
/// yet. The two halves are read one after the other: a thread that writes in
/// between gives the new name with the old moment, once.
pub fn of(role: Role) -> Option<Phase> {
    let slot = &SLOTS[role as usize];
    let word = slot.name.load(Relaxed);
    let at = slot.at.load(Relaxed);
    Some(Phase { name: unpack(word)?, left: word & LEFT != 0, at })
}

/// The word as the watchdog writes it, one field without spaces:
/// `in(<name>)+<ms>` or `after(<name>)+<ms>`, the time since the moment.
pub fn text(phase: Phase, now: u64, ticks_per_ns: f64) -> String {
    let ms = crate::clock::elapsed(phase.at, now) as f64 / ticks_per_ns.max(f64::MIN_POSITIVE) / 1e6;
    let name: String = phase.name.chars().map(|c| if c.is_whitespace() { '-' } else { c }).collect();
    format!("{}({name})+{ms:.1}ms", if phase.left { "after" } else { "in" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_keeps_the_name_the_side_and_the_moment() {
        static NAME: &str = "queue/execute time";
        let slot = &SLOTS[Role::Render as usize];
        slot.name.store(pack(NAME, 0), Relaxed);
        slot.at.store(1000, Relaxed);
        let inside = of(Role::Render).unwrap();
        assert_eq!(inside, Phase { name: "queue/execute time", left: false, at: 1000 });
        assert_eq!(text(inside, 4000, 0.001), "in(queue/execute-time)+3.0ms");
        slot.name.store(pack(NAME, LEFT), Relaxed);
        slot.at.store(2000, Relaxed);
        let left = of(Role::Render).unwrap();
        assert!(left.left);
        assert_eq!(text(left, 4000, 0.001), "after(queue/execute-time)+2.0ms");
        assert_eq!(text(left, 1000, 0.001), "after(queue/execute-time)+0.0ms", "a clock behind gives no time");
    }

    #[test]
    fn a_thread_without_a_followed_role_writes_nothing() {
        static NAME: &str = "test/unfollowed";
        // A test thread has no role: `current` answers `Other`.
        enter(NAME, 5);
        leave(NAME, 6);
        assert!(FOLLOWED.iter().all(|role| of(*role).is_none_or(|p| p.name != "test/unfollowed")));
        assert_eq!(of(Role::Record), None);
    }
}
