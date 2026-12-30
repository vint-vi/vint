// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
//! The submission: validate the batch, check each pool list closed by the
//! title (close an unsealed frame list once), execute
//! under the frame host's (or the compute queue's) order, record the proof.

use std::ops::Range;
use std::sync::atomic::Ordering;

use enginehook_core::timeline::Met;
use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;

use super::ahead::{Ahead, Look};
use super::{ComputeOrder, FrameOrder, EXECUTE_FLAGS_BATCH, EXECUTE_FLAGS_SINGLE};

/// The most lists one submission may name. The title's batches carry up to 33
/// (console and pool lists of one frame); the bound sizes the fixed stack
/// storage of a batch, never a heap allocation.
pub const SUBMIT_LISTS: usize = 64;
/// The most execute units (native lists: one per part of each list, see
/// `console/list/cut.rs`) one submission may hold; the bound sizes the
/// fixed stack storage of the handles and the segment mask (`u128`).
pub const SUBMIT_UNITS: usize = 128;
use crate::console::labels::{self, LabelSync};
use crate::console::list::{ConsoleList, ListKind};
use crate::error::{Error, Result, Step};
use crate::fence::Submit;
use crate::object::This;

/// One list a submission closes and executes: the native half of the console
/// list, behind the operations the submission performs.
///
/// The trait is the production seam for the close and submission-value decision, so a
/// device-free test supplies its own [`ConsoleList`] stand-in and proves the
/// close and retirement happen once per submitted list. The only production
/// implementer is [`ConsoleList`].
pub(crate) trait Submitted {
    /// Whether a recording slot this crate cannot record was reached. A
    /// faulted list recorded nothing and never executes.
    fn faulted(&self) -> bool;

    /// Whether this is a frame list the title sealed at its creation `Close`. The
    /// engine re-executes its five sealed frame lists every frame (flags `0`): the
    /// native list is executed as it is, with no close, no submission value and no
    /// reopen gate.
    fn sealed(&self) -> bool;

    /// The native lists this list's recording executes: its parts, ended at
    /// late label waits, then its own (1 when no wait cut it).
    fn parts(&self) -> usize {
        1
    }

    /// The host handle of part `part`. It is read before any close, so a
    /// later handle failure leaves no list closed-but-unexecuted.
    fn handle(&self, part: usize) -> Result<ID3D12CommandList>;

    /// Closes the native list this submission executes (a pool list only).
    fn close_for_submission(&mut self) -> Result<()>;

    /// The list's own post-close gate: a faulted list, or one whose native
    /// close did not run, never executes.
    fn ready(&self) -> Result<()>;

    /// The fence value this pool list's latest submission was recorded at, or
    /// 0 when it has not been submitted since the title's last `ResetX`.
    fn submitted_value(&self) -> u64;

    /// Records the fence value the queue proved for this pool list's
    /// submission. A list with a nonzero value must be reopened by the title's
    /// `ResetX` before it can be submitted again.
    fn mark_submitted(&mut self, value: u64);

    /// The queue this list's submission went to (`clock`: its index in
    /// `QueueUse`) and the submission's value on that clock.
    fn stamp_clock(&mut self, _clock: usize, _value: u64) {}

    // VINT, 2026-12-30. Finalize private reflection views in submission order.
    fn reflections(&self) {}

    /// The key this list is open under in the compute queues' open lists
    /// (`OpenLists`: a pool list's box address); 0 when it is in none.
    fn open_key(&self) -> usize {
        0
    }

    /// The pending update-counter wait, taken (0: none).
    fn take_update_wait(&self) -> u64 {
        0
    }

    /// Whether an update-counter wait is pending, left in place.
    fn update_waits(&self) -> bool {
        false
    }

    /// Reads part `part`'s pending label waits and writes in place.
    fn read_labels(
        &self,
        _part: usize,
        read: &mut dyn FnMut(&LabelSync) -> std::result::Result<(), &'static str>,
    ) -> std::result::Result<(), &'static str> {
        read(&LabelSync::EMPTY)
    }

    /// Empties the pending label sync, taken by the submission.
    fn clear_labels(&self) {}

    /// Part `part`'s recorded GPU work (draws, indirect executes, dispatches,
    /// copies); [`labels::UNKNOWN_WORK`] when not recorded.
    fn work(&self, _part: usize) -> u32 {
        labels::UNKNOWN_WORK
    }

    /// Whether part `part` holds host commands. A part that holds none keeps
    /// its place in the batch (its label waits and signals, its submission
    /// value) but its native list is not executed.
    fn has_commands(&self, _part: usize) -> bool {
        true
    }

    /// Takes what the list built and traced ([`crate::measure::first_trace`]).
    #[cfg(feature = "diagnostics")]
    fn take_structures(&self) -> Vec<crate::measure::first_trace::Step> {
        Vec::new()
    }

    /// Whether the list holds a barrier with no sync `[before, after]` it
    /// ([`ConsoleList::unsynced`]).
    fn unsynced(&self) -> [bool; 2] {
        [false; 2]
    }
}

impl Submitted for ConsoleList {
    fn faulted(&self) -> bool {
        ConsoleList::faulted(self)
    }

    fn sealed(&self) -> bool {
        ConsoleList::sealed(self)
    }

    fn parts(&self) -> usize {
        ConsoleList::part_count(self)
    }

