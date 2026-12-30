//! The texture of a streamed slot's first residency, created before the
//! render thread asks for it.
//!
//! The slot construct ([`super::slot::slot_construct`]) knows the
//! whole description of the slot's first texture: the layout record gives the
//! chain of state 1, which is what the drain asks for next (95 of 100 first
//! residencies). It asks here; one background job of the shared pool
//! books the texture; the block's `0 -> state` entry takes it.
//!
//! - **What is kept** is an unwritten texture nothing names, found by its full
//!   description ([`TexturePlan`]): any slot of equal description may take any
//!   of them. No slot, record or address is remembered, so a slot released or
//!   made again before its first residency leaves nothing stale.
//! - **Not content, not readiness.** A taken texture has no resident mip; the
//!   block fills and publishes it exactly as one it had created itself.
//! - **Made once.** An ask the job has not reached is withdrawn by the take that
//!   wanted it, which creates its own texture by the same
//!   [`residency::book_chain`]. A creation the job is inside is waited for, as
//!   long as two creations take ([`WAIT`]): past that the job lost its processor
//!   and the take creates its own; the late texture serves the next equal slot.
//! - **Owner**: the `ResourceBook`, from the creation on. What nobody takes in
//!   [`KEEP`] goes back to it ([`release_unused`], collector thread).
//! - **Bound**: [`ROOM`] asks and textures, [`ROOM_BYTES`] of them.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use enginehook_contract::plan::TexturePlan;
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::Key;
use enginehook_d3d12::texture::residency::chain_plan;
use enginehook_d3d12::workers::{self, Job};
use enginehook_telemetry::{count, counters};

use super::residency;
use super::stream::{self, LayoutRecord};
use super::block::{EntryWork, entry_work};
use crate::device::{self, DeviceOwner};

counters! {
    pub AHEAD_ASKED = "texture-ahead/asked";
    // Slots that asked for nothing: the room was full, or the first texture is
    // larger than one ask may be.
    pub AHEAD_SKIPPED = "texture-ahead/skipped";
    pub AHEAD_MADE = "texture-ahead/made";
    pub AHEAD_TAKEN = "texture-ahead/taken";
    // Takes that found their texture being created and waited for it.
    pub AHEAD_WAITED = "texture-ahead/waited";
    // First residencies that created their own texture on the drain's thread.
    pub AHEAD_MISSED = "texture-ahead/missed";
    pub AHEAD_UNUSED = "texture-ahead/unused-released";
}

/// Asks and textures held at once (the opening scenes ask for up to 700 in a
/// frame of play).
const ROOM: usize = 2048;
/// Bytes the asks and textures held at once may need.
const ROOM_BYTES: u64 = 64 << 20;
/// Largest first read that is created ahead.
const LARGEST: u64 = 1 << 20;
/// How long an untaken texture is kept.
const KEEP: Duration = Duration::from_secs(2);
/// Longest wait for a creation in progress: about two of them (10.7 us each).
const WAIT: Duration = Duration::from_micros(20);
/// Between two looks for untaken textures.
const LOOK: Duration = Duration::from_secs(1);

/// The asks and textures of one description.
struct Bucket<T> {
    /// Bytes one of them is counted as.
    bytes: u64,
    /// Asked, not started.
    wanted: usize,
    /// Being created now.
    running: usize,
    /// Created and unwritten, oldest first.
    ready: VecDeque<(T, Instant)>,
}

/// What a take finds.
#[derive(Debug, PartialEq, Eq)]
enum Found<T> {
    Ready(T),
    /// Being created: look again shortly.
    Running,
    /// Nothing: the caller creates its own, and nobody else will.
    Nothing,
}

/// The store: pure over the texture handle `T`.
struct Store<T> {
    buckets: HashMap<TexturePlan, Bucket<T>>,
    /// One entry per ask, in order. An entry whose ask was withdrawn finds
    /// `wanted == 0`, or serves a later ask of the same description.
    asks: VecDeque<TexturePlan>,
    /// Asks not withdrawn, creations running and textures ready.
    held: usize,
    held_bytes: u64,
}

impl<T> Default for Store<T> {
    fn default() -> Self {
        Self { buckets: HashMap::new(), asks: VecDeque::new(), held: 0, held_bytes: 0 }
    }
}

impl<T> Store<T> {
    /// Asks for one texture of `plan`; false when there is no room.
    fn ask(&mut self, plan: TexturePlan, bytes: u64) -> bool {
        if self.held >= ROOM || self.asks.len() >= ROOM || self.held_bytes.saturating_add(bytes) > ROOM_BYTES {
            return false;
        }
        let bucket = self.buckets.entry(plan).or_insert_with(|| Bucket { bytes, wanted: 0, running: 0, ready: VecDeque::new() });
        bucket.wanted += 1;
        self.held += 1;
        self.held_bytes += bucket.bytes;
        self.asks.push_back(plan);
        true
    }

    /// The next texture to create, or `None` when no ask is left.
    fn next(&mut self) -> Option<TexturePlan> {
        while let Some(plan) = self.asks.pop_front() {
            if let Some(bucket) = self.buckets.get_mut(&plan)
                && bucket.wanted > 0
            {
                bucket.wanted -= 1;
                bucket.running += 1;
                return Some(plan);
            }
        }
        None
    }

    /// The answer to [`Self::next`]: the texture, or `None` when its creation was refused.
    fn made(&mut self, plan: &TexturePlan, texture: Option<T>, now: Instant) {
        let bucket = self.buckets.get_mut(plan).expect("kept while a creation runs");
        bucket.running -= 1;
        match texture {
            Some(texture) => bucket.ready.push_back((texture, now)),
            None => {
                self.held -= 1;
                self.held_bytes -= bucket.bytes;
            }
        }
    }

