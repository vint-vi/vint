//! The engine's GPU-to-GPU sync labels, the PC form of the console's
//! memory-label wait (`0x250`) and bottom-of-pipe value write (`0x240`).
//!
//! - **Labels**: the engine allocates one array of 128 u64 labels at
//!   device create and hands out `base + 8*i` (`i < 0x80`, never freed). The adapter's call-through hook keeps the engine's
//!   block and registers its base here ([`register_label_array`]). The label
//!   memory itself is no longer GPU-written or GPU-read, and a label has no
//!   host object: it is a point on the clock of the queue that wrote it.
//! - **Record**: a list slot decodes the call once into the list's current
//!   part ([`LabelSync`], a 128-bit mask and value table per set, no limit).
//!   A wait on a label the same part already wrote at least that high is
//!   [`WaitAnswer::Ordered`] (one native barrier in the list, no queue
//!   wait); a wait after a write of the part on another label is
//!   [`WaitAnswer::Late`]: the list ends its native command list there and
//!   records on into a new one, as a PC title does at a cross-queue wait
//!   (`console/list/cut.rs`). The wait is then a pending wait of the new
//!   part ([`ListLabels`]).
//! - **Submit**: each part of each list is one execute unit; the batch is cut
//!   into segments of units (`queue::submission::plan_segments`): before a
//!   unit with a wait the queue does not already meet and after a unit that
//!   writes a label another queue waits on (the engine's own fork/join), so
//!   each wait sits right before its unit and such a signal right after its
//!   unit. A write no other queue waits on ([`LabelWaiters`]) counts at the
//!   end of its segment, which never holds a wait after it.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};

use enginehook_core::point::QueueId;

/// Labels in the engine's array.
pub const LABELS: usize = 128;
/// Bytes per label (`base + 8*i`).
pub const LABEL_BYTES: u64 = 8;
/// A second array registration.
pub const LABEL_ARRAY_SECOND: &str = "label-array-second";
/// A null engine block.
pub const LABEL_ARRAY_NULL: &str = "label-array-null";
/// A label index past the array (never produced by [`label_index`]).
pub const LABEL_OUT_OF_RANGE: &str = "label-out-of-range";

static BASE: AtomicU64 = AtomicU64::new(0);

/// The labels' GPU waiters: the plan's "another queue waits on this label"
/// fact.
pub(crate) static WAITERS: LabelWaiters = LabelWaiters::new();

/// A waiter older than this many label values (frames: the value is the
/// frame counter) no longer makes a writer cut its execute.
pub const WAITER_RECENT: u64 = 4;

/// Per label, the highest value any queue GPU-waited for and the queues
/// that ever did (one bit per queue, [`waiter_bit`]).
/// Written once per wait a plan leaves open (a relaxed max, and an `or` only the first
/// time a queue waits on the label), read by the plan with two relaxed
/// loads per written label: no lock, no map, no allocation. A stale or
/// racing read only moves a write to the end of its segment or cuts one
/// execute more; it never changes the order the queue keeps.
pub struct LabelWaiters {
    waited: [AtomicU64; LABELS],
    queues: [AtomicU8; LABELS],
}

impl Default for LabelWaiters {
    fn default() -> Self {
        Self::new()
    }
}

impl LabelWaiters {
    pub const fn new() -> Self {
        Self { waited: [const { AtomicU64::new(0) }; LABELS], queues: [const { AtomicU8::new(0) }; LABELS] }
    }

    /// Records a wait of `queue` on `label` for `value`.
    pub(crate) fn record(&self, label: u8, value: u64, queue: u8) {
        let index = usize::from(label) % LABELS;
        self.waited[index].fetch_max(value, Ordering::Relaxed);
        if self.queues[index].load(Ordering::Relaxed) & queue == 0 {
            self.queues[index].fetch_or(queue, Ordering::Relaxed);
        }
    }

    /// Whether a queue other than `queue` waits on `label` recently enough
    /// for a write of `value` to be worth its own execute.
    pub fn foreign(&self, label: u8, value: u64, queue: u8) -> bool {
        let index = usize::from(label) % LABELS;
        self.queues[index].load(Ordering::Relaxed) & !queue != 0
            && self.waited[index].load(Ordering::Relaxed).saturating_add(WAITER_RECENT) >= value
    }
}