    fn handle(&self, part: usize) -> Result<ID3D12CommandList> {
        let Some(native) = self.part(part) else {
            return Err(named("console-list-native-missing"));
        };
        // The static upcast (the graphics list derives from the command
        // list): one AddRef, no `QueryInterface` per submit.
        let list: &ID3D12CommandList = native.raw().into();
        Ok(list.clone())
    }

    /// The console list owns the one native close (it records `native_closed`). A
    /// **pool list** was closed by the title's own `Close` at the recording
    /// context's hand-off (before the record chain reaches the batch), so the
    /// submission performs no host close: a pool list that arrives still open is
    /// the named `pool-list-not-closed`, never a close here. An unsealed frame
    /// list is closed here, once. A host close that fails is the named
    /// `list-close`, never a recorded success.
    fn open_key(&self) -> usize {
        if self.is_pool() {
            self as *const Self as usize
        } else {
            0
        }
    }

    fn close_for_submission(&mut self) -> Result<()> {
        if self.is_pool() {
            if self.native_closed() {
                return Ok(());
            }
            return Err(named("pool-list-not-closed"));
        }
        match ConsoleList::close_native(self) {
            Ok(()) => Ok(()),
            Err(Error::Hr { code, .. }) => {
                tracing::error!(code = code.0, "console queue: the native list close failed");
                Err(named("list-close"))
            }
            Err(other) => Err(other),
        }
    }

    fn ready(&self) -> Result<()> {
        ConsoleList::ready_for_execute(self)
    }

    fn submitted_value(&self) -> u64 {
        ConsoleList::submitted_value(self)
    }

    fn mark_submitted(&mut self, value: u64) {
        ConsoleList::mark_submitted(self, value);
    }

    fn stamp_clock(&mut self, clock: usize, value: u64) {
        ConsoleList::stamp_clock(self, clock, value);
    }

    fn reflections(&self) {
        crate::ray_regeneration::submitting((self as *const Self as usize, self.generation()));
    }

    fn take_update_wait(&self) -> u64 {
        ConsoleList::take_update_wait(self)
    }

    fn update_waits(&self) -> bool {
        ConsoleList::update_waits(self)
    }

    fn read_labels(
        &self,
        part: usize,
        read: &mut dyn FnMut(&LabelSync) -> std::result::Result<(), &'static str>,
    ) -> std::result::Result<(), &'static str> {
        ConsoleList::read_labels(self, part, read)
    }

    fn clear_labels(&self) {
        ConsoleList::clear_labels(self);
    }

    fn work(&self, part: usize) -> u32 {
        ConsoleList::part_work(self, part)
    }

    fn has_commands(&self, part: usize) -> bool {
        ConsoleList::part_has_commands(self, part)
    }

    #[cfg(feature = "diagnostics")]
    fn take_structures(&self) -> Vec<crate::measure::first_trace::Step> {
        ConsoleList::take_structures(self)
    }

    fn unsynced(&self) -> [bool; 2] {
        ConsoleList::unsynced(self)
    }
}

/// One batch of the title as the queues' timeline takes it: one item per
/// segment ([`plan_segments`]).
pub struct Batch<'s, 'l> {
    pub(crate) lists: &'s [&'l mut dyn Submitted],
    pub(crate) units: Units,
    /// One native list per unit that holds host commands.
    pub(crate) handles: &'s [Option<ID3D12CommandList>],
    /// The highest update value a list waits for (0: none).
    pub(crate) update: u64,
}

/// A batch's execute units: how many there are, and which hold no host
/// command. The batch's handles are the native lists of the other units, in
/// unit order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Units {
    pub count: usize,
    /// Bit `u`: unit `u` holds no host command and has no handle.
    pub empty: u128,
}

impl Units {
    /// The handles of the units in `units` (a range of the batch).
    pub(crate) fn handles(&self, units: std::ops::Range<usize>) -> std::ops::Range<usize> {
        let before = |unit: usize| {
            let mask = 1u128.checked_shl(unit as u32).map_or(u128::MAX, |bit| bit - 1);
            unit - (self.empty & mask).count_ones() as usize
        };
        before(units.start)..before(units.end)
    }
}

