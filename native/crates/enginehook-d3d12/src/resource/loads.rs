//! What the uploads know of the disk.
//!
//! DirectStorage writes a resource outside the upload queues and proves it by
//! its own fence and status. A load therefore takes no upload value: it is
//! **noted** here with the part it writes. A record that meets a noted load not
//! proven yet is **held**: its lists stay on the CPU until the disk is done,
//! and only then does a submit send them. No D3D12 queue ever stands behind
//! the disk.
//!
//! **A closed type.** What a held record waits for is a [`Behind`]: one value
//! per DirectStorage queue, waited on the CPU, and nothing else. An upload
//! behind an engine queue closes a cycle of GPU waits across the queues;
//! it cannot be written:
//!
//! ```
//! use enginehook_contract::plan::LoadLane;
//! use enginehook_d3d12::resource::loads::Behind;
//! assert!(!Behind::load(LoadLane::Textures, 626).is_none());
//! ```
//!
//! `upload-copy-wait-engine`, the same with an engine queue's point:
//!
//! ```compile_fail,E0277
//! use enginehook_core::point::{Point, QueueId};
//! use enginehook_d3d12::resource::loads::Behind;
//! let behind = Behind::from(Point::Queue(QueueId::Direct, 626));
//! ```
//!
//! **Values.** A held record is given an upload value like any other, so its
//! caller has a proof to keep, and runs at a later one, the value it is
//! **sent** at. Its route's fence passing the given value says nothing of it:
//! [`Loads::bound`] keeps the clock the proofs are read from below it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, MutexGuard, OnceLock};

use enginehook_contract::plan::LoadLane;
use enginehook_contract::refusal::Refusal;
#[cfg(any(test, feature = "test-vendor-ags"))]
use windows::Win32::Graphics::Direct3D12::ID3D12Fence;

use super::upload_order::Engine;
use super::upload_region::Region;
use crate::storage::Lane;

/// The loads a held record waits for: per DirectStorage queue the value that
/// proves them, 0 for none. Nothing else can hold an upload (module doc).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Behind {
    loads: [u64; LoadLane::COUNT],
}

impl Behind {
    pub const NONE: Behind = Behind { loads: [0; LoadLane::COUNT] };

    /// Behind the load `value` of `lane`.
    pub fn load(lane: LoadLane, value: u64) -> Self {
        let mut loads = [0; LoadLane::COUNT];
        loads[lane.index()] = value;
        Self { loads }
    }

    /// Behind both.
    #[must_use]
    pub fn and(mut self, other: Self) -> Self {
        for (mine, theirs) in self.loads.iter_mut().zip(other.loads) {
            *mine = (*mine).max(theirs);
        }
        self
    }

    pub fn is_none(&self) -> bool {
        *self == Self::NONE
    }

    /// Whether queues that proved `proven` are past it.
    fn landed(&self, proven: &[u64; LoadLane::COUNT]) -> bool {
        self.loads.iter().zip(proven).all(|(value, proven)| value <= proven)
    }

    /// The queues it names, each with its value.
    fn each(self) -> impl Iterator<Item = (LoadLane, u64)> {
        LoadLane::ALL.into_iter().map(move |lane| (lane, self.loads[lane.index()])).filter(|&(_, value)| value != 0)
    }
}

/// A DirectStorage queue as the uploads ask it. Made by
/// [`GpuStorage::disks`](crate::storage::GpuStorage::disks) only.
pub struct Disk(Source);

enum Source {
    // VINT, 2026-12-31. Converted content has no independent BC queue.
    // Never alias another queue's progress onto this clock.
    Absent,
    Lane(Arc<Lane>),
    /// A test's disk: a fence the test signals.
    #[cfg(any(test, feature = "test-vendor-ags"))]
    Fence(ID3D12Fence),
}

impl Disk {
    pub(crate) fn absent() -> Self {
        Self(Source::Absent)
    }

    pub(crate) fn lane(lane: Arc<Lane>) -> Self {
        Self(Source::Lane(lane))
    }

    /// A disk that proves its loads when the test signals `fence`.
    #[doc(hidden)]
    #[cfg(any(test, feature = "test-vendor-ags"))]
    pub fn of_test(fence: ID3D12Fence) -> Self {
        Self(Source::Fence(fence))
    }

    /// The newest value proven as last read: no submit, no lock.
    fn seen(&self) -> u64 {
        match &self.0 {
            Source::Absent => 0,
            Source::Lane(lane) => lane.proven_seen(),
            #[cfg(any(test, feature = "test-vendor-ags"))]
            Source::Fence(fence) => passed(fence),
        }
    }