/// The label array's base, 0 before it is registered.
pub fn label_array_registered() -> u64 {
    BASE.load(Ordering::Acquire)
}

/// Registers the engine's label array at `base`; once per process.
pub fn register_label_array(base: u64) -> Result<(), &'static str> {
    if base == 0 {
        return Err(LABEL_ARRAY_NULL);
    }
    BASE.compare_exchange(0, base, Ordering::AcqRel, Ordering::Acquire).map(drop).map_err(|_| LABEL_ARRAY_SECOND)
}

/// The label index of `address` in the array at `base` (0: no array), or
/// `None` outside it or not 8-byte aligned.
pub fn label_index(base: u64, address: u64) -> Option<u8> {
    if base == 0 || address < base {
        return None;
    }
    let offset = address - base;
    if offset % LABEL_BYTES != 0 || offset >= LABELS as u64 * LABEL_BYTES {
        return None;
    }
    Some((offset / LABEL_BYTES) as u8)
}

/// One `label -> value` set over the 128 labels: a 128-bit mask and a value
/// table, so a list or a batch holds any number of labels with no limit and
/// no allocation. A repeated label keeps its highest value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LabelSet {
    mask: u128,
    values: [u64; LABELS],
}

impl LabelSet {
    pub const EMPTY: Self = Self { mask: 0, values: [0; LABELS] };

    /// Adds `value` for `label` (the maximum wins).
    pub fn add(&mut self, label: u8, value: u64) -> Result<(), &'static str> {
        let index = usize::from(label);
        if index >= LABELS {
            return Err(LABEL_OUT_OF_RANGE);
        }
        let bit = 1u128 << index;
        if self.mask & bit != 0 {
            self.values[index] = self.values[index].max(value);
        } else {
            self.values[index] = value;
            self.mask |= bit;
        }
        Ok(())
    }

    /// The value held for `label`, if any.
    pub fn get(&self, label: u8) -> Option<u64> {
        let index = usize::from(label);
        (index < LABELS && self.mask & (1u128 << index) != 0).then(|| self.values[index])
    }

    /// The entries, by label index.
    pub fn entries(&self) -> impl Iterator<Item = (u8, u64)> + '_ {
        let mut rest = self.mask;
        std::iter::from_fn(move || {
            if rest == 0 {
                return None;
            }
            let index = rest.trailing_zeros() as usize;
            rest &= rest - 1;
            Some((index as u8, self.values[index]))
        })
    }

    pub fn is_empty(&self) -> bool {
        self.mask == 0
    }

    /// Empties the set (the mask only: values past it are never read).
    pub fn clear(&mut self) {
        self.mask = 0;
    }
}

/// How a recorded label wait is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitAnswer {
    /// Before any write of the part: a queue-level `Wait` before the part's
    /// execute.
    Pending,
    /// The same part wrote the label at a value at least as high earlier:
    /// the in-list order already holds the producer before the reader. The
    /// list records one native barrier at that point for the memory the
    /// engine's write flushed (`BOP_TEXTURE_L2_WRITEBACK`).
    Ordered,
    /// After a write of the part on another label (or a lower value): nothing
    /// is recorded here. The list ends the part at this point and the wait
    /// becomes a pending wait of the next part (`console/list/cut.rs`):
    /// hoisting it above the part's own write could deadlock the engine's
    /// fork/join, ignoring it would race.
    Late,
}

/// The label waits and writes of one part of a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LabelSync {
    pub waits: LabelSet,
    pub writes: LabelSet,
}

impl LabelSync {
    pub const EMPTY: Self = Self { waits: LabelSet::EMPTY, writes: LabelSet::EMPTY };