/// The batch's `ExecuteCommandLists` segments as a bit per execute unit (bit
/// `u`: a new execute starts at unit `u`), decided before any host call. A
/// unit is one part of one list, in batch order ([`each_unit`]).
///
/// The queue syncs at the unit, as a PC title syncs between queues, and
/// cuts an execute only where the cut buys overlap:
///
/// - **Before** a unit with a wait the queue does not meet at that point, so
///   its wait sits right before it and earlier units run without it.
///   Consecutive waiting units that wrote nothing join one segment: their
///   waits go together before its first unit. A waiting unit after a write
///   of the segment always cuts: a write never moves past a wait.
/// - **After** a unit that writes a label another queue waits on
///   ([`labels::LabelWaiters::foreign`]), so its signal follows it at once
///   and the consumer starts without the later units. Any other write counts
///   at the end of its segment (`label-signals-deferred`): later only by
///   units with no wait, never earlier than the write.
///
/// Within a segment the waits therefore come before its first unit and the
/// writes after its last. Against the unit order a wait only moves earlier
/// past units that write nothing and a write only later past units that
/// wait on nothing, so the set of writes each wait can depend on is
/// unchanged and a schedule that completes in unit order completes here.
///
/// `met` says how a wait stands on this queue now
/// ([`Timeline::meets`](enginehook_core::timeline::Timeline::meets)). One the
/// queue already runs after is no wait. One the GPU completed is none
/// either: the producer's work and memory are done before anything this queue
/// submits now, as a PC title skips the wait on a fence it sees complete; it
/// cuts no execute (`label-waits-completed`).
///
/// A cut before a waiting unit buys overlap only when the units it lets run
/// ahead hold GPU work worth an execute boundary (~30 us measured, ~5 us per
/// work item at the measured frame: ~3760 draws, indirect executes and
/// dispatches in ~20 ms). When the segment's units so far recorded fewer
/// than [`MIN_OVERLAP_WORK`] work items (each list counts its parts' work,
/// `ListLabels::end_work`) and wrote nothing, the waiting unit joins the
/// segment like a consecutive waiting unit: its waits are issued before the
/// segment's first unit, moving earlier only past units that signal nothing
/// (`label-cuts-light-joined`). An unrecorded work count reads as heavy.
///
/// On the direct queue a segment of a few microseconds is then lengthened
/// with units of its neighbours ([`lengthen`]).
///
/// The values this batch's own waits and writes will raise are followed in
/// local sets. `queue` is the queue's bit in `waiters`, where the waits left
/// open are recorded; it is read with relaxed loads: a stale answer costs one
/// cut more or less, never order.
pub(crate) fn plan_segments(
    lists: &[&mut dyn Submitted],
    queue: u8,
    waiters: &labels::LabelWaiters,
    how: &mut dyn FnMut(u8, u64) -> std::result::Result<Met, &'static str>,
) -> Result<u128> {
    let mut splits = 0u128;
    // Values the queue meets before the current segment's execute: the
    // earlier segments' waits and writes and this segment's waits.
    let mut met = labels::LabelSet::EMPTY;
    // This segment's writes, which count after its execute.
    let mut pending = labels::LabelSet::EMPTY;
    // The segment so far holds only waiting units (none wrote: see `pending`).
    let mut only_waits = false;
    // The previous unit wrote a label another queue waits on.
    let mut cut_after = false;
    // The work the current segment's units recorded (saturating).
    let mut segment_work = 0u32;
    // Bit `l`: a unit so far wrote label `l`.
    let mut written = 0u128;
    let mut facts = UnitFacts::default();
    let mut census = SegmentCensus::default();
    each_unit(lists, 0..SUBMIT_UNITS, &mut |unit, list, part| {
        let work = list.work(part);
        list.read_labels(part, &mut |sync| {
            let mut waits = false;
            let mut unwritten = false;
            let behind_own = sync.waits.entries().any(|(label, _)| written & (1 << label) != 0);
            // A unit whose waits all completed still joins like a waiting
            // unit: the completion only ever removes a cut, never adds one.
            let mut completed = false;
            for (label, value) in sync.waits.entries() {
                if met.get(label).is_some_and(|m| m >= value) {
                    continue;
                }
                let own = pending.get(label).is_some_and(|p| p >= value);
                match how(label, value)? {
                    Met::Behind => continue,
                    Met::Completed => {
                        census.completed += 1;
                        completed = true;
                        continue;
                    }
                    Met::Unwritten => {
                        unwritten = true;
                        census.unwritten += u32::from(!own);
                    }
                    Met::Open => {}
                }
                if !own {
                    waiters.record(label, value, queue);
                }
                waits = true;
            }
            let light = unit > 0 && !only_waits && segment_work < MIN_OVERLAP_WORK;
            let join_waits = waits && (only_waits || light) && pending.is_empty();
            let cut = unit > 0 && (cut_after || (waits && !join_waits));
            if waits && unit > 0 && !cut_after && pending.is_empty() && !only_waits {
                census.light(light, segment_work);
            }
            if cut {
                census.write_cut(cut_after, !pending.is_empty());
                segment_work = 0;
                splits |= 1 << unit;
                for (label, value) in pending.entries() {
                    met.add(label, value)?;
                }
                pending.clear();
            }
            only_waits = (waits || completed) && (unit == 0 || cut || only_waits);
            segment_work = segment_work.saturating_add(work);
            census.unit(unit, cut, waits, sync);
            facts.unit(unit, work, waits || behind_own, !sync.writes.is_empty(), list.has_commands(part));
            facts.unwritten |= u128::from(unwritten) << unit;
            for (label, value) in sync.waits.entries() {
                met.add(label, value)?;
            }
            cut_after = false;
            for (label, value) in sync.writes.entries() {
                pending.add(label, value)?;
                written |= 1 << label;
                cut_after |= waiters.foreign(label, value, queue);
            }
            Ok(())
        })
        .map_err(named)
    })?;
    if queue == labels::DIRECT_QUEUE {
        splits = lengthen(splits, &facts, enginehook_telemetry::ab_on!("group-ahead", true), &mut census);
    }
    census.publish();
    Ok(splits)
}

/// What [`lengthen`] knows of a batch's units.
struct UnitFacts {
    count: usize,
    work: [u32; SUBMIT_UNITS],
    /// Bit `u`: unit `u` has a wait the queue does not meet before the batch.
    waits: u128,
    /// Bit `u`: nobody had written one of them yet.
    unwritten: u128,
    /// Bit `u`: unit `u` writes a label.
    writes: u128,
    /// Bit `u`: unit `u` holds host commands.
    commands: u128,
}

impl Default for UnitFacts {
    fn default() -> Self {
        UnitFacts { count: 0, work: [0; SUBMIT_UNITS], waits: 0, unwritten: 0, writes: 0, commands: 0 }
    }
}

