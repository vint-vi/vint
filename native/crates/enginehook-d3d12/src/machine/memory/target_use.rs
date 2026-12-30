//! What the title really does with each large resource the card writes, counted
//! in every frame of a measuring build (`target-uses.tsv`): a frame counts once
//! for each kind of use, whether or not a barrier stands beside it.
//!
//! A resource of [`LARGE`] bytes or more is followed from its create to its
//! release. Its views are known by the descriptor's CPU address, so a bound
//! target, a clear and a filled descriptor table lead back to it; copies and
//! barriers name it themselves.
//!
//! What it does not see: a shader that reaches a persistent descriptor by its
//! index, a buffer bound by GPU address, and ray tracing builds. A resource
//! without uses here is a question, not proof that nobody uses it.
//!
//! # Cost
//! Everything else pays one bit test for each descriptor, target or barrier
//! (an 8 KiB filter). A followed resource costs a short probe of a fixed table
//! and, after the first use of a kind in a frame, one load. No lock and no
//! allocation outside create and release.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

/// The smallest resource followed.
pub const LARGE: u64 = 4 << 20;
/// Resources followed at a time; a create past them is counted as missed.
const SLOTS: usize = 512;
const KINDS: usize = 9;
const PLACES: usize = 1 << 15;
const PROBES: usize = 16;

/// One kind of use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Use {
    Target,
    Depth,
    Clear,
    /// A read view put in a descriptor table.
    Read,
    /// An unordered view put in a descriptor table.
    Unordered,
    CopyTo,
    CopyFrom,
    Barrier,
    /// A barrier that gives the content up (from an undefined layout).
    Discard,
}

const NAMES: [&str; KINDS] = ["target", "depth", "clear", "read", "unordered", "copy-to", "copy-from", "barrier", "discard"];

/// What a view of a followed resource is: a target view says so when it is
/// bound, so only the table's two kinds are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum View {
    Object = 1,
    Read = 2,
    Unordered = 3,
}

struct Slot {
    resource: AtomicU64,
    bytes: AtomicU64,
    /// Frames with a use of each kind, and with any.
    frames: [AtomicU32; KINDS],
    any: AtomicU32,
    /// The last frame counted, by kind and for any.
    seen: [AtomicU32; KINDS],
    last: AtomicU32,
    first: AtomicU32,
    /// How often each kind was the first one recorded in a frame.
    opened: [AtomicU32; KINDS],
}

impl Slot {
    const fn new() -> Self {
        Self {
            resource: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            frames: [const { AtomicU32::new(0) }; KINDS],
            any: AtomicU32::new(0),
            seen: [const { AtomicU32::new(0) }; KINDS],
            last: AtomicU32::new(0),
            first: AtomicU32::new(0),
            opened: [const { AtomicU32::new(0) }; KINDS],
        }
    }

    fn start(&self, resource: u64, bytes: u64) {
        for word in self.frames.iter().chain(&self.seen).chain(&self.opened).chain([&self.any, &self.last, &self.first]) {
            word.store(0, Relaxed);
        }
        self.bytes.store(bytes, Relaxed);
        self.resource.store(resource, Relaxed);
    }

    /// `frame` counts from 1. Threads of two frames that overlap may count one
    /// of them twice; a frame is never missed.
    #[inline]
    fn used(&self, what: Use, frame: u32) {
        let kind = what as usize;
        if self.seen[kind].load(Relaxed) == frame || self.seen[kind].swap(frame, Relaxed) == frame {
            return;
        }
        self.frames[kind].fetch_add(1, Relaxed);
        if self.last.swap(frame, Relaxed) != frame {
            self.any.fetch_add(1, Relaxed);
            self.opened[kind].fetch_add(1, Relaxed);
            let _ = self.first.compare_exchange(0, frame, Relaxed, Relaxed);
        }
    }

    /// The row after its time, which only the writer knows.
    fn row(&self, event: &str, frame: u64, out: &mut String) {
        let n = |word: &AtomicU32| word.load(Relaxed);
        let (resource, bytes) = (self.resource.load(Relaxed), self.bytes.load(Relaxed));
        let _ = write!(out, "{event}\t{resource:#x}\t{bytes}\t{frame}\t{}\t{}\t{}", n(&self.any), n(&self.first), n(&self.last));
        for word in self.frames.iter().chain(&self.opened) {
            let _ = write!(out, "\t{}", n(word));
        }
        out.push('\n');
    }
}

