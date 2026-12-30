//! Reuse of retired small buffers: what a PC title's buffer pool does
//! instead of a `CreatePlacedResource` and a `Release` per short-lived
//! buffer.
//!
//! The engine makes and releases about a hundred small buffers a frame. A
//! retired one ([`ResourceBook::collect`]: copy and queue clocks passed, the
//! book the sole owner) whose exact shape a later create asks for is handed
//! back instead of being dropped: the same `ID3D12Resource`, its own heap
//! range kept, its persistent mapping kept. Nothing else changes:
//!
//! - **Content.** A reused buffer holds no content: its written mark is
//!   cleared ([`HostBuffer::reuse`]), so the first-content decision of the
//!   create and of the uploader is the one a fresh buffer takes. Its old
//!   bytes are as undefined as those of a new resource placed over a reused
//!   range (pool blocks are `CREATE_NOT_ZEROED`).
//! - **GPU address.** The book indexes the address at booking and removes
//!   it at collect: the retired entry left the index before the buffer is
//!   kept here, and the new booking inserts it again.
//! - **State.** A buffer decays to `COMMON` when the lists that used it
//!   complete (D3D12 implicit state decay applies to every buffer), and the
//!   retirement proved they did: the reused buffer starts where a fresh one
//!   starts. Upload memory stays `GENERIC_READ`.
//! - **Identity.** Only a buffer whose COM reference the book holds alone is
//!   kept ([`sole_reference`]): the engine dropped its own reference after
//!   its release. Anything still holding one sends the buffer to the
//!   release thread as before.
//! - **Memory.** A kept buffer's range stays allocated in its pool: the
//!   allocator's bytes, the pools' used bytes and the memory gauge count it
//!   as used. The shelf is bounded ([`SHELF_BYTES`], [`SHELF_ITEMS`]) and
//!   ages out what no create asked for ([`MAX_AGE`] puts).
//! - **Lock.** Title threads take while the collector keeps, and the holder
//!   can be preempted. Under the lock there are only link updates on storage
//!   made up front ([`Shelf`]): no COM call, no drop, no allocation, at most
//!   [`KEEP_RUN`] keeps per hold. A take never waits for the holder: after a
//!   short spin it is a miss, and the create places a fresh buffer, as it
//!   does for any shape the shelf does not hold.
//!
//! Exact key: purpose, flags and size. A larger buffer is never handed out
//! for a smaller request (its `Width` is the D3D12 resource's, which whole-
//! resource copies and views see). `GpuOnly`, persistently mapped `Upload` and
//! `Readback` buffers of at most [`RECYCLE_MAX`] bytes in a pool block are
//! kept; a CPU-written buffer with staging slots is not. A readback buffer
//! stays in `COPY_DEST`, the one state of its heap, and its reader is told
//! by the copy's own proof when the bytes are there, never by the bytes.
//!
//! [`ResourceBook::collect`]: enginehook_core::resources::ResourceBook::collect

use std::collections::HashMap;
use std::sync::TryLockError;

use enginehook_contract::plan::{BufferFlags, BufferPlan, Purpose};
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::buffer::HostBuffer;

counters! {
    // A create answered from the shelf (no driver call).
    pub RECYCLE_HIT = "d3d12/recycle-hit";
    // A recyclable create the shelf could not answer.
    pub RECYCLE_MISS = "d3d12/recycle-miss";
    // Of the misses: takes that found the shelf held (not looked up).
    pub RECYCLE_BUSY = "d3d12/recycle-busy";
    // A retired buffer kept on the shelf; units = bytes.
    pub RECYCLE_KEPT = "d3d12/recycle-kept";
    // A kept buffer aged out or pushed out to the release thread.
    pub RECYCLE_EVICTED = "d3d12/recycle-evicted";
    // A retired buffer not kept: its COM reference is shared.
    pub RECYCLE_SHARED = "d3d12/recycle-shared";
    // A retired buffer not kept: the shelf is full.
    pub RECYCLE_FULL = "d3d12/recycle-full";
}

/// Largest buffer kept (the small-buffer bound of the adapter).
pub const RECYCLE_MAX: u64 = 64 * 1024;
/// Bytes the shelf holds at most.
pub const SHELF_BYTES: u64 = 32 * 1024 * 1024;
/// Buffers the shelf holds at most.
pub const SHELF_ITEMS: usize = 4096;
/// A kept buffer no create took within this many puts goes back.
pub const MAX_AGE: u64 = 4096;
/// Aged buffers one put sends back at most: more than the one it adds, so
/// aged buffers never pile up, and a bounded hold.
const EVICT_PER_PUT: usize = 2;
/// Keeps per hold of the shelf's lock.
pub const KEEP_RUN: usize = 16;
/// Tries of a take on a held shelf before it is a miss (well under a
/// microsecond; a fresh placed buffer costs tens).
const TAKE_SPINS: usize = 64;

/// The exact shape a reused buffer must have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RecycleKey {
    size: u64,
    purpose: Purpose,
    flags: BufferFlags,
}