impl UnitFacts {
    fn unit(&mut self, unit: usize, work: u32, waits: bool, writes: bool, commands: bool) {
        self.count = unit + 1;
        self.work[unit] = work;
        self.waits |= u128::from(waits) << unit;
        self.writes |= u128::from(writes) << unit;
        self.commands |= u128::from(commands) << unit;
    }

    fn sum(&self, units: std::ops::Range<usize>) -> u32 {
        self.work[units].iter().fold(0, |sum, work| sum.saturating_add(*work))
    }

    /// Whether `unit` is light enough to change its segment.
    fn moves(&self, unit: usize, bars: u128) -> bool {
        bars & (1 << unit) == 0 && self.work[unit] <= MOVED_UNIT_WORK
    }

    /// Whether `unit`, of more work than that, may leave the segment from
    /// `before` for the short one behind it, `short`: it writes nothing, the
    /// work the short one waits for was submitted already, and what stays in
    /// front holds [`HEAVY_LEAD`] times the unit's work, so the wait still
    /// comes late in its segment.
    fn leads(&self, before: usize, unit: usize, mut short: std::ops::Range<usize>) -> bool {
        let (work, stays) = (self.work[unit], self.sum(before..unit));
        let known = work != labels::UNKNOWN_WORK && stays != labels::UNKNOWN_WORK;
        known && self.writes & (1 << unit) == 0 && !short.any(|unit| self.unwritten & (1 << unit) != 0) && stays / HEAVY_LEAD >= work
    }
}

/// The heaviest unit [`lengthen`] moves: past it the wait or signal would
/// change places with too much work.
const MOVED_UNIT_WORK: u32 = 64;

/// How many times a heavier unit's work must stay in front of it for
/// [`lengthen`] to move it behind the wait ([`UnitFacts::leads`]).
const HEAVY_LEAD: u32 = 2;

/// Moves the cuts beside a segment that holds almost no work, so that no
/// execute of the direct queue lasts a few microseconds only.
///
/// The host hands the card the next execute when the one before the running
/// one ends. Behind an execute shorter than that hand-over (~80 us) the
/// queue stands idle for the rest of it, measured in every frame.
///
/// A segment under [`MIN_OVERLAP_WORK`] that executes anything at all takes
/// units until it reaches it, never leaving its neighbour under it:
/// - the last units of the segment before, if they write no label: its waits
///   move earlier only past units that signal nothing;
/// - else the first units of the segment after, if they wait on nothing and
///   write no label: its signals move later only past units that wait on
///   nothing.
///
/// With `heavy` the segment before may also give one unit of more work than
/// the light ones, its last, under the conditions of [`UnitFacts::leads`].
///
/// Both are the moves [`plan_segments`] already makes, so a schedule that
/// completes in unit order still completes. No cut is added or removed.
fn lengthen(splits: u128, facts: &UnitFacts, heavy: bool, census: &mut SegmentCensus) -> u128 {
    let mut splits = splits;
    let mut start = 0;
    while start < facts.count {
        let bounds = |splits: u128, from: usize| segment_end(splits, from, facts.count);
        let end = bounds(splits, start);
        let short = facts.sum(start..end);
        let executes = (start..end).any(|unit| facts.commands & (1 << unit) != 0);
        if executes && short < MIN_OVERLAP_WORK {
            let before = (0..start).rev().find(|unit| *unit == 0 || splits & (1 << unit) != 0);
            let pulled = before.and_then(|before| {
                let (mut at, mut work) = (start, short);
                while work < MIN_OVERLAP_WORK && at > before + 1 && facts.moves(at - 1, facts.writes) {
                    at -= 1;
                    work = work.saturating_add(facts.work[at]);
                }
                let moves = heavy && work < MIN_OVERLAP_WORK && at > before + 1 && facts.leads(before, at - 1, start..end);
                if moves {
                    at -= 1;
                    work = work.saturating_add(facts.work[at]);
                }
                (work >= MIN_OVERLAP_WORK && facts.sum(before..at) >= MIN_OVERLAP_WORK).then_some((at, moves))
            });
            let pushed = || {
                let after = (end < facts.count).then(|| bounds(splits, end))?;
                let (mut at, mut work) = (end, short);
                while work < MIN_OVERLAP_WORK && at + 1 < after && facts.moves(at, facts.waits | facts.writes) {
                    work = work.saturating_add(facts.work[at]);
                    at += 1;
                }
                (work >= MIN_OVERLAP_WORK && facts.sum(at..after) >= MIN_OVERLAP_WORK).then_some(at)
            };
            if let Some((at, past_heavy)) = pulled {
                splits = splits & !(1 << start) | 1 << at;
                census.lengthened += 1;
                census.heavy_moved += u32::from(past_heavy);
            } else if let Some(at) = pushed() {
                splits = splits & !(1 << end) | 1 << at;
                census.lengthened += 1;
            } else {
                census.short_left += 1;
            }
        }
        start = bounds(splits, start);
    }
    splits
}

/// Where the segment holding unit `from` ends.
fn segment_end(splits: u128, from: usize, count: usize) -> usize {
    (from + 1..count).find(|unit| splits & (1 << unit) != 0).unwrap_or(count)
}

/// The fewest work items the units ahead of a wait must hold for the plan to
/// cut an execute in front of it (see [`plan_segments`]): below it the
/// boundary costs more than the overlap can return.
pub(crate) const MIN_OVERLAP_WORK: u32 = 8;

