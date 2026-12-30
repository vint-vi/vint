//! The upload staging ring: persistently mapped UPLOAD buffers, bump allocated.
//!
//! One segment (a [`Ring`] over one committed UPLOAD buffer of
//! [`SEGMENT_BYTES`], mapped once) is current. A request that does not fit it
//! right now takes a spare segment, which becomes the current one; the full
//! one retires when its last tag completes and is a spare again. A request
//! larger than a segment gets one of exactly its size, retired the same way;
//! the largest such segment is kept for the next one until a period passes
//! without need of it. Nothing blocks and nothing times out: reclamation is
//! `completed() >= tag`, driven by the caller passing the fence value it just
//! read.
//!
//! **Ahead of need.** The host takes milliseconds to make or destroy a
//! segment, and another thread's memory call can wait for it. The heap
//! reserve thread does both ([`SharedStaging::tend`]): it keeps spares
//! ([`super::stage_ahead`]) and releases what a [`PERIOD`] did not use. A
//! request that finds no spare makes its segment itself (counted
//! `upload/ring-spare-missing`), by the same step.
//!
//! **Bound.** Every live segment together stays within [`MAX_STAGING`],
//! spares included; a request that needs the room of a spare of the other
//! size gets it. A segment that would pass the bound is answered
//! `upload-ring-full` to the uploader
//! alone, which submits its open batch and waits for submitted ones, oldest
//! first, asking again after each. When none is left, the bytes still live
//! belong to leases not recorded yet: no wait can free them, and waiting for
//! another thread's lease could wait forever. The request then gets one
//! dedicated segment of exactly its size past the bound
//! ([`SharedStaging::alloc_drained`]), retired like any other when its copy's tag
//! completes. So the bound paces submitted work and never refuses an upload:
//! what may pass it is only what the engine is copying at that instant.
//!
//! **Creating.** No segment is made or destroyed under the staging lock
//! ([`SharedStaging`]): the lock books the segment (its id, its bytes against
//! the bound), the thread that makes it creates it, and the lock takes it in.
//! Requests that fit the current segment go on meanwhile. One segment of the
//! common size is made at a time: a request that needs one waits for it
//! instead of making another.
//!
//! Lifetime: a [`StageLease`] collects an upload's slices. They are untagged
//! (never reclaimable) until [`Uploader::record`] tags them with the fence
//! value the upload runs at; a lease dropped unrecorded frees them
//! at once.

use std::ffi::c_void;
use std::sync::{Arc, Condvar, MutexGuard, OnceLock, PoisonError};

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters, timed};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_UPLOAD, D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_GENERIC_READ, ID3D12Device, ID3D12Resource,
};

use super::alloc::reserve_thread::ReserveWake;
use super::buffer::committed_buffer;
use super::ring::{Ring, align_up};
use super::stage_ahead::{short, surplus};
use super::upload::Uploader;

counters! {
    pub RING_BYTES = "upload/ring-bytes";
    // Segments made, on any thread; units = bytes.
    pub RING_GROW = "upload/ring-grow";
    // Spares released after a period that did not use them; units = bytes.
    pub RING_SHRINK = "upload/ring-shrink";
    // Requests a spare answered (no driver call).
    pub RING_SPARE_TAKEN = "upload/ring-spare-taken";
    // Requests that found no spare and made their segment on their own
    // thread; units = bytes. Near 0 outside loading.
    pub RING_SPARE_MISSING = "upload/ring-spare-missing";
    // Of the missing ones: larger than a common segment.
    pub RING_LARGE = "upload/ring-large";
    // Time the reserve thread takes to make a spare / to destroy segments.
    pub RING_SPARE_CREATE_TIME = "upload/ring-spare-create-time";
    pub RING_RELEASE_TIME = "upload/ring-release-time";
    // Spares the driver refused to the reserve thread.
    pub RING_SPARE_FAIL = "upload/ring-spare-fail";
    pub RING_PAST_BOUND = "upload/ring-past-bound";
    // Requests that waited for a segment another thread was creating (timed).
    pub RING_GROW_WAIT = "upload/ring-grow-wait";
}

pub const STAGE_CREATE: Refusal = Refusal::new("upload-ring-create");
pub const STAGE_MAP: Refusal = Refusal::new("upload-ring-map");
/// The ring cannot take the request within [`MAX_STAGING`] now: the
/// uploader's signal to drain first, never an upload's answer.
pub const STAGE_FULL: Refusal = Refusal::new("upload-ring-full");

