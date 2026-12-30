//! The published nodes and the hold of a freed structure a top-level
//! structure may still name.
//!
//! - **Result**: the memory of a bottom-level structure the title freed is
//!   never used again while a top-level structure built before the free can
//!   be traced: the GPU follows the address baked into the top-level
//!   structure, which no command list names.
//! - **Decision**: the title's free ([`super::free`]) and its top-level build
//!   / copy requests (`xdxr` batched build, copy). The title frees by a
//!   two-frame rule, never by a GPU fence.
//! - **Object**: per top-level node its newest recorded [`Content`]; per freed
//!   storage node the order number it must outlive.
//! - **Completion / retirement**: a freed storage node goes to the book once
//!   every top-level node with content had newer content recorded (a build
//!   or a copy on the title's own list) or was freed itself. The book then
//!   books every queue's value, and its clocks stay behind the list that
//!   recorded the newer content while that list is open or running. A
//!   content is as old as its instance list: a list written before a free may
//!   name the freed node, built or not; a list written after it is searched
//!   in the title's own source records ([`super::instances`], only while a
//!   freed node waits), and one it names waits again from that list on.
//!   Never a timer and never a frame count.
//! - **Failure**: [`TOP_NOT_A_NODE`], [`TOP_OFFSET`], [`TOP_CAPACITY`],
//!   [`COPY_LEVELS`], [`INSTANCES_RANGE`] and [`INSTANCES_UNWRITTEN`];
//!   each is a `STRICT STOP`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};

use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Backend, Key, QueueUse, ResourceBook};
use enginehook_d3d12::machine::memory::memory_detail::Waiting;
use enginehook_telemetry::{count, timed};
use foldhash::fast::FixedState;

use super::instances::List;
use super::{Answer, Covered, Needs, Node, PUBLISHED_TWICE, UNKNOWN_NODE, covering};

/// A top-level build whose destination is no published top-level node.
pub const TOP_NOT_A_NODE: Refusal = Refusal::new("bvh-top-level-not-a-node");
/// A top-level build or a copy at an offset inside a top-level node.
pub const TOP_OFFSET: Refusal = Refusal::new("bvh-top-level-node-offset");
/// A top-level build that may write past its node.
pub const TOP_CAPACITY: Refusal = Refusal::new("bvh-top-level-capacity");
/// A top-level build that reads instance descriptors past the end of every
/// live booked buffer.
pub const INSTANCES_RANGE: Refusal = Refusal::new("bvh-instances-range");
/// A copy between a top-level node and anything else.
pub const COPY_LEVELS: Refusal = Refusal::new("bvh-copy-crosses-levels");
/// A top-level build of an instance list (address and count) the title's
/// writer did not write since the last build of it.
pub const INSTANCES_UNWRITTEN: Refusal = Refusal::new("bvh-instances-not-written");

/// Bytes of one `D3D12_RAYTRACING_INSTANCE_DESC`.
pub const INSTANCE_BYTES: u64 = 64;

/// A bottom-level node: bytes behind its address.
#[derive(Clone, Copy)]
struct Storage {
    key: Key,
    size: u64,
    /// A streamed structure's prebuild answer, given when it was booked.
    answer: Option<Answer>,
}

/// What a top-level node's memory holds once the lists recorded so far ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    /// Nothing was ever built there: tracing it reads undefined memory.
    Never,
    /// A structure of no instances: every ray misses, no storage is named.
    Empty,
    /// Instances, from the list written at this order number.
    Instances(u64),
}

/// A top-level node and its newest recorded content.
#[derive(Clone, Copy)]
struct Top {
    key: Key,
    size: u64,
    content: Content,
    /// The presented frames before that content was recorded.
    frame: u64,
    /// The booked GPU ranges its last two instance buffers lie in (the
    /// title's two-slot ring, created and freed with the node): the book is
    /// searched once per buffer, not per build.
    instances: [Option<Covered>; 2],
    /// What was seen of its first build and the work around it.
    #[cfg(feature = "diagnostics")]
    watch: enginehook_d3d12::measure::first_trace::Watch,
}

/// A storage node the title freed: it outlives every content recorded at or
/// before `since`.
#[derive(Clone, Copy)]
struct Held {
    key: Key,
    size: u64,
    since: u64,
}

/// An instance list the title wrote and has not built yet.
#[derive(Clone, Copy)]
struct Written {
    descs: u64,
    count: u32,
    /// The prebuild's answer in the record the title builds from.
    needs: Needs,
    order: u64,
}