/// [`plan_segments`] for a direct queue that has met no wait yet and a
/// label no other queue waits on (a test's fresh queue).
#[cfg(test)]
pub(crate) fn label_segments(lists: &[&mut dyn Submitted]) -> Result<u128> {
    plan_segments(lists, labels::DIRECT_QUEUE, &labels::LabelWaiters::new(), &mut |_, _| Ok(Met::Open))
}

/// The counters of one batch plan against the former whole-segment rule
/// (cut only before a waiting unit once the segment wrote; every wait
/// before the segment, every signal after it). Plain locals; the counts are
/// published once per batch and compile out with the telemetry.
#[derive(Default)]
struct SegmentCensus {
    /// Units with a wait left open.
    waits: u32,
    /// Waiting units the former rule would have waited for before earlier
    /// units of their segment: those units now run ahead of the wait.
    waits_earlier_work: u32,
    /// Writing units the former rule would have signalled only after later
    /// units: their signal is now issued right after them.
    signals_earlier: u32,
    /// Writing units whose signal waits for the end of their segment.
    signals_deferred: u32,
    /// Waits the GPU had already completed: no `Wait`, no cut.
    completed: u32,
    /// Waits on a value nobody had written yet: the queue is held.
    unwritten: u32,
    /// Waiting units joined to a segment whose earlier units held little
    /// work (no cut), and the cuts kept, by the earlier units' work.
    light_joined: u32,
    /// Cuts moved to lengthen a short execute ([`lengthen`]).
    lengthened: u32,
    /// Of those, past a unit of more than [`MOVED_UNIT_WORK`]; and the short
    /// executes left as they were.
    heavy_moved: u32,
    short_left: u32,
    cut_work_small: u32,
    cut_work_medium: u32,
    cut_work_large: u32,
    /// Cuts after a unit another queue waits on, and cuts before a waiting
    /// unit of a segment that wrote: order needs both.
    after_foreign_write: u32,
    before_wait_after_write: u32,
    /// Executes of the plan.
    executes: u32,
    /// Cuts the former rule would not have made: the extra executes.
    extra: u32,
    /// The former rule's state: the segment so far wrote a label.
    former_writes: bool,
    /// The former rule's state: the previous unit wrote and was not cut after.
    former_after_write: bool,
}

impl SegmentCensus {
    fn unit(&mut self, unit: usize, cut: bool, waits: bool, sync: &labels::LabelSync) {
        let former_cut = sync.waits_any() && self.former_writes;
        if former_cut {
            self.former_writes = false;
        }
        if unit == 0 || cut {
            self.executes += 1;
        }
        if cut && !former_cut {
            self.extra += 1;
        }
        if waits {
            self.waits += 1;
            // The former segment started before this unit and did not cut here.
            if unit > 0 && !former_cut {
                self.waits_earlier_work += 1;
            }
        }
        if self.former_after_write && unit > 0 {
            if !cut {
                // The previous unit's signal follows this unit.
                self.signals_deferred += 1;
            } else if !former_cut {
                // The former segment went on past the previous writer.
                self.signals_earlier += 1;
            }
        }
        let writes = !sync.writes.is_empty();
        self.former_writes |= writes;
        self.former_after_write = writes;
    }

    /// A waiting unit after independent units of its segment: joined when
    /// they were `light`, else cut, counted by their work.
    fn light(&mut self, light: bool, work: u32) {
        match (light, work) {
            (true, _) => self.light_joined += 1,
            (false, 0..32) => self.cut_work_small += 1,
            (false, 32..256) => self.cut_work_medium += 1,
            (false, _) => self.cut_work_large += 1,
        }
    }

    /// A cut a write asks for: its signal goes out now (`after`), or ahead of
    /// a wait. A cut of neither kind is counted by [`Self::light`].
    fn write_cut(&mut self, after: bool, wrote: bool) {
        if after {
            self.after_foreign_write += 1;
        } else if wrote {
            self.before_wait_after_write += 1;
        }
    }

    fn publish(&self) {
        enginehook_telemetry::count!(labels::LABEL_CUTS_AFTER_WRITE, self.after_foreign_write);
        enginehook_telemetry::count!(labels::LABEL_CUTS_WAIT_AFTER_WRITE, self.before_wait_after_write);
        enginehook_telemetry::count!(labels::LABEL_CUTS_LIGHT_JOINED, self.light_joined);
        enginehook_telemetry::count!(labels::LABEL_CUTS_LENGTHENED, self.lengthened);
        enginehook_telemetry::count!(labels::LABEL_CUTS_HEAVY, self.heavy_moved);
        enginehook_telemetry::count!(labels::SHORT_EXECUTES_LEFT, self.short_left);
        enginehook_telemetry::count!(labels::LABEL_CUTS_WORK_SMALL, self.cut_work_small);
        enginehook_telemetry::count!(labels::LABEL_CUTS_WORK_MEDIUM, self.cut_work_medium);
        enginehook_telemetry::count!(labels::LABEL_CUTS_WORK_LARGE, self.cut_work_large);
        enginehook_telemetry::count!(labels::LABEL_WAIT_UNITS, self.waits);
        enginehook_telemetry::count!(labels::LABEL_WAITS_EARLIER_WORK, self.waits_earlier_work);
        enginehook_telemetry::count!(labels::LABEL_SIGNALS_EARLIER, self.signals_earlier);
        enginehook_telemetry::count!(labels::LABEL_SIGNALS_DEFERRED, self.signals_deferred);
        enginehook_telemetry::count!(labels::LABEL_EXECUTES, self.executes);
        enginehook_telemetry::count!(labels::LABEL_EXECUTES_EXTRA, self.extra);
        enginehook_telemetry::count!(labels::LABEL_WAITS_COMPLETED, self.completed);
        enginehook_telemetry::count!(labels::LABEL_WAITS_UNWRITTEN, self.unwritten);
    }
}