impl RecycleKey {
    /// The key of a recyclable shape, `None` for every other.
    pub fn of(size: u64, purpose: Purpose, flags: BufferFlags) -> Option<Self> {
        let kept = matches!(purpose, Purpose::GpuOnly | Purpose::Upload { persistent_map: true } | Purpose::Readback);
        (kept && size != 0 && size <= RECYCLE_MAX).then_some(Self { size, purpose, flags })
    }

    pub fn of_plan(plan: &BufferPlan) -> Option<Self> {
        Self::of(plan.size, plan.purpose, plan.flags)
    }

    pub const fn size(&self) -> u64 {
        self.size
    }
}

/// No node.
const NONE: u32 = u32::MAX;

/// One kept item, linked twice: in its shape's list (put order, newest at the
/// bucket's end) and in the age list of the whole shelf.
struct Node<T> {
    key: RecycleKey,
    tick: u64,
    /// `None` in a vacant node.
    item: Option<T>,
    /// The same shape's next older and next newer item.
    older: u32,
    newer: u32,
    /// The shelf's next older and next newer item.
    before: u32,
    after: u32,
}

/// The bounded, aged free list. Every operation is O(1). Its storage for
/// [`SHELF_ITEMS`] items is made with it, so a shelf bounded by that many
/// never allocates again. Generic so its policy is tested without a device.
pub struct Shelf<T> {
    nodes: Vec<Node<T>>,
    vacant: Vec<u32>,
    /// The newest item of each shape held.
    newest: HashMap<RecycleKey, u32, foldhash::fast::RandomState>,
    /// Ends of the age list.
    oldest: u32,
    youngest: u32,
    bytes: u64,
    items: usize,
    /// Puts so far: the age clock.
    tick: u64,
    max_bytes: u64,
    max_items: usize,
}

impl<T> Shelf<T> {
    pub fn new(max_bytes: u64, max_items: usize) -> Self {
        let room = max_items.min(SHELF_ITEMS);
        Self {
            nodes: Vec::with_capacity(room),
            vacant: Vec::with_capacity(room),
            newest: HashMap::with_capacity_and_hasher(room, Default::default()),
            oldest: NONE,
            youngest: NONE,
            bytes: 0,
            items: 0,
            tick: 0,
            max_bytes,
            max_items,
        }
    }

    /// The most recently kept item of `key`.
    pub fn take(&mut self, key: &RecycleKey) -> Option<T> {
        let at = *self.newest.get(key)?;
        self.unlink(at)
    }

    /// Keeps `item` under `key`; answers it back when the shelf is full. At
    /// most [`EVICT_PER_PUT`] aged items go to `evict` first.
    pub fn put(&mut self, key: RecycleKey, item: T, evict: &mut impl FnMut(T)) -> Result<(), T> {
        self.tick += 1;
        let aged = self.tick.saturating_sub(MAX_AGE);
        for _ in 0..EVICT_PER_PUT {
            if self.oldest == NONE || self.nodes[self.oldest as usize].tick >= aged {
                break;
            }
            if let Some(old) = self.unlink(self.oldest) {
                evict(old);
            }
        }
        if self.items >= self.max_items || self.bytes + key.size > self.max_bytes {
            return Err(item);
        }
        let older = self.newest.get(&key).copied().unwrap_or(NONE);
        let node = Node { key, tick: self.tick, item: Some(item), older, newer: NONE, before: self.youngest, after: NONE };
        let at = match self.vacant.pop() {
            Some(at) => {
                self.nodes[at as usize] = node;
                at
            }
            None => {
                self.nodes.push(node);
                (self.nodes.len() - 1) as u32
            }
        };
        if older != NONE {
            self.nodes[older as usize].newer = at;
        }
        match self.youngest {
            NONE => self.oldest = at,
            last => self.nodes[last as usize].after = at,
        }
        self.youngest = at;
        self.newest.insert(key, at);
        self.bytes += key.size;
        self.items += 1;
        Ok(())
    }