/// The held ranges as flat sorted lists, with the ones a list names; reused
/// by every search.
struct Scan {
    starts: Vec<u64>,
    sizes: Vec<u64>,
    named: Vec<bool>,
    /// One bit for each [`PIECE_SHIFT`] piece of addresses, by its number
    /// modulo [`PIECES`]: set when a held range touches such a piece. Nearly
    /// every instance names a live structure, and a clear bit says so without
    /// a search.
    pieces: [u64; PIECES / 64],
}

/// Pieces of 64 KiB, about the size of a structure's own range.
const PIECE_SHIFT: u32 = 16;
/// Bits of [`Scan::pieces`]; a power of two.
const PIECES: usize = 4096;

impl Scan {
    const fn new() -> Self {
        Self { starts: Vec::new(), sizes: Vec::new(), named: Vec::new(), pieces: [0; PIECES / 64] }
    }

    fn clear(&mut self) {
        self.starts.clear();
        self.sizes.clear();
        self.named.clear();
        self.pieces = [0; PIECES / 64];
    }

    /// Adds a held range; the ranges come in the order of their addresses.
    fn hold(&mut self, start: u64, size: u64) {
        self.starts.push(start);
        self.sizes.push(size);
        self.named.push(false);
        let last = start.saturating_add(size.max(1) - 1) >> PIECE_SHIFT;
        let first = start >> PIECE_SHIFT;
        if last - first >= PIECES as u64 {
            self.pieces = [u64::MAX; PIECES / 64];
            return;
        }
        for piece in first..=last {
            let bit = piece as usize % PIECES;
            self.pieces[bit / 64] |= 1 << (bit % 64);
        }
    }

    /// Marks the held range `address` lies in, if one does: the last start at
    /// or below it, as `held.range(..=address).next_back()` finds it.
    fn name(&mut self, address: u64) {
        let bit = (address >> PIECE_SHIFT) as usize % PIECES;
        if self.pieces[bit / 64] & (1 << (bit % 64)) == 0 {
            return;
        }
        let next = self.starts.partition_point(|&start| start <= address);
        if let Some(i) = next.checked_sub(1)
            && address - self.starts[i] < self.sizes[i]
        {
            self.named[i] = true;
        }
    }
}

struct Inner {
    /// Asked for by the exact address only, some twenty times a list.
    storage: HashMap<u64, Storage, FixedState>,
    tops: BTreeMap<u64, Top>,
    held: BTreeMap<u64, Held>,
    /// The bytes of `held`, and the most they ever were.
    held_bytes: u64,
    held_peak: u64,
    /// At most one per top-level structure of a frame.
    written: Vec<Written>,
    scan: Scan,
    /// The order of frees and written instance lists.
    order: u64,
}

/// `published GPU VA -> Key` of the node buffers this seam handed out, and
/// the freed ones a top-level structure may still name: an index, never an
/// owner (the book owns every buffer).
pub struct Nodes(Mutex<Inner>);