    /// A recorded wait, answered by where it lies relative to the part's
    /// writes. A late wait records nothing: the caller cuts the list.
    pub fn record_wait(&mut self, label: u8, value: u64) -> Result<WaitAnswer, &'static str> {
        if usize::from(label) >= LABELS {
            return Err(LABEL_OUT_OF_RANGE);
        }
        if self.writes.get(label).is_some_and(|written| written >= value) {
            return Ok(WaitAnswer::Ordered);
        }
        if !self.writes.is_empty() {
            return Ok(WaitAnswer::Late);
        }
        self.waits.add(label, value)?;
        Ok(WaitAnswer::Pending)
    }

    /// A recorded write.
    pub fn record_write(&mut self, label: u8, value: u64) -> Result<(), &'static str> {
        self.writes.add(label, value)
    }

    /// Whether the part waits on any label.
    pub fn waits_any(&self) -> bool {
        !self.waits.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.waits.is_empty() && self.writes.is_empty()
    }

    /// Empties both sets after the submission that carried them.
    pub fn clear(&mut self) {
        self.waits.clear();
        self.writes.clear();
    }
}

/// The label sync of one console list: one [`LabelSync`] per native command
/// list the recording produced. `ended` are the parts a late wait closed, in
/// order; `current` is the part still recording (the list's own native list).
/// The `Vec` grows only at a cut (a few per frame at most) and keeps its
/// capacity across generations.
///
/// `work` is each part's GPU work as the list recorded it (draws, indirect
/// executes, dispatches and copies; [`UNKNOWN_WORK`] before the part's end
/// was recorded): the submission plan's measure of what an execute cut in
/// front of a later wait lets run ahead. It survives [`Self::clear`] (a
/// sealed frame list is re-executed as recorded) and is rewritten at each
/// part's end ([`Self::end_work`]).
#[derive(Debug)]
pub struct ListLabels {
    pub ended: Vec<LabelSync>,
    pub current: LabelSync,
    work: [u32; PART_WORK],
    /// The list's work total at the current part's start.
    work_base: u32,
}

/// The parts whose work is kept (the console list's part bound); a later
/// part reads as [`UNKNOWN_WORK`].
pub const PART_WORK: usize = 16;

/// A part whose work was not recorded: the plan treats it as heavy (cut as
/// for any independent work).
pub const UNKNOWN_WORK: u32 = u32::MAX;

impl Default for ListLabels {
    fn default() -> Self {
        Self::new()
    }
}

impl ListLabels {
    pub const fn new() -> Self {
        Self { ended: Vec::new(), current: LabelSync::EMPTY, work: [UNKNOWN_WORK; PART_WORK], work_base: 0 }
    }

    /// Records the current part's work at its end: `total` is the list's
    /// running work count (since its last counter reset); the part's work is
    /// what was added since the previous part ended. Called before
    /// [`Self::end_part`] at a cut and at the list's close.
    pub fn end_work(&mut self, total: u32) {
        if let Some(slot) = self.work.get_mut(self.ended.len()) {
            *slot = total.wrapping_sub(self.work_base);
        }
        self.work_base = total;
    }

    /// The list's running work count was reset to 0 (its native close).
    pub fn reset_work_base(&mut self) {
        self.work_base = 0;
    }

    /// Part `part`'s recorded work ([`UNKNOWN_WORK`] when not recorded).
    pub fn part_work(&self, part: usize) -> u32 {
        self.work.get(part).copied().unwrap_or(UNKNOWN_WORK)
    }

    /// The sync of part `part` (`ended.len()` is the current one).
    pub fn part(&self, part: usize) -> Option<&LabelSync> {
        match part.cmp(&self.ended.len()) {
            std::cmp::Ordering::Less => self.ended.get(part),
            std::cmp::Ordering::Equal => Some(&self.current),
            std::cmp::Ordering::Greater => None,
        }
    }

    /// Ends the current part at a cut: its sync becomes the last ended one.
    pub fn end_part(&mut self) {
        self.ended.push(self.current);
        self.current.clear();
    }

    /// Empties every part (the capacity is kept).
    pub fn clear(&mut self) {
        self.ended.clear();
        self.current.clear();
    }
}