/// `D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`: also the alignment of every
/// segment's capacity, so any footprint offset is legal at any lap.
pub const PLACEMENT_ALIGNMENT: u64 = 512;
/// The capacity of a common segment.
pub const SEGMENT_BYTES: u64 = 16 << 20;
/// Bytes every live segment may hold together.
pub const MAX_STAGING: u64 = 256 << 20;
/// Common segments the bound allows.
const SEGMENTS_MAX: usize = (MAX_STAGING / SEGMENT_BYTES) as usize;
/// The period over which the segments in use are measured before spares are
/// released.
pub const PERIOD: std::time::Duration = std::time::Duration::from_secs(5);

/// Asks `fits` again after each wait for the oldest submitted batch while the
/// ring is full. `None`: nothing submitted is left to wait for and the ring
/// is still full, so waiting can free nothing more (module doc, "Bound").
pub(super) fn drain_until_fits<T>(
    mut fits: impl FnMut() -> Result<T, Refusal>,
    mut oldest: impl FnMut() -> Option<u64>,
    mut wait: impl FnMut(u64) -> Result<(), Refusal>,
) -> Result<Option<T>, Refusal> {
    loop {
        match fits() {
            Err(why) if why == STAGE_FULL => {}
            other => return other.map(Some),
        }
        let Some(value) = oldest() else { return Ok(None) };
        wait(value)?;
    }
}

struct Segment {
    id: u64,
    ring: Ring,
    buffer: ID3D12Resource,
    mapped: *mut u8,
    va: u64,
    /// The committed bytes (the measuring build's live total).
    cap: u64,
}

// SAFETY: the mapped pointer is a persistent mapping of an UPLOAD buffer owned
// by `buffer`; slices written through it are disjoint by construction and the
// GPU only reads them after the submission that carries them.
unsafe impl Send for Segment {}

impl Drop for Segment {
    fn drop(&mut self) {
        #[cfg(feature = "diagnostics")]
        crate::measure::va_check::name_destroyed(&self.buffer);
        crate::machine::memory::memory_detail::released(crate::machine::memory::memory_detail::Origin::StageUpload, self.cap);
    }
}

impl Segment {
    fn create(device: &ID3D12Device, id: u64, cap: u64) -> Result<Self, Refusal> {
        let cap = align_up(cap, PLACEMENT_ALIGNMENT);
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::StagingRing);
        let buffer = committed_buffer(
            device,
            D3D12_HEAP_TYPE_UPLOAD,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            cap,
            D3D12_RESOURCE_FLAG_NONE,
        )
        .map_err(|_| STAGE_CREATE)?;
        let mut mapped: *mut c_void = std::ptr::null_mut();
        let none = D3D12_RANGE { Begin: 0, End: 0 };
        // SAFETY: an UPLOAD buffer; mapped once, for its whole life.
        unsafe { buffer.Map(0, Some(&none), Some(&mut mapped)) }.map_err(|_| STAGE_MAP)?;
        if mapped.is_null() {
            return Err(STAGE_MAP);
        }
        // SAFETY: a live buffer.
        let va = unsafe { buffer.GetGPUVirtualAddress() };
        #[cfg(feature = "diagnostics")]
        crate::measure::va_check::name_created(&buffer, "upload-stage");
        crate::machine::memory::memory_detail::made(crate::machine::memory::memory_detail::Origin::StageUpload, cap);
        crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::Staging, &buffer, cap);
        Ok(Self { id, ring: Ring::new(cap), buffer, mapped: mapped.cast(), va, cap })
    }

    fn slice(&self, offset: u64, len: u64, seq: u64) -> Slice {
        // SAFETY: `offset + len <= capacity` by the ring's construction.
        let mapped = unsafe { self.mapped.add(offset as usize) };
        Slice { resource: self.buffer.clone(), offset, len, mapped, gpu_va: self.va + offset, key: (self.id, seq) }
    }
}

/// A reserved, mapped range of the ring. Write it once, then reference it
/// (`resource`/`offset`, or `gpu_va`) in the recorded work of the same lease.
/// The memory is write-combined: write sequentially, never read.
pub struct Slice {
    resource: ID3D12Resource,
    offset: u64,
    len: u64,
    mapped: *mut u8,
    gpu_va: u64,
    key: (u64, u64),
}