/// The descriptor and object addresses that lead to a slot: one word each,
/// `address >> 3 << 12 | view << 10 | slot`, found by probing.
struct Places<const N: usize> {
    words: [AtomicU64; N],
    filter: [AtomicU64; 1024],
}

/// A place given back: probing goes on past it.
const GONE: u64 = 1;

impl<const N: usize> Places<N> {
    const fn new() -> Self {
        Self { words: [const { AtomicU64::new(0) }; N], filter: [const { AtomicU64::new(0) }; 1024] }
    }

    #[inline(always)]
    fn hash(address: u64) -> usize {
        ((address >> 3).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 48) as usize
    }

    /// Whether `address` may be known. Bits are never cleared.
    #[inline(always)]
    fn maybe(&self, address: u64) -> bool {
        let bit = Self::hash(address);
        self.filter[bit >> 6].load(Relaxed) >> (bit & 63) & 1 != 0
    }

    fn find(&self, address: u64) -> Option<(usize, u64)> {
        for step in 0..PROBES {
            let at = (Self::hash(address) + step) % N;
            let word = self.words[at].load(Relaxed);
            if word == 0 {
                return None;
            }
            if word >> 12 == address >> 3 {
                return Some((at, word));
            }
        }
        None
    }

    #[inline]
    fn get(&self, address: u64) -> Option<(usize, u64)> {
        let (_, word) = self.find(address)?;
        Some(((word & 1023) as usize, word >> 10 & 3))
    }

    /// Names `address`; `false` when its places are taken.
    fn put(&self, address: u64, view: View, slot: usize) -> bool {
        let new = address >> 3 << 12 | (view as u64) << 10 | slot as u64;
        if let Some((at, word)) = self.find(address) {
            return self.words[at].compare_exchange(word, new, Relaxed, Relaxed).is_ok();
        }
        let bit = Self::hash(address);
        self.filter[bit >> 6].fetch_or(1 << (bit & 63), Relaxed);
        (0..PROBES).map(|step| (Self::hash(address) + step) % N).any(|at| {
            let word = self.words[at].load(Relaxed);
            word <= GONE && self.words[at].compare_exchange(word, new, Relaxed, Relaxed).is_ok()
        })
    }

    fn remove(&self, address: u64) {
        if let Some((at, word)) = self.find(address) {
            let _ = self.words[at].compare_exchange(word, GONE, Relaxed, Relaxed);
        }
    }

    /// Forgets every address of `slot` (a release: a few a minute).
    fn clear(&self, slot: usize) {
        for place in &self.words {
            let word = place.load(Relaxed);
            if word > GONE && (word & 1023) as usize == slot {
                let _ = place.compare_exchange(word, GONE, Relaxed, Relaxed);
            }
        }
    }
}

static TABLE: [Slot; SLOTS] = [const { Slot::new() }; SLOTS];
static KNOWN: Places<PLACES> = Places::new();
/// Taken at create, release and when the rows are written; holds the rows of
/// released resources until then.
static CHANGES: Mutex<String> = Mutex::new(String::new());
static MISSED: AtomicU64 = AtomicU64::new(0);
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// Names the file; once. It is truncated, so it holds this run only.
pub fn set_file(path: PathBuf) {
    let mut head = "t_ms\tevent\tresource\tbytes\tframe\tused\tfirst\tlast".to_owned();
    for name in NAMES {
        let _ = write!(head, "\t{name}");
    }
    for name in NAMES {
        let _ = write!(head, "\tfirst-{name}");
    }
    head.push('\n');
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, head);
    }
}

/// The frame the work recorded now belongs to.
fn frame() -> u64 {
    #[cfg(feature = "telemetry")]
    return enginehook_telemetry::frame_times::frame_index();
    #[cfg(not(feature = "telemetry"))]
    0
}

/// The book made `resource` of `bytes` on the card.
pub fn made(resource: usize, bytes: u64) {
    if !enginehook_telemetry::enabled() || bytes < LARGE || resource == 0 {
        return;
    }
    let _changes = CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
    let free = TABLE.iter().position(|slot| slot.resource.load(Relaxed) == 0);
    match free {
        Some(slot) => {
            TABLE[slot].start(resource as u64, bytes);
            if !KNOWN.put(resource as u64, View::Object, slot) {
                MISSED.fetch_add(1, Relaxed);
            }
        }
        None => {
            MISSED.fetch_add(1, Relaxed);
        }
    }
}