impl Default for LabelSync {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// The direct queue's waiter bit.
pub const DIRECT_QUEUE: u8 = 1;

/// The waiter bit of async compute queue `slot` (the bits past the direct
/// queue's; a slot past them shares the last bit, which only costs cuts).
pub const fn compute_queue(slot: usize) -> u8 {
    1 << if slot < 6 { slot + 1 } else { 7 }
}

/// The bit of `queue` in [`LabelWaiters`].
pub(crate) const fn waiter_bit(queue: QueueId) -> u8 {
    match queue {
        QueueId::Compute(slot) => compute_queue(slot as usize),
        _ => DIRECT_QUEUE,
    }
}

enginehook_telemetry::counters! {
    // The CPU time of each engine queue `ExecuteCommandLists` of a label
    // plan; events are the executes.
    pub QUEUE_EXECUTE_TIME = "console/queue-execute-time";
    // Native lists of a batch that hold no host command and are not executed
    // (units: lists), and segments left with nothing to execute.
    pub EMPTY_LISTS_OMITTED = "console/empty-lists-omitted";
    pub EMPTY_EXECUTES_OMITTED = "console/empty-executes-omitted";
    // Execute units that issue a queue wait (the plan cuts before each).
    pub LABEL_WAIT_UNITS = "console/label-wait-units";
    // Waiting units whose earlier units of the batch now run before the wait
    // (the former whole-segment rule waited before them).
    pub LABEL_WAITS_EARLIER_WORK = "console/label-waits-earlier-work";
    // Writing units whose signal now follows them at once (the former rule
    // signalled after later units of the segment).
    pub LABEL_SIGNALS_EARLIER = "console/label-signals-earlier";
    // `ExecuteCommandLists` calls of the label plans.
    pub LABEL_EXECUTES = "console/label-executes";
    // Executes the former whole-segment rule would not have made.
    pub LABEL_EXECUTES_EXTRA = "console/label-executes-extra";
    // Executes of a batch joined again when they were handed: the wait they
    // were cut for was over, or the queue ran after it already.
    pub LABEL_EXECUTES_JOINED = "console/label-executes-joined";
    // Writing units whose signal waits for the end of their segment: no
    // other queue waits on the label, so no execute is cut for it.
    pub LABEL_SIGNALS_DEFERRED = "console/label-signals-deferred";
    // Waits the plan found already completed: no queue wait, no cut.
    pub LABEL_WAITS_COMPLETED = "console/label-waits-completed";
    // Waits on a value nobody had written yet at the plan: the queue is held
    // on the CPU until somebody does.
    pub LABEL_WAITS_UNWRITTEN = "console/label-waits-unwritten";
    // Waiting units after independent units holding fewer than the plan's
    // overlap minimum of work: joined, no execute cut.
    pub LABEL_CUTS_LIGHT_JOINED = "console/label-cuts-light-joined";
    // Cuts moved so that an execute of the direct queue is not a few
    // microseconds long.
    pub LABEL_CUTS_LENGTHENED = "console/label-cuts-lengthened";
    // Of those, the ones that moved past a unit of more work than the light
    // ones, and the short executes of the direct queue no cut could lengthen.
    pub LABEL_CUTS_HEAVY = "console/label-cuts-heavy-moved";
    pub SHORT_EXECUTES_LEFT = "console/short-executes-left";
    // Cuts kept before a waiting unit, by the work of the units they let
    // run ahead: under 32 items, 32..256, 256 and more (unrecorded included).
    pub LABEL_CUTS_WORK_SMALL = "console/label-cuts-work-small";
    pub LABEL_CUTS_WORK_MEDIUM = "console/label-cuts-work-medium";
    pub LABEL_CUTS_WORK_LARGE = "console/label-cuts-work-large";
    // The other cuts of a plan (units): right after a unit that wrote a label
    // another queue waits on, and before a waiting unit of a segment that
    // wrote. With the three above: executes = batches + cuts.
    pub LABEL_CUTS_AFTER_WRITE = "console/label-cuts-after-write";
    pub LABEL_CUTS_WAIT_AFTER_WRITE = "console/label-cuts-wait-after-write";
}

#[cfg(test)]
#[path = "labels_tests.rs"]
pub(crate) mod tests;