// SAFETY: exclusive range of a persistent mapping; see `Segment`.
unsafe impl Send for Slice {}

impl Slice {
    pub fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// Byte offset inside [`Self::resource`] (a multiple of the requested alignment).
    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The GPU address of the first byte.
    pub fn gpu_va(&self) -> u64 {
        self.gpu_va
    }

    /// The writable bytes.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: an exclusive, disjoint range of the live mapping.
        unsafe { std::slice::from_raw_parts_mut(self.mapped, self.len as usize) }
    }
}

/// Why a segment is created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// The next current segment, made by the request that needs it.
    Grow,
    /// One request's own segment, larger than a common one.
    Dedicated,
    /// A spare, made by the reserve thread.
    Spare,
}

/// A segment booked under the lock, to be created outside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Order {
    id: u64,
    cap: u64,
    role: Role,
}

/// What a request needs next.
enum Step {
    Ready(Slice),
    Create(Order),
    /// The segment being made will hold it.
    Wait,
}

struct Staging {
    current: Segment,
    /// Full and dedicated segments whose copies are in flight.
    old: Vec<Segment>,
    /// Empty common segments, ready to be the current one.
    spare: Vec<Segment>,
    /// The largest dedicated segment that drained.
    large: Option<Segment>,
    /// Segments out of use, to be destroyed outside the lock.
    drained: Vec<Segment>,
    next_id: u64,
    /// Bytes of the segments being created, part of the bound.
    creating: u64,
    /// A common segment is being created.
    growing: bool,
    /// Start of the measuring period.
    period_at: std::time::Instant,
    /// The most common segments the period had in use.
    period_peak: u32,
    /// The period took or made a dedicated segment.
    period_large: bool,
    /// Spares still to release from the periods before.
    excess: u32,
    /// The driver refused the last spare: asked again by the reserve thread's
    /// own rounds, not by every request.
    refused: bool,
}

impl Staging {
    fn new(current: Segment) -> Self {
        Self {
            next_id: current.id + 1,
            current,
            old: Vec::with_capacity(SEGMENTS_MAX),
            spare: Vec::with_capacity(SEGMENTS_MAX),
            large: None,
            drained: Vec::with_capacity(SEGMENTS_MAX),
            creating: 0,
            growing: false,
            period_at: std::time::Instant::now(),
            period_peak: 1,
            period_large: false,
            excess: 0,
            refused: false,
        }
    }

    /// Bytes of every live segment and of those being created.
    fn total(&self) -> u64 {
        let live = self.old.iter().chain(&self.spare).chain(&self.large).map(|s| s.cap).sum::<u64>();
        self.current.cap + live + self.creating
    }

    /// Common segments with content in flight, the current one included.
    fn in_use(&self) -> u32 {
        1 + self.old.iter().filter(|s| s.cap == SEGMENT_BYTES).count() as u32
    }

    /// Refuses a new segment of `cap` bytes that would pass [`MAX_STAGING`].
    fn admit(&self, cap: u64) -> Result<(), Refusal> {
        match self.total().checked_add(cap) {
            Some(total) if total <= MAX_STAGING => Ok(()),
            _ => Err(STAGE_FULL),
        }
    }

    /// [`Self::admit`] for a request: empty segments of the size it cannot
    /// use give their room first.
    fn make_room(&mut self, cap: u64) -> Result<(), Refusal> {
        while self.admit(cap).is_err() {
            let empty = self.large.take().or_else(|| self.spare.pop()).ok_or(STAGE_FULL)?;
            self.drained.push(empty);
        }
        Ok(())
    }

    /// Books a segment of `cap` bytes.
    fn order(&mut self, cap: u64, role: Role) -> Order {
        let order = Order { id: self.next_id, cap: align_up(cap, PLACEMENT_ALIGNMENT), role };
        self.next_id += 1;
        self.creating += order.cap;
        self.growing |= role != Role::Dedicated;
        self.period_large |= role == Role::Dedicated;
        count!(RING_GROW, order.cap);
        if role != Role::Spare {
            count!(RING_SPARE_MISSING, order.cap);
        }
        if role == Role::Dedicated {
            count!(RING_LARGE, order.cap);
        }
        order
    }