impl Nodes {
    pub const fn new() -> Self {
        Self(Mutex::new(Inner {
            storage: HashMap::with_hasher(FixedState::with_seed(0)),
            tops: BTreeMap::new(),
            held: BTreeMap::new(),
            held_bytes: 0,
            held_peak: 0,
            written: Vec::new(),
            scan: Scan::new(),
            order: 0,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn insert(&self, va: u64, key: Key, node: Node, size: u64) -> Result<(), Refusal> {
        let mut inner = self.lock();
        if inner.storage.contains_key(&va) || inner.tops.contains_key(&va) {
            return Err(PUBLISHED_TWICE);
        }
        match node {
            Node::TopLevel => {
                let top = Top {
                    key,
                    size,
                    content: Content::Never,
                    frame: 0,
                    instances: [None; 2],
                    #[cfg(feature = "diagnostics")]
                    watch: Default::default(),
                };
                inner.tops.insert(va, top).map(|_| ())
            }
            Node::ArenaBase | Node::BottomLevel => inner.storage.insert(va, Storage { key, size, answer: None }).map(|_| ()),
        };
        Ok(())
    }

    pub(super) fn get(&self, va: u64) -> Option<Key> {
        let inner = self.lock();
        inner.storage.get(&va).map(|s| s.key).or_else(|| inner.tops.get(&va).map(|t| t.key))
    }

    /// The bytes of the node published at `va`.
    pub(super) fn bytes(&self, va: u64) -> Option<u64> {
        let inner = self.lock();
        inner.storage.get(&va).map(|s| s.size).or_else(|| inner.tops.get(&va).map(|t| t.size))
    }

    /// The streamed structure booked at `va` was sized by `answer`.
    pub(super) fn sized(&self, va: u64, answer: Answer) {
        if let Some(storage) = self.lock().storage.get_mut(&va) {
            storage.answer = Some(answer);
        }
    }

    /// The answer the streamed structure at `va` was sized by.
    pub(super) fn answer(&self, va: u64) -> Option<Answer> {
        self.lock().storage.get(&va)?.answer
    }

    /// The title freed the node at `va`: the keys the book may retire now.
    /// A storage node waits while any top-level node has instances.
    pub(super) fn freed(&self, va: u64) -> Result<Vec<Key>, Refusal> {
        let mut inner = self.lock();
        let mut due = Vec::new();
        if let Some(top) = inner.tops.remove(&va) {
            due.push(top.key);
            inner.settle(&mut due);
            return Ok(due);
        }
        let storage = inner.storage.remove(&va).ok_or(UNKNOWN_NODE)?;
        if inner.oldest_content().is_none() {
            due.push(storage.key);
            return Ok(due);
        }
        inner.order += 1;
        let since = inner.order;
        inner.held.insert(va, Held { key: storage.key, size: storage.size, since });
        inner.held_bytes += storage.size;
        inner.held_peak = inner.held_peak.max(inner.held_bytes);
        count!(super::FREE_HELD, storage.size);
        Ok(due)
    }

    /// The title wrote the instance list `list`: the freed nodes it names wait
    /// for the content after it, and it may name every node freed from now
    /// on until it is built and replaced. A list of no instances names none
    /// and takes no order.
    pub(super) fn written(&self, list: &List<'_>) -> Result<(), Refusal> {
        let mut inner = self.lock();
        if list.count != 0 {
            let order = inner.order + 1;
            if !inner.held.is_empty() {
                inner.restart_named(list, order);
            }
            inner.order = order;
            inner.written.retain(|written| written.descs != list.descs);
        }
        let order = inner.order;
        inner.written.push(Written { descs: list.descs, count: list.count, needs: list.needs, order });
        Ok(())
    }

    /// A top-level build into `dest` reading `count` instance descriptors at
    /// GPU address `descs`: refused when the result the title's prebuild
    /// answered for that list does not fit, else the keys the book may retire
    /// now and the scratch bytes of the same answer.
    pub(super) fn top_built<B: Backend>(
        &self,
        book: &ResourceBook<B>,
        dest: u64,
        descs: u64,
        count: u32,
    ) -> Result<(Vec<Key>, u64), Refusal> {
        let mut inner = self.lock();
        let top = inner.top_of(dest)?.ok_or(TOP_NOT_A_NODE)?;
        if let Some(top) = inner.tops.get_mut(&top) {
            let len = u64::from(count) * INSTANCE_BYTES;
            if count > 0 && !top.instances.iter().flatten().any(|kept| kept.holds(descs, len) && kept.is_live(book)) {
                top.instances = [Some(covering(book, descs, len).ok_or(INSTANCES_RANGE)?), top.instances[0]];
            }
        }
        let list = inner.written.iter().position(|list| (list.descs, list.count) == (descs, count));
        let list = list.ok_or(INSTANCES_UNWRITTEN)?;
        let Written { needs, order, .. } = inner.written[list];
        if let Some(top) = inner.tops.get_mut(&top) {
            if needs.result > top.size {
                return Err(TOP_CAPACITY);
            }
            top.content = if count == 0 { Content::Empty } else { Content::Instances(order) };
            top.frame = book.freed().frame();
        }
        // In order: the title builds the lists as it wrote them.
        inner.written.remove(list);
        let mut due = Vec::new();
        inner.settle(&mut due);
        Ok((due, needs.scratch))
    }

    /// A structure copy `dest <- source` was recorded: a top-level
    /// destination now holds the source's content.
    pub(super) fn copied(&self, dest: u64, source: u64) -> Result<Vec<Key>, Refusal> {
        let mut inner = self.lock();
        let mut due = Vec::new();
        match (inner.top_of(dest)?, inner.top_of(source)?) {
            (None, None) => {}
            (Some(dest), Some(source)) => {
                let content = inner.tops.get(&source).map_or(Content::Never, |top| top.content);
                if let Some(top) = inner.tops.get_mut(&dest) {
                    top.content = content;
                }
                inner.settle(&mut due);
            }
            _ => return Err(COPY_LEVELS),
        }
        Ok(due)
    }

    /// The content of the top-level node published at `va` (`None`: no
    /// top-level node starts there).
    pub fn content(&self, va: u64) -> Option<Content> {
        self.lock().tops.get(&va).map(|top| top.content)
    }

    /// Every top-level node for the failure report (address, bytes, content
    /// and the frame it was recorded in) and what waits for them. `None`: the index is busy (a stop
    /// inside it does not wait for itself).
    pub fn describe(&self) -> Option<String> {
        let inner = self.0.try_lock().ok()?;
        let line = |(va, top): (&u64, &Top)| format!("{va:#x}+{:#x} {:?} frame {}", top.size, top.content, top.frame);
        let tops = inner.tops.iter().map(line).collect::<Vec<_>>().join(", ");
        Some(format!("{tops}; freed and waiting: {} of {:#x} bytes, at most {:#x}", inner.held.len(), inner.held_bytes, inner.held_peak))
    }

    /// Published nodes (a freed one is not published, waiting or not).
    pub fn len(&self) -> usize {
        let inner = self.lock();
        inner.storage.len() + inner.tops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Freed storage nodes waiting for a top-level structure to go.
    pub fn held(&self) -> usize {
        self.lock().held.len()
    }

    /// [`Nodes::held`] with their bytes, for the memory report.
    pub fn waiting(&self) -> Waiting {
        let inner = self.lock();
        Waiting { count: inner.held.len() as u64, bytes: inner.held_bytes, peak: inner.held_peak }
    }
}

impl Default for Nodes {
    fn default() -> Self {
        Self::new()
    }
}

impl Inner {
    /// The lowest order number of any top-level content with instances, or of
    /// a list written and not built yet (`None`: no top-level node can name a
    /// bottom-level structure).
    fn oldest_content(&self) -> Option<u64> {
        let order = |top: &Top| if let Content::Instances(order) = top.content { Some(order) } else { None };
        let written = self.written.iter().filter(|list| list.count != 0).map(|list| list.order);
        self.tops.values().filter_map(order).chain(written).min()
    }

    /// The top-level node `va` names: `None` outside every one,
    /// [`TOP_OFFSET`] inside one but not at its first byte.
    fn top_of(&self, va: u64) -> Result<Option<u64>, Refusal> {
        match self.tops.range(..=va).next_back() {
            Some((&start, _)) if start == va => Ok(Some(start)),
            Some((&start, top)) if va - start < top.size => Err(TOP_OFFSET),
            _ => Ok(None),
        }
    }

    /// Moves to `due` every held node older than all top-level content.
    fn settle(&mut self, due: &mut Vec<Key>) {
        if self.held.is_empty() {
            return;
        }
        let oldest = self.oldest_content();
        self.held.retain(|_, held| {
            let waits = oldest.is_some_and(|oldest| held.since >= oldest);
            if !waits {
                count!(super::HELD_RETIRED, held.size);
                self.held_bytes -= held.size;
                due.push(held.key);
            }
            waits
        });
    }

    /// The held nodes `list` names wait from `now` on.
    fn restart_named(&mut self, list: &List<'_>, now: u64) {
        count!(super::INSTANCES_READ, list.count);
        timed!(super::INSTANCES_SCAN, {
            let scan = &mut self.scan;
            scan.clear();
            for (&start, held) in &self.held {
                scan.hold(start, held.size);
            }
            for &address in list.addresses {
                scan.name(address);
            }
            for (held, &named) in self.held.values_mut().zip(&scan.named) {
                if named {
                    held.since = now;
                }
            }
        });
    }
}

/// Retires every key of `due` behind every engine queue's issued value (the
/// book reads them at release); the first refusal, after all were tried.
pub(super) fn retire<B: Backend>(book: &ResourceBook<B>, due: Vec<Key>) -> Result<(), Refusal> {
    let mut outcome = Ok(());
    for key in due {
        if let Err(refusal) = book.release(key, QueueUse::NONE) {
            outcome = outcome.and(Err(refusal));
        }
    }
    outcome
}

#[cfg(feature = "diagnostics")]
mod watched;

#[cfg(test)]
#[path = "tests/scan.rs"]
mod tests_scan;