    /// The newest value proven now, of what the queue was handed; a failed
    /// load is its stop.
    fn landed(&self) -> u64 {
        match &self.0 {
            Source::Absent => 0,
            Source::Lane(lane) => lane.landed(),
            #[cfg(any(test, feature = "test-vendor-ags"))]
            Source::Fence(fence) => passed(fence),
        }
    }

    /// [`Self::landed`], for who waits for the answer: closes and submits the
    /// queue's open batch first.
    fn proven(&self) -> u64 {
        match &self.0 {
            Source::Absent => 0,
            Source::Lane(lane) => lane.proven(),
            #[cfg(any(test, feature = "test-vendor-ags"))]
            Source::Fence(fence) => passed(fence),
        }
    }

    /// Waits on the CPU until `value` is proven, as long as the disk takes.
    fn wait(&self, value: u64) -> Result<(), Refusal> {
        match &self.0 {
            Source::Absent => if value == 0 { Ok(()) } else { Err(crate::storage::FENCE_FAILED) },
            Source::Lane(lane) => lane.wait(value),
            #[cfg(any(test, feature = "test-vendor-ags"))]
            Source::Fence(fence) => {
                crate::fence::block_until(fence, value).map_err(|_| crate::storage::WAIT_EVENT)?;
                if passed(fence) >= value { Ok(()) } else { Err(crate::storage::FENCE_FAILED) }
            }
        }
    }
}

#[cfg(any(test, feature = "test-vendor-ags"))]
fn passed(fence: &ID3D12Fence) -> u64 {
    // SAFETY: a live fence.
    match unsafe { fence.GetCompletedValue() } {
        // A removed device proves nothing.
        u64::MAX => 0,
        value => value,
    }
}

/// What a record touches, as its lease states it.
#[derive(Clone, Copy)]
pub(super) struct Names {
    /// 0: none.
    pub resources: [usize; 2],
    pub regions: [Region; 2],
    /// It only reads that one.
    pub reads: [bool; 2],
    /// Copies alone, on the copy route: nothing of a resource but the parts it
    /// names (no layout move).
    pub copies: bool,
}

impl Names {
    /// The route the record runs on.
    pub fn engine(&self) -> Engine {
        if self.copies { Engine::Copy } else { Engine::Direct }
    }

    fn each(&self) -> impl Iterator<Item = (usize, Region, bool)> {
        let of = *self;
        (0..2).filter(move |&i| of.resources[i] != 0).map(move |i| (of.resources[i], of.regions[i], of.reads[i]))
    }

    /// Whether the two must run in the order they were recorded: they share a
    /// resource, and the same part of it with one of the two writing, unless
    /// one is more than copies.
    fn ordered_with(&self, other: &Names) -> bool {
        let copies = self.copies && other.copies;
        self.each().any(|(resource, region, reads)| {
            other.each().any(|(theirs, part, read)| {
                resource == theirs && (!copies || (region.meets(&part) && !(reads && read)))
            })
        })
    }
}

/// A load on its way: what it writes, until its queue proved `value`.
struct Note {
    value: u64,
    resource: usize,
    region: Region,
}

/// A record kept on the CPU, then on its way.
pub(super) struct Held {
    /// The value its caller has.
    pub value: u64,
    pub behind: Behind,
    names: Names,
    /// An engine list may read it without asking for its proof.
    pub visible: bool,
    /// Its staging slices: they return with the value it is sent at.
    pub staging: Vec<(u64, u64)>,
    /// The value it runs at; 0 while it is on the CPU.
    sent: u64,
    /// When it was recorded (measuring build).
    since: u64,
}

impl Held {
    pub fn new(value: u64, behind: Behind, names: &Names, visible: bool, staging: Vec<(u64, u64)>) -> Self {
        Self { value, behind, names: *names, visible, staging, sent: 0, since: enginehook_telemetry::stamp() }
    }
}

/// A held record that left the CPU.
pub(super) struct Sent {
    pub engine: Engine,
    pub value: u64,
    pub visible: bool,
    pub staging: Vec<(u64, u64)>,
    /// When it was recorded (measuring build).
    #[cfg_attr(not(feature = "telemetry"), allow(dead_code))]
    pub since: u64,
}

#[derive(Default)]
struct Table {
    /// Per DirectStorage queue the loads on their way, oldest first.
    notes: [VecDeque<Note>; LoadLane::COUNT],
    /// The held records that have not run, in the order they were recorded,
    /// which is the order they are sent in.
    held: VecDeque<Held>,
}

impl Table {
    fn waiting(&self) -> impl Iterator<Item = &Held> {
        self.held.iter().filter(|h| h.sent == 0)
    }
}