    fn reclaim(&mut self, completed: u64) {
        self.current.ring.reclaim(completed);
        let mut at = 0;
        while at < self.old.len() {
            self.old[at].ring.reclaim(completed);
            if self.old[at].ring.is_empty() {
                let empty = self.old.swap_remove(at);
                self.retire(empty);
            } else {
                at += 1;
            }
        }
    }

    /// A segment whose copies ran: a spare, or the kept large one.
    fn retire(&mut self, empty: Segment) {
        if empty.cap == SEGMENT_BYTES && self.total() + empty.cap <= MAX_STAGING {
            self.spare.push(empty);
        } else if empty.cap > SEGMENT_BYTES
            && self.total() + empty.cap <= MAX_STAGING
            && self.large.as_ref().is_none_or(|kept| kept.cap < empty.cap)
        {
            self.drained.extend(self.large.replace(empty));
        } else {
            self.drained.push(empty);
        }
    }

    /// `next` is the current segment from now on; the full one drains.
    fn advance(&mut self, next: Segment) {
        self.old.push(std::mem::replace(&mut self.current, next));
        self.period_peak = self.period_peak.max(self.in_use());
    }

    /// Reserves in the current segment.
    fn take(&mut self, size: u64, align: u64) -> Option<Slice> {
        let a = self.current.ring.alloc(size, align)?;
        count!(RING_BYTES, size);
        Some(self.current.slice(a.offset, size, a.seq))
    }

    /// Reserves in a dedicated segment of its own, which then drains.
    fn take_dedicated(&mut self, mut segment: Segment, size: u64, align: u64) -> Result<Slice, Refusal> {
        let a = segment.ring.alloc(size, align).ok_or(STAGE_CREATE)?;
        let slice = segment.slice(a.offset, size, a.seq);
        self.old.push(segment);
        count!(RING_BYTES, size);
        Ok(slice)
    }

    /// Reserves `size` bytes, or says what the request needs first.
    fn step(&mut self, size: u64, align: u64, completed: u64) -> Result<Step, Refusal> {
        self.reclaim(completed);
        if size > SEGMENT_BYTES {
            if let Some(kept) = self.large.take_if(|kept| size <= kept.cap) {
                count!(RING_SPARE_TAKEN);
                self.period_large = true;
                return self.take_dedicated(kept, size, align).map(Step::Ready);
            }
            let cap = align_up(size, PLACEMENT_ALIGNMENT);
            self.make_room(cap)?;
            return Ok(Step::Create(self.order(cap, Role::Dedicated)));
        }
        if let Some(slice) = self.take(size, align) {
            return Ok(Step::Ready(slice));
        }
        if let Some(next) = self.spare.pop() {
            count!(RING_SPARE_TAKEN);
            self.advance(next);
            return self.take(size, align).map(Step::Ready).ok_or(STAGE_CREATE);
        }
        if self.growing {
            return Ok(Step::Wait);
        }
        self.make_room(SEGMENT_BYTES)?;
        Ok(Step::Create(self.order(SEGMENT_BYTES, Role::Grow)))
    }

    /// Books the one dedicated segment past the bound (module doc, "Bound").
    fn order_past_bound(&mut self, size: u64, completed: u64) -> Order {
        self.reclaim(completed);
        let order = self.order(size, Role::Dedicated);
        count!(RING_PAST_BOUND, order.cap);
        order
    }

    /// The ring is short of a spare, none is being made and the bound has
    /// room for it.
    fn wants_spare(&self) -> bool {
        !self.growing && short(self.in_use(), self.spare.len() as u32) && self.admit(SEGMENT_BYTES).is_ok()
    }

    /// The spare the reserve thread makes next, if one is wanted.
    fn order_spare(&mut self) -> Option<Order> {
        self.wants_spare().then(|| {
            self.excess = 0;
            self.order(SEGMENT_BYTES, Role::Spare)
        })
    }

    /// Takes in what became of `order` and, for a request's own segment,
    /// reserves the request (`size`, `align`); `None` after a spare.
    fn finish(&mut self, order: Order, made: Result<Segment, Refusal>, size: u64, align: u64) -> Result<Option<Slice>, Refusal> {
        self.creating -= order.cap;
        if order.role != Role::Dedicated {
            self.growing = false;
        }
        let made = made?;
        match order.role {
            Role::Spare => {
                self.spare.push(made);
                Ok(None)
            }
            Role::Dedicated => self.take_dedicated(made, size, align).map(Some),
            Role::Grow => {
                self.advance(made);
                self.take(size, align).map(Some).ok_or(STAGE_CREATE)
            }
        }
    }