/// The book gives `resource` up: its last row is kept for the next writing.
pub fn gone(resource: usize) {
    if !enginehook_telemetry::enabled() || !KNOWN.maybe(resource as u64) {
        return;
    }
    let mut changes = CHANGES.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((slot, view)) = KNOWN.get(resource as u64) else { return };
    if view == View::Object as u64 {
        KNOWN.clear(slot);
        TABLE[slot].row("gone", frame(), &mut changes);
        TABLE[slot].resource.store(0, Relaxed);
    }
}

/// The descriptor at `at` is now a view of `resource` (0: of nothing).
#[inline]
pub fn viewed(at: usize, resource: usize, view: View) {
    if !enginehook_telemetry::enabled() {
        return;
    }
    if resource != 0
        && KNOWN.maybe(resource as u64)
        && let Some((slot, kind)) = KNOWN.get(resource as u64)
        && kind == View::Object as u64
    {
        if !KNOWN.put(at as u64, view, slot) {
            MISSED.fetch_add(1, Relaxed);
        }
    } else if KNOWN.maybe(at as u64) {
        KNOWN.remove(at as u64);
    }
}

/// `count` descriptors of `step` bytes were copied from `from` to `to`.
#[inline]
pub fn copied(from: usize, to: usize, count: u32, step: usize) {
    if !enginehook_telemetry::enabled() {
        return;
    }
    for offset in (0..count as usize).map(|i| i * step) {
        let (source, target) = ((from + offset) as u64, (to + offset) as u64);
        if KNOWN.maybe(source)
            && let Some((slot, view)) = KNOWN.get(source)
        {
            KNOWN.put(target, if view == View::Unordered as u64 { View::Unordered } else { View::Read }, slot);
        } else if KNOWN.maybe(target) {
            KNOWN.remove(target);
        }
    }
}

/// The object or target view at `at` is used so.
#[inline(always)]
pub fn used(at: usize, what: Use) {
    if enginehook_telemetry::enabled() && KNOWN.maybe(at as u64) {
        found(at as u64, what);
    }
}

#[cold]
#[inline(never)]
fn found(at: u64, what: Use) {
    if let Some((slot, _)) = KNOWN.get(at) {
        TABLE[slot].used(what, frame() as u32);
    }
}

/// A copy or a resolve between two objects.
#[inline]
pub fn copy(to: usize, from: usize) {
    used(to, Use::CopyTo);
    used(from, Use::CopyFrom);
}

/// `D3D12_BARRIER_LAYOUT_UNDEFINED`.
const UNDEFINED: u32 = u32::MAX;

/// A barrier of the title on `resource` from the layout `before`.
#[inline]
pub fn barrier(resource: usize, before: u32) {
    used(resource, if before == UNDEFINED { Use::Discard } else { Use::Barrier });
}

/// The descriptor at `at` goes into a table a draw or dispatch reads.
#[inline(always)]
pub fn tabled(at: usize) {
    if enginehook_telemetry::enabled() && KNOWN.maybe(at as u64) {
        filled(at as u64);
    }
}

#[cold]
#[inline(never)]
fn filled(at: u64) {
    if let Some((slot, view)) = KNOWN.get(at) {
        TABLE[slot].used(if view == View::Unordered as u64 { Use::Unordered } else { Use::Read }, frame() as u32);
    }
}

/// Appends the totals of every followed resource and of those gone since.
pub(crate) fn emit(t: u64) {
    let Some(path) = FILE.get() else { return };
    let mut out = std::mem::take(&mut *CHANGES.lock().unwrap_or_else(PoisonError::into_inner));
    let frame = frame();
    for slot in TABLE.iter().filter(|slot| slot.resource.load(Relaxed) != 0) {
        slot.row("live", frame, &mut out);
    }
    let missed = MISSED.load(Relaxed);
    if missed != 0 {
        let _ = writeln!(out, "missed\t0x0\t{missed}\t{frame}\t0\t0\t0{}", "\t0".repeat(2 * KINDS));
    }
    let rows = out.lines().fold(String::new(), |mut rows, line| {
        let _ = writeln!(rows, "{t}\t{line}");
        rows
    });
    super::memory_detail::append(path, &rows);
}

#[cfg(test)]
#[path = "tests/target_use.rs"]
mod tests;