/// The loads on their way and the records held behind them. A leaf lock: no
/// other is taken under it.
pub(super) struct Loads {
    disks: OnceLock<[Disk; LoadLane::COUNT]>,
    table: crate::locks::TimedMutex<Table>,
    /// Notes in the table (read without its lock by every record).
    noted: AtomicUsize,
    /// Held records on the CPU, those of them an engine list may read, and
    /// all that have not run. Raised under the submit lock before a value at
    /// or above the record's can be signalled.
    waiting: AtomicUsize,
    visible: AtomicUsize,
    unfinished: AtomicUsize,
}

impl Default for Loads {
    fn default() -> Self {
        Self {
            disks: OnceLock::new(),
            table: crate::locks::TimedMutex::new(&crate::locks::RESOURCE_LOADS, Table::default()),
            noted: AtomicUsize::new(0),
            waiting: AtomicUsize::new(0),
            visible: AtomicUsize::new(0),
            unfinished: AtomicUsize::new(0),
        }
    }
}

impl Loads {
    fn lock(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Binds the DirectStorage queues, by [`LoadLane::index`]; once.
    pub fn bind(&self, disks: [Disk; LoadLane::COUNT]) -> Result<(), Refusal> {
        self.disks.set(disks).map_err(|_| super::backend::STORAGE_INSTALLED)
    }

    fn read(&self, of: impl Fn(&Disk) -> u64) -> [u64; LoadLane::COUNT] {
        match self.disks.get() {
            Some(disks) => std::array::from_fn(|i| of(&disks[i])),
            None => [0; LoadLane::COUNT],
        }
    }

    /// Notes the load `value` of `lane` into `region` of `resource`.
    pub fn note(&self, lane: LoadLane, value: u64, resource: usize, region: Region) {
        let seen = self.read(Disk::seen);
        let mut table = self.lock();
        self.prune(&mut table, &seen);
        table.notes[lane.index()].push_back(Note { value, resource, region });
        self.noted.fetch_add(1, Ordering::SeqCst);
    }

    fn prune(&self, table: &mut Table, seen: &[u64; LoadLane::COUNT]) {
        for (notes, &seen) in table.notes.iter_mut().zip(seen) {
            while notes.front().is_some_and(|n| n.value <= seen) {
                notes.pop_front();
                self.noted.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    /// Whether a record may have to be held at all: two loads.
    pub fn any(&self) -> bool {
        self.noted.load(Ordering::SeqCst) != 0 || self.waiting.load(Ordering::SeqCst) != 0
    }

    /// What a record of `names` must run after: the loads not known proven
    /// whose part it meets, and any held record still on the CPU that it must
    /// not overtake ([`Names::ordered_with`]; then possibly [`Behind::NONE`]: its place in the order is all it
    /// waits for). `None`: nothing, it records as ever.
    pub fn behind(&self, names: &Names) -> Option<Behind> {
        let seen = self.read(Disk::seen);
        let mut table = self.lock();
        self.prune(&mut table, &seen);
        let mut hold = table.waiting().any(|h| h.names.ordered_with(names));
        let mut behind = Behind::NONE;
        for lane in LoadLane::ALL {
            for note in table.notes[lane.index()].iter().filter(|n| n.value > seen[lane.index()]) {
                if names.each().any(|(resource, region, _)| resource == note.resource && region.meets(&note.region)) {
                    behind = behind.and(Behind::load(lane, note.value));
                    hold = true;
                }
            }
        }
        hold.then_some(behind)
    }

    /// Reads what the queues proved, so that [`Self::behind`] answers for now.
    /// Submits nothing: the caller of a load closes its batch.
    pub fn look(&self) {
        self.read(Disk::landed);
    }

    /// Keeps a record on the CPU. Under the submit lock, before any value at
    /// or above its own can be signalled.
    pub fn hold(&self, held: Held) {
        let mut table = self.lock();
        debug_assert!(table.held.back().is_none_or(|h| h.value < held.value), "held in value order");
        self.unfinished.fetch_add(1, Ordering::SeqCst);
        self.waiting.fetch_add(1, Ordering::SeqCst);
        if held.visible {
            self.visible.fetch_add(1, Ordering::SeqCst);
        }
        table.held.push_back(held);
    }

    /// Whether a held record is still on the CPU.
    pub fn waiting(&self) -> bool {
        self.waiting.load(Ordering::SeqCst) != 0
    }

    /// Whether one an engine list may read is.
    pub fn visible_waiting(&self) -> bool {
        self.visible.load(Ordering::SeqCst) != 0
    }

    /// The given values of the held records that may leave: from the oldest,
    /// as long as each one's loads are proven. None on the CPU: one load.
    pub fn ready(&self) -> Vec<u64> {
        if !self.waiting() {
            return Vec::new();
        }
        let all = self.lock().waiting().fold(Behind::NONE, |all, h| all.and(h.behind));
        // Outside the table's lock: a proof takes its queue's.
        let mut proven = [0; LoadLane::COUNT];
        if let Some(disks) = self.disks.get() {
            for (lane, _) in all.each() {
                proven[lane.index()] = disks[lane.index()].proven();
            }
        }
        self.lock().waiting().take_while(|h| h.behind.landed(&proven)).map(|h| h.value).collect()
    }

    /// What the first `count` held records on the CPU touch.
    pub fn leaving(&self, count: usize) -> Vec<Names> {
        self.lock().waiting().take(count).map(|h| h.names).collect()
    }

    /// The first `count` held records on the CPU went to the queue, at
    /// `first` and the values after it. Under the submit lock, after the open
    /// value went past them. Each one stays counted until [`Self::settled`].
    pub fn sent(&self, count: usize, first: u64) -> Vec<Sent> {
        let mut table = self.lock();
        table.held.iter_mut().filter(|h| h.sent == 0).take(count).zip(first..).map(|(h, value)| {
            h.sent = value;
            Sent { engine: h.names.engine(), value, visible: h.visible, staging: std::mem::take(&mut h.staging), since: h.since }
        }).collect()
    }

    /// The submitter booked what [`Self::sent`] answered: whoever finds
    /// nothing on the CPU now finds the value it needs elsewhere.
    pub fn settled(&self, count: usize, visible: usize) {
        self.visible.fetch_sub(visible, Ordering::SeqCst);
        self.waiting.fetch_sub(count, Ordering::SeqCst);
    }

    /// The clock the proofs of a route are read from, when its lists up to
    /// `raw` ran: below its oldest held record that has not. Read `raw` first.
    /// None held: one load.
    pub fn bound(&self, engine: Engine, raw: u64) -> u64 {
        if self.unfinished.load(Ordering::SeqCst) == 0 {
            return raw;
        }
        let mut table = self.lock();
        let before = table.held.len();
        table.held.retain(|h| h.names.engine() != engine || h.sent == 0 || h.sent > raw);
        self.unfinished.fetch_sub(before - table.held.len(), Ordering::SeqCst);
        table.held.iter().find(|h| h.names.engine() == engine).map_or(raw, |h| raw.min(h.value - 1))
    }

    /// Whether `value` was given to a held record that has not run.
    pub fn holds(&self, value: u64) -> bool {
        self.unfinished.load(Ordering::SeqCst) != 0 && self.lock().held.iter().any(|h| h.value == value)
    }

    /// Whether any held record has not run.
    pub fn unfinished(&self) -> bool {
        self.unfinished.load(Ordering::SeqCst) != 0
    }

    /// The loads in the way of the held records at or below `value` that are
    /// on the CPU.
    pub fn upto(&self, value: u64) -> Behind {
        if !self.waiting() {
            return Behind::NONE;
        }
        self.lock().waiting().take_while(|h| h.value <= value).fold(Behind::NONE, |all, h| all.and(h.behind))
    }

    /// The newest value a held record at or below `value` was sent at; 0:
    /// none that has not run.
    pub fn sent_upto(&self, value: u64) -> u64 {
        if !self.unfinished() {
            return 0;
        }
        self.lock().held.iter().take_while(|h| h.value <= value).map(|h| h.sent).max().unwrap_or(0)
    }

    /// The loads in the way of the newest held record an engine list may
    /// read, and of every one before it. `None`: no such record is on the CPU.
    pub fn before_visible(&self) -> Option<Behind> {
        let table = self.lock();
        let last = table.waiting().filter(|h| h.visible).last()?.value;
        Some(table.waiting().take_while(|h| h.value <= last).fold(Behind::NONE, |all, h| all.and(h.behind)))
    }

    /// Waits on the CPU for every load `behind` names.
    pub fn wait(&self, behind: Behind) -> Result<(), Refusal> {
        for (lane, value) in behind.each() {
            self.disks.get().ok_or(super::backend::STORAGE_NOT_INSTALLED)?[lane.index()].wait(value)?;
        }
        Ok(())
    }

    /// For the reports: how many held records have not run, and the oldest as
    /// `(value given, value sent, loads it waits)`; no answer while the table
    /// is busy.
    pub fn oldest(&self) -> Option<(usize, u64, u64, [u64; LoadLane::COUNT])> {
        let table = self.table.try_lock().ok()?;
        table.held.front().map(|h| (table.held.len(), h.value, h.sent, h.behind.loads))
    }
}

#[cfg(test)]
#[path = "tests_loads.rs"]
pub(crate) mod tests;