/// Calls `visit(unit, list, part)` for every execute unit of `lists` whose
/// index lies in `units`, in batch order.
pub(crate) fn each_unit(
    lists: &[&mut dyn Submitted],
    units: std::ops::Range<usize>,
    visit: &mut dyn FnMut(usize, &dyn Submitted, usize) -> Result<()>,
) -> Result<()> {
    let mut unit = 0;
    for list in lists.iter() {
        let parts = list.parts();
        if unit + parts <= units.start {
            unit += parts;
            continue;
        }
        for part in 0..parts {
            if unit >= units.end {
                return Ok(());
            }
            if unit >= units.start {
                visit(unit, &**list, part)?;
            }
            unit += 1;
        }
    }
    Ok(())
}

/// The label waits and writes of the units in `units`, each label once at its
/// highest value.
pub(crate) fn segment_labels(
    lists: &[&mut dyn Submitted],
    units: Range<usize>,
    waits: &mut Vec<(u8, u64)>,
    writes: &mut Vec<(u8, u64)>,
) -> Result<()> {
    fn raise(all: &mut Vec<(u8, u64)>, label: u8, value: u64) {
        match all.iter_mut().find(|(at, _)| *at == label) {
            Some((_, highest)) => *highest = value.max(*highest),
            None => all.push((label, value)),
        }
    }
    each_unit(lists, units, &mut |_, list, part| {
        list.read_labels(part, &mut |sync| {
            sync.waits.entries().for_each(|(label, value)| raise(waits, label, value));
            sync.writes.entries().for_each(|(label, value)| raise(writes, label, value));
            Ok(())
        })
        .map_err(named)
    })
}

/// The segments of a batch of `count` units cut at `splits`, as ranges.
pub(crate) fn segments(splits: u128, count: usize) -> impl Iterator<Item = std::ops::Range<usize>> {
    let mut start = 0;
    std::iter::from_fn(move || {
        if start >= count {
            return None;
        }
        let mut end = start + 1;
        while end < count && splits & (1 << end) == 0 {
            end += 1;
        }
        let range = start..end;
        start = end;
        Some(range)
    })
}

/// The submitted batches whose proof the frame host refused after the execute.
pub(super) static UNPROVEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The census of executed-but-unproven submissions.
pub fn unproven_submissions() -> u64 {
    UNPROVEN.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether `this` answers with the **list** table the console list publishes.
///
/// A submitted entry is a console list, not a queue: the check is against
/// [`crate::console::list::TABLE`]. The queue table this file owns is the
/// wrapper's own and would refuse every real list as `foreign-list`.
pub(super) fn ours(this: This) -> bool {
    if this.is_null() {
        return false;
    }
    // SAFETY: the COM prefix's first word is its table pointer, which every
    // live object named by a caller holds.
    unsafe {
        *this.cast::<*const *const ()>() == crate::console::list::TABLE.0.as_ptr()
    }
}

/// One submitted entry as a console list of `kind`, validated before any host
/// work.
///
/// A batch on the direct queue names direct lists and a batch on a compute
/// queue names compute lists: the other kind is `list-kind`, never executed in
/// place of the queue's own kind. A corrupt kind word is never read as either.
pub(super) fn console_list(this: This, kind: ListKind) -> Result<&'static ConsoleList> {
    if this.is_null() {
        return Err(named("null-list"));
    }
    if !ours(this) {
        return Err(named("foreign-list"));
    }
    let Some(list) = (unsafe { this.cast::<ConsoleList>().as_ref() }) else {
        return Err(named("foreign-list"));
    };
    if list.kind() != Some(kind) {
        return Err(named("list-kind"));
    }
    if list.faulted() {
        // A list a recording slot refused recorded nothing: it must not be
        // executed, and its close is not attempted either.
        return Err(named("console-list-faulted"));
    }
    Ok(list)
}

/// One submitted entry as a console list, mutably, for the submission's close.
pub(super) fn console_list_mut(this: This, kind: ListKind) -> Result<&'static mut ConsoleList> {
    // The check reads through a shared reference that ends before the mutable
    // one is formed from the caller's own pointer.
    console_list(this, kind)?;
    // SAFETY: `this` is one of this crate's live console list boxes and the
    // batch refuses a repeated pointer, so this is its only mutable borrow.
    Ok(unsafe { &mut *this.cast_mut().cast::<ConsoleList>() })
}

/// A named refusal the submission answers.
pub(super) fn named(shape: &'static str) -> Error {
    Error::Unsupported {
        step: Step::Execute,
        shape,
    }
}