    /// Takes node `at` out of both lists and answers its item.
    fn unlink(&mut self, at: u32) -> Option<T> {
        let node = &mut self.nodes[at as usize];
        let item = node.item.take()?;
        let (key, older, newer, before, after) = (node.key, node.older, node.newer, node.before, node.after);
        if older != NONE {
            self.nodes[older as usize].newer = newer;
        }
        if newer != NONE {
            self.nodes[newer as usize].older = older;
        } else if older != NONE {
            self.newest.insert(key, older);
        } else {
            self.newest.remove(&key);
        }
        match before {
            NONE => self.oldest = after,
            other => self.nodes[other as usize].after = after,
        }
        match after {
            NONE => self.youngest = before,
            other => self.nodes[other as usize].before = before,
        }
        self.vacant.push(at);
        self.bytes -= key.size;
        self.items -= 1;
        Some(item)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn items(&self) -> usize {
        self.items
    }

    /// Sends every item to `evict`, oldest first.
    pub fn clear(&mut self, evict: &mut impl FnMut(T)) {
        while self.oldest != NONE {
            if let Some(item) = self.unlink(self.oldest) {
                evict(item);
            }
        }
    }
}

/// Whether the caller's reference is the resource's only COM reference
/// (one `AddRef`/`Release` pair: the count `Release` answers).
pub fn sole_reference(resource: &ID3D12Resource) -> bool {
    let raw = resource.as_raw();
    // SAFETY: `raw` is a live COM object the caller holds a reference to;
    // the pair leaves its count as it was.
    unsafe {
        let vtable = *(raw as *const *const windows::core::IUnknown_Vtbl);
        ((*vtable).AddRef)(raw);
        ((*vtable).Release)(raw) == 1
    }
}

/// The backend's shelf of retired buffers.
pub struct Recycler {
    shelf: crate::locks::TimedMutex<Shelf<HostBuffer>>,
}

impl Default for Recycler {
    fn default() -> Self {
        Self::with_bounds(SHELF_BYTES, SHELF_ITEMS)
    }
}

impl Recycler {
    /// A shelf of other bounds (tests).
    pub fn with_bounds(max_bytes: u64, max_items: usize) -> Self {
        Self { shelf: crate::locks::TimedMutex::new(&crate::locks::BUFFER_RECYCLE, Shelf::new(max_bytes, max_items)) }
    }

    fn shelf(&self) -> std::sync::MutexGuard<'_, Shelf<HostBuffer>> {
        self.shelf.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A kept buffer of `plan`'s exact shape, its content mark cleared.
    /// `None` when the shelf has none, or is held and stays held for
    /// [`TAKE_SPINS`] tries: the caller creates one, it never waits here.
    pub fn take(&self, plan: &BufferPlan) -> Option<HostBuffer> {
        let key = RecycleKey::of_plan(plan)?;
        let taken = match self.try_shelf() {
            Some(mut shelf) => {
                let _hold = crate::locks::BUFFER_RECYCLE.hold();
                shelf.take(&key)
            }
            None => {
                count!(RECYCLE_BUSY);
                None
            }
        };
        match &taken {
            Some(buffer) => {
                count!(RECYCLE_HIT, key.size);
                buffer.reuse();
            }
            None => count!(RECYCLE_MISS, key.size),
        }
        taken
    }

    fn try_shelf(&self) -> Option<std::sync::MutexGuard<'_, Shelf<HostBuffer>>> {
        for _ in 0..TAKE_SPINS {
            match self.shelf.try_lock() {
                Ok(shelf) => return Some(shelf),
                Err(TryLockError::Poisoned(p)) => return Some(p.into_inner()),
                Err(TryLockError::WouldBlock) => std::hint::spin_loop(),
            }
        }
        None
    }

    /// Keeps the retired buffers of `buffers` (the book proved their
    /// retirement and is their sole owner), [`KEEP_RUN`] per hold of the
    /// shelf. What is not kept goes to `release`, with no lock held: a buffer
    /// that is not recyclable, whose COM reference is shared or for which the
    /// shelf is full, and the aged ones pushed out.
    pub fn keep(&self, buffers: impl IntoIterator<Item = HostBuffer>, release: &mut impl FnMut(HostBuffer)) {
        let mut run = Vec::with_capacity(KEEP_RUN);
        let mut out = Vec::with_capacity(KEEP_RUN * (1 + EVICT_PER_PUT));
        for buffer in buffers {
            let Some(key) = buffer.recycle_key() else {
                release(buffer);
                continue;
            };
            if !sole_reference(buffer.resource()) {
                count!(RECYCLE_SHARED);
                release(buffer);
                continue;
            }
            run.push((key, buffer));
            if run.len() == KEEP_RUN {
                self.keep_run(&mut run, &mut out);
                out.drain(..).for_each(&mut *release);
            }
        }
        if !run.is_empty() {
            self.keep_run(&mut run, &mut out);
            out.drain(..).for_each(&mut *release);
        }
    }

    /// One hold: puts `run`, moves what does not stay into `out` (which has
    /// the room for all of it).
    fn keep_run(&self, run: &mut Vec<(RecycleKey, HostBuffer)>, out: &mut Vec<HostBuffer>) {
        let mut shelf = self.shelf();
        let _hold = crate::locks::BUFFER_RECYCLE.hold();
        for (key, buffer) in run.drain(..) {
            let mut evict = |aged| {
                count!(RECYCLE_EVICTED);
                out.push(aged);
            };
            match shelf.put(key, buffer, &mut evict) {
                Ok(()) => count!(RECYCLE_KEPT, key.size),
                Err(buffer) => {
                    count!(RECYCLE_FULL);
                    out.push(buffer);
                }
            }
        }
    }

    /// Hands every kept buffer to `release` (shutdown, drain).
    pub fn clear(&self, release: &mut impl FnMut(HostBuffer)) {
        self.shelf().clear(release);
    }

    /// Bytes kept, for the memory line.
    pub fn bytes(&self) -> u64 {
        self.shelf().bytes()
    }
}