    /// Ends a measuring period that is over at `now`, then moves at most one
    /// surplus spare out of use. A burst since the period ended keeps the
    /// rest: none is released that the same round would make again.
    fn settle(&mut self, now: std::time::Instant) {
        if now.saturating_duration_since(self.period_at) >= PERIOD {
            self.period_at = now;
            self.excess = surplus(self.in_use() + self.spare.len() as u32, self.period_peak);
            self.period_peak = self.in_use();
            if !std::mem::take(&mut self.period_large) {
                self.drained.extend(self.large.take());
            }
        }
        if self.excess > 0 {
            self.excess -= 1;
            if short(self.in_use(), (self.spare.len() as u32).saturating_sub(1)) {
                self.excess = 0;
            } else if let Some(gone) = self.spare.pop() {
                count!(RING_SHRINK, gone.cap);
                self.drained.push(gone);
            }
        }
    }

    fn tag(&mut self, key: (u64, u64), value: u64) {
        let seg = if self.current.id == key.0 {
            Some(&mut self.current)
        } else {
            self.old.iter_mut().find(|s| s.id == key.0)
        };
        if let Some(seg) = seg {
            seg.ring.tag(key.1, value);
        }
    }

    fn segments(&self) -> usize {
        1 + self.old.len()
    }
}

/// The staging ring behind its lock (module doc, "Creating").
pub(super) struct SharedStaging {
    staging: crate::locks::TimedMutex<Staging>,
    /// A common segment was made or refused.
    grown: Condvar,
    /// The reserve thread that tends the ring; without one (tests) segments
    /// are made and destroyed by the requests.
    tender: OnceLock<Arc<ReserveWake>>,
}

impl SharedStaging {
    pub(super) fn new(device: &ID3D12Device) -> Result<Self, Refusal> {
        let first = Segment::create(device, 0, SEGMENT_BYTES)?;
        Ok(Self {
            staging: crate::locks::TimedMutex::new(&crate::locks::UPLOAD_STAGING, Staging::new(first)),
            grown: Condvar::new(),
            tender: OnceLock::new(),
        })
    }

    /// The thread behind `wake` calls [`Self::tend`] from now on.
    pub(super) fn tended_by(&self, wake: Arc<ReserveWake>) {
        let _ = self.tender.set(wake);
    }

    fn lock(&self) -> MutexGuard<'_, Staging> {
        self.staging.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Unlocks. Segments out of use, or a ring short of a spare, wake the
    /// reserve thread; without one the segments are destroyed here.
    fn unlock(&self, mut staging: MutexGuard<'_, Staging>) {
        let Some(tender) = self.tender.get() else {
            let drained = std::mem::take(&mut staging.drained);
            drop(staging);
            drop(drained);
            return;
        };
        let work = !staging.drained.is_empty() || (!staging.refused && staging.wants_spare());
        drop(staging);
        if work {
            tender.wake();
        }
    }

    /// Reserves `size` bytes at `align`; `completed` reads the fence value
    /// that frees slices. `upload-ring-full` at the bound.
    pub(super) fn alloc(&self, device: &ID3D12Device, size: u64, align: u64, completed: impl Fn() -> u64) -> Result<Slice, Refusal> {
        self.alloc_by(|order| Segment::create(device, order.id, order.cap), size, align, completed)
    }

    fn alloc_by(
        &self,
        create: impl Fn(Order) -> Result<Segment, Refusal>,
        size: u64,
        align: u64,
        completed: impl Fn() -> u64,
    ) -> Result<Slice, Refusal> {
        let room = size.max(1);
        loop {
            let done = completed();
            let mut staging = self.lock();
            let slice = match staging.step(room, align, done) {
                Ok(Step::Wait) => {
                    timed!(RING_GROW_WAIT);
                    drop(self.grown.wait_while(staging, |s| s.growing).unwrap_or_else(PoisonError::into_inner));
                    None
                }
                Ok(Step::Create(order)) => {
                    self.unlock(staging);
                    self.made(order, create(order), room, align)?
                }
                Ok(Step::Ready(slice)) => {
                    self.unlock(staging);
                    Some(slice)
                }
                Err(why) => {
                    self.unlock(staging);
                    return Err(why);
                }
            };
            if let Some(mut slice) = slice {
                slice.len = size;
                return Ok(slice);
            }
        }
    }