    /// A ready texture of `plan`. Without one, an ask not started yet is
    /// withdrawn: the caller creates that texture itself.
    fn take(&mut self, plan: &TexturePlan) -> Found<T> {
        let Some(bucket) = self.buckets.get_mut(plan) else { return Found::Nothing };
        let found = match bucket.ready.pop_front() {
            Some((texture, _)) => Found::Ready(texture),
            None if bucket.wanted > 0 => {
                bucket.wanted -= 1;
                Found::Nothing
            }
            None if bucket.running > 0 => return Found::Running,
            None => return Found::Nothing,
        };
        self.held -= 1;
        self.held_bytes -= bucket.bytes;
        found
    }

    /// Moves the textures created before `before` into `out`.
    fn untaken(&mut self, before: Instant, out: &mut Vec<T>) {
        for bucket in self.buckets.values_mut() {
            while bucket.ready.front().is_some_and(|&(_, at)| at < before) {
                let (texture, _) = bucket.ready.pop_front().expect("just seen");
                self.held -= 1;
                self.held_bytes -= bucket.bytes;
                out.push(texture);
            }
        }
        // Only with nothing asked, running or ready is no bucket needed.
        if self.held == 0 {
            self.buckets.clear();
        }
    }
}

/// A booked texture: its key and the engine's reference (`book_chain`).
type Booked = (Key, usize);

static STORE: LazyLock<Mutex<Store<Booked>>> = LazyLock::new(Mutex::default);
/// The background job is queued or running.
static POSTED: AtomicBool = AtomicBool::new(false);

/// Every change of the store is whole before a panic could leave it.
fn store() -> MutexGuard<'static, Store<Booked>> {
    STORE.lock().unwrap_or_else(|p| p.into_inner())
}

struct CreateJob;

impl Job for CreateJob {
    fn run(self) {
        let Some(owner) = device::owner() else {
            POSTED.store(false, Ordering::SeqCst);
            return;
        };
        loop {
            while create_next(owner) {}
            POSTED.store(false, Ordering::SeqCst);
            // An ask that saw the job still posted is served here.
            if store().asks.is_empty() || POSTED.swap(true, Ordering::SeqCst) {
                return;
            }
        }
    }
}

/// Creates the next asked texture; false when none is left.
fn create_next(owner: &DeviceOwner) -> bool {
    let Some(plan) = store().next() else { return false };
    // Refused here: the drain creates it itself and stops by name if that is
    // refused too.
    let booked = residency::book_chain(owner, &plan, 0).ok();
    if booked.is_some() {
        count!(AHEAD_MADE);
    }
    store().made(&plan, booked, Instant::now());
    true
}

/// The description of a slot's first texture and the bytes its first read
/// covers: the chain state 1 makes resident, as the block will ask for it.
pub(super) fn first_texture(record: &LayoutRecord, whole: &TexturePlan) -> Result<(TexturePlan, u64), Refusal> {
    let EntryWork::Read(read) = entry_work(record, 0, 1)? else { return Err(stream::STATE) };
    let block = stream::texture(record)?.desc.block;
    let top = residency::host_top(whole, block, read.first_mip);
    Ok((chain_plan(whole, top)?, read.end(record)))
}

/// Asks for the first texture of a slot just constructed.
pub(super) fn ask(plan: TexturePlan, bytes: u64) {
    if bytes > LARGEST || !store().ask(plan, bytes) {
        count!(AHEAD_SKIPPED);
        return;
    }
    count!(AHEAD_ASKED);
    if !POSTED.swap(true, Ordering::SeqCst) && !workers::shared().is_ok_and(|pool| pool.post_background(CreateJob).is_ok()) {
        // The pool's queue is full: the next ask posts again.
        POSTED.store(false, Ordering::SeqCst);
    }
}

/// The texture of a first residency holding `plan`'s chain from `top`: one
/// created ahead, else created here.
pub(super) fn take_or_book(owner: &DeviceOwner, plan: &TexturePlan, top: u32) -> Result<Booked, Refusal> {
    let wanted = chain_plan(plan, top)?;
    let mut since = None;
    loop {
        // The store is unlocked while this thread waits: the job needs it to answer.
        let found = store().take(&wanted);
        match found {
            Found::Ready(booked) => {
                count!(AHEAD_TAKEN);
                return Ok(booked);
            }
            Found::Nothing => break,
            Found::Running => {
                let at = *since.get_or_insert_with(|| {
                    count!(AHEAD_WAITED);
                    Instant::now()
                });
                if at.elapsed() >= WAIT {
                    break;
                }
                for _ in 0..32 {
                    std::hint::spin_loop();
                }
            }
        }
    }
    count!(AHEAD_MISSED);
    residency::book_chain(owner, plan, top)
}

/// Gives back the textures nobody took in [`KEEP`]. Called by the collector
/// thread after each collect; `looked` is that thread's own.
pub(crate) fn release_unused(owner: &DeviceOwner, looked: &mut Option<Instant>) {
    let now = Instant::now();
    if looked.is_some_and(|at| now.duration_since(at) < LOOK) {
        return;
    }
    *looked = Some(now);
    let Some(before) = now.checked_sub(KEEP) else { return };
    let mut out = Vec::new();
    store().untaken(before, &mut out);
    for (key, raw) in out {
        count!(AHEAD_UNUSED);
        residency::unbook(owner, key, raw);
    }
}

#[cfg(test)]
#[path = "tests_ahead.rs"]
mod tests;