/// The submission's argument facts, decided before any host work: a zero
/// token, an empty call, a null array or an undocumented flags word is refused
/// by name, never executed.
pub fn submit_shape(count: u32, lists: *const This, token: u64, flags: u32) -> Result<()> {
    if token == 0 {
        return Err(named("submit-token"));
    }
    if count == 0 {
        return Err(named("empty-execute"));
    }
    if count as usize > SUBMIT_LISTS {
        tracing::error!(count, bound = SUBMIT_LISTS, "STRICT STOP detail: one submission names more lists than the bound");
        return Err(named("submit-count"));
    }
    if lists.is_null() {
        return Err(named("submit-lists"));
    }
    if flags != EXECUTE_FLAGS_SINGLE && flags != EXECUTE_FLAGS_BATCH {
        return Err(named("execute-flags"));
    }
    Ok(())
}

/// The batch's mutable lists in fixed stack storage: at most [`SUBMIT_LISTS`]
/// entries (the bound [`submit_shape`] enforces), never a heap allocation.
pub(super) struct Targets {
    slots: [Option<&'static mut dyn Submitted>; SUBMIT_LISTS],
    len: usize,
}

impl Targets {
    /// The batch's lists as one mutable slice.
    pub(super) fn as_mut(&mut self) -> &mut [&'static mut dyn Submitted] {
        // SAFETY: `Option<&mut dyn T>` has the layout of `&mut dyn T` (null
        // niche), and exactly the first `len` slots are `Some` (see
        // `targets`, the only constructor).
        unsafe {
            std::slice::from_raw_parts_mut(
                self.slots.as_mut_ptr().cast::<&'static mut dyn Submitted>(),
                self.len,
            )
        }
    }