    /// A request [`Self::alloc`] refused with `upload-ring-full` when no
    /// submitted batch is left to wait for: one dedicated segment of exactly
    /// its size, past [`MAX_STAGING`] (module doc, "Bound"). Another thread
    /// may have made room since the caller last asked [`Self::alloc`]; the
    /// segment is then only one more than needed. A failed create is
    /// `upload-ring-create`. Cold path.
    pub(super) fn alloc_drained(&self, device: &ID3D12Device, size: u64, align: u64, completed: u64) -> Result<Slice, Refusal> {
        let room = size.max(1);
        let mut staging = self.lock();
        let order = staging.order_past_bound(room, completed);
        self.unlock(staging);
        self.made(order, Segment::create(device, order.id, order.cap), room, align)?.ok_or(STAGE_CREATE)
    }

    /// Hands a created segment (or its refusal) to the ring.
    fn made(&self, order: Order, segment: Result<Segment, Refusal>, size: u64, align: u64) -> Result<Option<Slice>, Refusal> {
        let mut staging = self.lock();
        let slice = staging.finish(order, segment, size, align);
        self.unlock(staging);
        if order.role != Role::Dedicated {
            self.grown.notify_all();
        }
        slice
    }

    /// One round of the reserve thread: destroys what is out of use, ends a
    /// measuring period, and makes the spares the ring is short of. Every
    /// driver call is outside the lock.
    pub(super) fn tend(&self, device: &ID3D12Device, completed: impl Fn() -> u64) {
        self.tend_by(|order| Segment::create(device, order.id, order.cap), std::time::Instant::now(), completed);
    }

    fn tend_by(&self, create: impl Fn(Order) -> Result<Segment, Refusal>, now: std::time::Instant, completed: impl Fn() -> u64) {
        let mut settled = false;
        loop {
            let done = completed();
            let mut staging = self.lock();
            staging.reclaim(done);
            if !std::mem::replace(&mut settled, true) {
                staging.settle(now);
            }
            let order = staging.order_spare();
            let drained: Vec<Segment> = staging.drained.drain(..).collect();
            drop(staging);
            if !drained.is_empty() {
                timed!(RING_RELEASE_TIME, drop(drained));
            }
            let Some(order) = order else { return };
            let made = timed!(RING_SPARE_CREATE_TIME, create(order));
            let mut staging = self.lock();
            let taken = staging.finish(order, made, 0, 1);
            staging.refused = taken.is_err();
            drop(staging);
            self.grown.notify_all();
            if let Err(why) = taken {
                // No request waits on this one alone: the next that finds no
                // spare makes its own segment and refuses by name if that
                // fails too. Asked again at the next round.
                count!(RING_SPARE_FAIL, order.cap);
                enginehook_telemetry::every!(64, tracing::warn!(why = why.name(), bytes = order.cap, "staging spare not made"););
                return;
            }
        }
    }

    pub(super) fn tag(&self, keys: &[(u64, u64)], value: u64) {
        let mut staging = self.lock();
        for &key in keys {
            staging.tag(key, value);
        }
    }

    pub(super) fn segments(&self) -> usize {
        self.lock().segments()
    }
}

/// Who reads what an upload writes, said by the caller at the lease: there is
/// no default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// The next engine list may read it: the title asks nothing after the call
    /// that recorded it. Every engine queue GPU-waits it before its next lists
    /// (`UploadTimeline::visible`).
    Visible,
    /// Somebody asks for its proof before any engine list may read it (a
    /// streaming batch's status, a CPU read of a copy): no engine queue waits
    /// for it, and an engine submission does not send it.
    Streamed,
}

/// The slices of one upload. Created by [`Uploader::lease`], consumed by
/// [`Uploader::record`].
pub struct StageLease<'u> {
    pub(super) uploader: &'u Uploader,
    pub(super) class: Class,
    pub(super) keys: Vec<(u64, u64)>,
    /// Bytes reserved, counted toward the batch's submit threshold.
    pub(super) bytes: u64,
    /// The resource the copies write or read (its interface address), 0
    /// when not named (`Uploader::lease_for`).
    pub(super) touches: usize,
    /// The record only reads `touches` ([`Self::reads`]).
    pub(super) reads: bool,
    /// A second resource the record writes or reads, ordered like `touches`
    /// ([`Self::orders`]); 0 when none.
    pub(super) orders: usize,
    /// What the record touches of `touches` and of `orders`.
    pub(super) regions: [super::upload_region::Region; 2],
    /// The queue the record executes on ([`Self::on`]); the direct
    /// queue unless the caller proves its record copy-legal.
    pub(super) engine: super::upload_queues::Engine,
}

