//! Readback buffers the title fills with its own GPU copy and reads on the
//! CPU.
//!
//! The BVH compacted-size buffer (a `Purpose::Readback` buffer) gets its 8
//! bytes from the title's own `CopyBufferRegion` (console list slot `+0x78`)
//! at the tail of the batched build, and is read on the CPU (mode read) when
//! the game frame counter is two past the build, with no fence or label wait
//! of the title's own. The proof the lock needs is therefore ours: the queue
//! value of the submission that carried the copy.
//!
//! - The create registers the buffer ([`register`]); its final release
//!   removes it ([`unregister`]).
//! - The console list's copy slots record a copy into a registered buffer
//!   with the list and its recording generation ([`recorded`]).
//! - The list's submission stamps the value it was submitted at on the
//!   copies it carried, with the clock index of the queue it went to
//!   ([`submitted`]); only a list that recorded such a copy calls it.
//! - The lock reads the state ([`state`]) and answers only a copy whose value
//!   its own queue's clock has completed; before that it fails as the
//!   engine's own lock can (the title reads again later). It never waits.
//!
//! Nothing here runs while no such buffer is live: the copy slots and the
//! submission test one counter each.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use enginehook_contract::refusal::Refusal;

/// A buffer registered twice.
pub const TWICE: Refusal = Refusal::new("buffer-readback-copy-twice");

/// What the latest copy into a registered buffer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyState {
    /// The buffer is not registered.
    Unregistered,
    /// No copy was recorded: the buffer holds the content its create wrote,
    /// which no GPU work targets.
    Initial,
    /// The latest copy is in a list that has not been submitted.
    Unsubmitted,
    /// The latest copy is in the queue whose clock index is `clock`
    /// (`QueueUse`: 0 the direct queue, 1.. the compute queues) at `value`
    /// on that clock.
    Queued { clock: usize, value: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Copy {
    list: usize,
    generation: u64,
    /// The clock index of the queue the list was submitted to.
    clock: usize,
    /// The submission value on that clock (0: not submitted yet).
    value: u64,
}

/// A registered buffer: its latest copy and the reads answered while none
/// was recorded.
#[derive(Clone, Copy, Default)]
struct Entry {
    /// The latest copy (`None`: none recorded).
    copy: Option<Copy>,
    /// Reads answered from the create's bytes ([`note_initial_read`]).
    initial_reads: u32,
}

#[derive(Default)]
struct Registry {
    /// Every registered buffer.
    live: HashMap<usize, Entry>,
    /// Buffers whose latest copy is not stamped with a submission yet.
    pending: Vec<usize>,
}

static REGISTRY: Mutex<Option<Registry>> = Mutex::new(None);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PENDING: AtomicUsize = AtomicUsize::new(0);

fn registry() -> MutexGuard<'static, Option<Registry>> {
    REGISTRY.lock().unwrap_or_else(|p| p.into_inner())
}

/// Whether any registered buffer is live (one load: the copy slots' exit).
#[inline]
pub fn any() -> bool {
    LIVE.load(Ordering::Acquire) != 0
}

/// Registers `buffer` (the native resource pointer the create published).
pub fn register(buffer: usize) -> Result<(), Refusal> {
    let mut guard = registry();
    let reg = guard.get_or_insert_with(Registry::default);
    if reg.live.contains_key(&buffer) {
        return Err(TWICE);
    }
    reg.live.insert(buffer, Entry::default());
    LIVE.store(reg.live.len(), Ordering::Release);
    Ok(())
}

/// Removes `buffer` (its final release); `false` when it was not registered.
pub fn unregister(buffer: usize) -> bool {
    if !any() {
        return false;
    }
    let mut guard = registry();
    let Some(reg) = guard.as_mut() else { return false };
    let removed = reg.live.remove(&buffer).is_some();
    if removed {
        reg.pending.retain(|b| *b != buffer);
        PENDING.store(reg.pending.len(), Ordering::Release);
        LIVE.store(reg.live.len(), Ordering::Release);
    }
    removed
}

/// A copy into `dst` was recorded on console list `list` (its recording
/// `generation`). Nothing when `dst` is not registered. A later copy replaces
/// the earlier one. Answers whether `dst` is registered: the list then notes
/// it, and only its submission stamps ([`submitted`]).
pub fn recorded(dst: usize, list: usize, generation: u64) -> bool {
    if !any() {
        return false;
    }
    let mut guard = registry();
    let Some(reg) = guard.as_mut() else { return false };
    let Some(slot) = reg.live.get_mut(&dst) else { return false };
    slot.copy = Some(Copy { list, generation, clock: 0, value: 0 });
    slot.initial_reads = 0;
    if !reg.pending.contains(&dst) {
        reg.pending.push(dst);
    }
    PENDING.store(reg.pending.len(), Ordering::Release);
    true
}

/// Console list `list` (recording `generation`) was submitted to the queue
/// with clock index `clock` at `value` on that clock: every copy it carried
/// is stamped.
#[inline]
pub fn submitted(list: usize, generation: u64, clock: usize, value: u64) {
    if PENDING.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut guard = registry();
    let Some(reg) = guard.as_mut() else { return };
    let Registry { live, pending } = reg;
    pending.retain(|buffer| match live.get_mut(buffer) {
        Some(Entry { copy: Some(copy), .. }) if copy.list == list && copy.generation == generation => {
            copy.clock = clock;
            copy.value = value;
            false
        }
        Some(Entry { copy: Some(_), .. }) => true,
        _ => false,
    });
    PENDING.store(pending.len(), Ordering::Release);
}

/// The state of `buffer`'s latest copy.
pub fn state(buffer: usize) -> CopyState {
    if !any() {
        return CopyState::Unregistered;
    }
    let guard = registry();
    match guard.as_ref().and_then(|reg| reg.live.get(&buffer)) {
        None => CopyState::Unregistered,
        Some(Entry { copy: None, .. }) => CopyState::Initial,
        Some(Entry { copy: Some(copy), .. }) if copy.value == 0 => CopyState::Unsubmitted,
        Some(Entry { copy: Some(copy), .. }) => CopyState::Queued { clock: copy.clock, value: copy.value },
    }
}

/// Reads of a buffer with no recorded copy after which the adapter logs it
/// once. The answer stays the create's bytes: a size of 0, which the title
/// takes as "not ready". A healthy buffer is read `Initial` only for the few
/// reads before its build is recorded.
pub const MANY_INITIAL_READS: u32 = 8;

/// A read of `buffer` was answered from the create's bytes (state `Initial`):
/// the number of such reads so far, counting this one (0: not registered or a
/// copy was recorded). A later recorded copy resets it. O(1) under the
/// registry lock; the read path calls it only for an `Initial` buffer.
pub fn note_initial_read(buffer: usize) -> u32 {
    let mut guard = registry();
    match guard.as_mut().and_then(|reg| reg.live.get_mut(&buffer)) {
        Some(entry) if entry.copy.is_none() => {
            entry.initial_reads = entry.initial_reads.saturating_add(1);
            entry.initial_reads
        }
        _ => 0,
    }
}