    /// Puts the lists of `next` behind these. The caller checked that they
    /// fit and that none is in both.
    pub(super) fn append(&mut self, mut next: Targets) {
        for slot in next.slots.iter_mut().take(next.len) {
            self.slots[self.len] = slot.take();
            self.len += 1;
        }
    }
}

/// The submitted entries as the batch's mutable lists, refusing a null entry, a
/// foreign object, a list of the other kind and the same list twice before any
/// close.
pub(super) fn targets(entries: &[This], kind: ListKind) -> Result<Targets> {
    if entries.len() > SUBMIT_LISTS {
        return Err(named("submit-count"));
    }
    // The batch is checked whole before any entry is borrowed mutably: one
    // pointer twice is a batch the wrapper refuses, never two borrows of one
    // list.
    for (index, entry) in entries.iter().enumerate() {
        if entry.is_null() {
            return Err(named("null-list"));
        }
        if entries[..index].contains(entry) {
            return Err(named("duplicate-list"));
        }
    }
    let mut out = Targets { slots: [const { None }; SUBMIT_LISTS], len: 0 };
    for entry in entries {
        out.slots[out.len] = Some(console_list_mut(*entry, kind)?);
        out.len += 1;
    }
    Ok(out)
}

/// The batch gate before any host work: a pool list whose latest submission
/// the title has not reopened (`ResetX` clears it) is
/// `console-list-not-reopened`, and a faulted list never executes. A sealed
/// frame list carries no submission value and is re-executed as it is.
pub(super) fn gate_all(lists: &[&mut dyn Submitted]) -> Result<()> {
    for list in lists.iter() {
        if !list.sealed() && list.submitted_value() != 0 {
            return Err(named("console-list-not-reopened"));
        }
    }
    for list in lists.iter() {
        if list.faulted() {
            return Err(named("console-list-faulted"));
        }
    }
    Ok(())
}

/// Checks every pool list of the batch closed by the title's hand-off `Close`
/// and closes an unsealed frame list exactly once, in order; the first refusal
/// stops the batch. A sealed frame list was closed by the title's creation
/// `Close` and is never closed again.
///
/// A refusal after an earlier list closed leaves that list closed but never
/// executed and unmarked. That is not unwound: every refusal here is a named
/// `STRICT STOP` of the submission slot (`stop_for`), so no later submit or
/// `ResetX` observes the half-closed batch. Undoing it would need a reopen
/// (`Reset`) on the allocator the title owns, which this layer must not do.
pub(super) fn close_all(lists: &mut [&mut dyn Submitted]) -> Result<()> {
    for list in lists.iter_mut() {
        if !list.sealed() {
            list.close_for_submission()?;
        }
    }
    Ok(())
}

/// The native handles of one batch (one per execute unit that holds host
/// commands), in fixed stack storage.
pub(super) type Handles = [Option<ID3D12CommandList>; SUBMIT_UNITS];

/// Every handle, resolved before the first close (a handle failure leaves no
/// list closed but unexecuted) into `handles`; then [`close_all`] and the list
/// lane's own post-close gate. A part with no host command is a unit without
/// a handle ([`Units::empty`]). Answers the units; more than [`SUBMIT_UNITS`]
/// is `submit-parts-count`.
fn prepare(lists: &mut [&mut dyn Submitted], handles: &mut Handles) -> Result<Units> {
    if lists.len() > SUBMIT_LISTS {
        return Err(named("submit-count"));
    }
    let mut units = Units::default();
    let mut held = 0;
    for list in lists.iter() {
        for part in 0..list.parts() {
            if units.count == SUBMIT_UNITS {
                return Err(named("submit-parts-count"));
            }
            if list.has_commands(part) {
                handles[held] = Some(list.handle(part)?);
                held += 1;
            } else {
                units.empty |= 1 << units.count;
            }
            units.count += 1;
        }
    }
    close_all(lists)?;
    for list in lists.iter() {
        list.ready()?;
    }
    Ok(units)
}

/// Empties every list's label sets once the submission took them.
fn clear_labels(lists: &[&mut dyn Submitted]) {
    for list in lists.iter() {
        list.clear_labels();
    }
}

/// Records `value` on every pool list of the batch; a sealed frame list keeps
/// no submission value (the title never resets it).
pub(super) fn mark_all(lists: &mut [&mut dyn Submitted], value: u64) {
    for list in lists.iter_mut() {
        if !list.sealed() {
            list.mark_submitted(value);
        }
    }
}

/// Records the queue clock (`clock`, the value on it) on every pool list of
/// the batch, as [`mark_all`] skips the sealed ones.
pub(super) fn stamp_all(lists: &mut [&mut dyn Submitted], clock: usize, value: u64) {
    #[cfg(feature = "diagnostics")]
    crate::measure::first_trace::submitted(clock, value, || lists.iter().map(|list| list.take_structures()).collect());
    for list in lists.iter_mut() {
        if !list.sealed() {
            list.stamp_clock(clock, value);
        }
    }
}

/// `lists` closed, as one submission on the queue `submit` puts it on; the
/// answer is its value.
fn submit_closed(
    lists: &mut [&mut dyn Submitted],
    submit: &mut dyn FnMut(&Submit<'_, '_>) -> Result<u64>,
) -> Result<u64> {
    gate_all(lists)?;
    let mut handles: Handles = [const { None }; SUBMIT_UNITS];
    let units = prepare(lists, &mut handles)?;
    let update = lists.iter().map(|list| list.take_update_wait()).max().unwrap_or(0);
    let batch = Batch { lists, units, handles: &handles[units.handles(0..units.count)], update };
    let value = submit(&Submit::Batch(&batch))?;
    clear_labels(lists);
    mark_all(lists, value);
    Ok(value)
}

/// The submission itself, over lists the caller has already validated: close
/// each pool list exactly once, submit the batch (sealed frame lists
/// included) in the frame host's order, and record the proof afterwards.
pub(super) fn submit_batch(order: &dyn FrameOrder, lists: &mut [&mut dyn Submitted], token: u64) -> Result<u64> {
    let value = submit_closed(lists, &mut |work| {
        let value = order.submit(work, &mut |_| {
            // The direct timeline has booked the batch and holds its order
            // lock. No ExecuteCommandLists for this batch has been issued.
            if crate::ray_regeneration::enabled() && let Submit::Batch(batch) = work {
                for list in batch.lists { list.reflections(); }
            }
        })?;
        if let Submit::Batch(batch) = work {
            crate::framegen::submitted(token, batch.handles, value);
        }
        Ok(value)
    })?;
    stamp_all(lists, 0, value);
    // The lists have their place in the queue: the retirement holds for them
    // until that value completed (`DirectLists`).
    for list in lists.iter() {
        super::open_lists::direct_list_submitted(list.open_key(), value);
    }
    proved(order, token, value)
}

/// Records `value` as the proof of a batch of the frame `token` names. A
/// refused proof is a batch that ran unproven: counted, and named by the
/// frame host's own shape.
fn proved(order: &dyn FrameOrder, token: u64, value: u64) -> Result<u64> {
    if let Err(error) = order.submitted(token, value) {
        UNPROVEN.fetch_add(1, Ordering::Relaxed);
        return Err(error);
    }
    Ok(value)
}

/// The slot on the direct queue: shape, entries and the batch. A short group
/// `look` finds next in the title's ring goes with it, and the title's own
/// call for that group finds it submitted ([`Ahead`]).
pub(super) fn run_submission(
    order: &dyn FrameOrder,
    ahead: &Ahead,
    look: &dyn Fn(&[This]) -> Look,
    count: u32,
    lists: *const This,
    token: u64,
    flags: u32,
) -> Result<u64> {
    submit_shape(count, lists, token, flags)?;
    // SAFETY: `submit_shape` proved the array and its count.
    let entries = unsafe { std::slice::from_raw_parts(lists, count as usize) };
    if let Some(value) = ahead.claim(entries)? {
        return proved(order, token, value);
    }
    let mut targets = targets(entries, ListKind::Direct)?;
    let on = enginehook_telemetry::ab_on!("group-ahead", true);
    let next = if on { ahead.take(look(entries), entries, &mut targets) } else { None };
    let value = submit_batch(order, targets.as_mut(), token)?;
    if let Some(next) = next {
        ahead.keep(next, value)?;
    }
    Ok(value)
}

/// The slot on a compute queue: the same shape, entry and batch decisions,
/// with the queue's own clock as the submission's value.
///
/// The token is the console call's own argument; it is not the frame host's
/// generation token and is not recorded as a proof.
pub(super) fn run_compute_submission(order: &ComputeOrder, count: u32, lists: *const This, token: u64, flags: u32) -> Result<u64> {
    submit_shape(count, lists, token, flags)?;
    // SAFETY: `submit_shape` proved the array and its count.
    let entries = unsafe { std::slice::from_raw_parts(lists, count as usize) };
    let mut targets = targets(entries, ListKind::Compute)?;
    let targets = targets.as_mut();
    let value = submit_closed(targets, &mut |work| order.submit(work))?;
    stamp_all(targets, order.clock(), value);
    // No longer open: the retirement holds this queue for them until that
    // value completed (`OpenLists`).
    for list in targets.iter() {
        order.clocks().lists().submitted(list.open_key(), order.slot(), value);
    }
    Ok(value)
}