impl StageLease<'_> {
    /// Names a second resource and the part of it the record writes or
    /// reads: its records are ordered with every other record naming it,
    /// and behind the loads into that
    /// part.
    pub fn orders(mut self, resource: &windows::Win32::Graphics::Direct3D12::ID3D12Resource, region: super::upload_region::Region) -> Self {
        self.regions[1] = region;
        self.orders = windows::core::Interface::as_raw(resource) as usize;
        self
    }

    /// States that the record only reads the [`Uploader::lease_for`]
    /// resource (a copy or detile source): it is ordered against the
    /// records that write it, never against other reads
    /// (`super::upload_order`). A load on its way into the part it reads still
    /// holds it.
    pub fn reads(mut self) -> Self {
        self.reads = true;
        self
    }

    /// Records on `engine`. [`Engine::Copy`](super::upload_queues::Engine)
    /// only for a record made of copies alone, with no barrier of any kind:
    /// buffer copies, and copies of textures that rest in `COMMON` and no
    /// engine queue writes (`crate::texture::upload_route`). Any record that
    /// needs a barrier stays on the direct queue (the default). What
    /// must follow an earlier copy of the same value runs in an execute call
    /// of its own (`super::upload_order`).
    pub fn on(mut self, engine: super::upload_queues::Engine) -> Self {
        self.engine = engine;
        self
    }

    /// Reserves `size` bytes at `align` (a power of two <= 512). May wait: for a
    /// segment another thread is creating, and at the ring's bound for the
    /// oldest submitted value, as long as the card works (`Uploader::stage_alloc`).
    /// Call it before taking any lock a submit or a recorder needs.
    pub fn alloc(&mut self, size: u64, align: u64) -> Result<Slice, Refusal> {
        let slice = self.uploader.stage_alloc(size, align)?;
        self.keys.push(slice.key);
        self.bytes += size;
        Ok(slice)
    }
}

impl Drop for StageLease<'_> {
    fn drop(&mut self) {
        // Unrecorded (refusal before record): nothing reads the slices.
        // `record` empties `keys` after tagging them.
        if !self.keys.is_empty() {
            self.uploader.stage_tag(&self.keys, 0);
        }
    }
}

#[cfg(test)]
mod drain_tests {
    use std::cell::RefCell;

    use super::{STAGE_CREATE, STAGE_FULL, drain_until_fits};

    /// Runs the drain over `batches` submitted values; the request fits once
    /// `needed` of them completed. Returns the answer and the values waited.
    fn drain(batches: &[u64], needed: usize) -> (Option<usize>, Vec<u64>) {
        let waited = RefCell::new(Vec::new());
        let got = drain_until_fits(
            || {
                let done = waited.borrow().len();
                if done >= needed { Ok(done) } else { Err(STAGE_FULL) }
            },
            || batches.get(waited.borrow().len()).copied(),
            |value| {
                waited.borrow_mut().push(value);
                Ok(())
            },
        )
        .unwrap();
        (got, waited.into_inner())
    }

    #[test]
    fn a_full_ring_waits_submitted_batches_oldest_first_and_never_refuses() {
        assert_eq!(drain(&[7, 8, 9], 2), (Some(2), vec![7, 8]), "no wait beyond the room it needs");
        // Only unrecorded leases hold the ring: no refusal, no endless wait.
        assert_eq!(drain(&[7], 2), (None, vec![7]));
        assert_eq!(drain(&[], 1), (None, vec![]));
    }

    #[test]
    fn another_failure_ends_the_drain_by_its_own_name() {
        let create = drain_until_fits::<()>(|| Err(STAGE_CREATE), || Some(1), |_| panic!("no wait"));
        assert_eq!(create.unwrap_err(), STAGE_CREATE);
        let stalled = drain_until_fits::<()>(|| Err(STAGE_FULL), || Some(1), |_| Err(super::STAGE_MAP));
        assert_eq!(stalled.unwrap_err(), super::STAGE_MAP);
    }
}

#[cfg(test)]
#[path = "tests_stage.rs"]
mod tests;
