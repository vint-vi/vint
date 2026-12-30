//! The heaps the engine links through (RTV, DSV and the CPU sampler heap):
//! engine RAM at the CPU start the engine sees, one native heap at the same
//! index.
//!
//! # Contract
//!
//! - **Decision**: device slot `0x70` for the RTV (4096) and DSV (2048) heaps, and for
//!   the 128 samplers no shader sees.
//! - **Object**: the engine keeps each heap's free list **inside the heap's CPU
//!   descriptor memory**; the samplers' links are written once, before any sampler
//!   exists. A D3D12 CPU descriptor handle is not application memory, so the heap
//!   object answers a CPU start in engine RAM (`count * increment` bytes, links only,
//!   never descriptor bytes) and the native heap keeps the same index: native handle =
//!   `native_start + (engine_handle - engine_start)`.
//! - **Allocation**: the RAM block and the native heap are owned by the
//!   console heap object; this registry holds their addresses for the view
//!   slots (`0xa0`/`0xa8`), the list's OM/clear handles, and the sampler
//!   create and copy (`0x1e8`/`0xc0`).
//! - **Completion**: a view exists when the slot returns (CPU timeline).
//! - **Retirement**: the console heap object's final release retires the
//!   entry; a later heap of the same type may then publish.
//! - **Failure**: `descriptor-target-increment` (an increment that cannot
//!   hold the engine's dword link),
//!   `descriptor-target-span`, `descriptor-target-second` (a second live heap
//!   of one type).
//!
//! Lock-free on the read side: one acquire load, a subtraction, a compare and
//! a remainder. Publication happens a handful of times per run, under a mutex.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::D3D12_CPU_DESCRIPTOR_HANDLE;

/// An increment smaller than the engine's dword link.
pub const TARGET_INCREMENT: &str = "descriptor-target-increment";
/// A span that is zero or overflows.
pub const TARGET_SPAN: &str = "descriptor-target-span";
/// A second live heap of one type.
pub const TARGET_SECOND: &str = "descriptor-target-second";

/// Which heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    /// D3D12 heap type 2.
    Rtv,
    /// D3D12 heap type 3.
    Dsv,
    /// D3D12 heap type 1, the one no shader sees (the copy source).
    Sampler,
}

impl TargetKind {
    /// The kind of a CPU-only heap of a D3D12 heap type, `None` for views.
    pub const fn of(heap_type: u32) -> Option<Self> {
        match heap_type {
            1 => Some(TargetKind::Sampler),
            2 => Some(TargetKind::Rtv),
            3 => Some(TargetKind::Dsv),
            _ => None,
        }
    }
}

/// The decoded shape of one target heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetPlan {
    count: u32,
    increment: u32,
}

impl TargetPlan {
    /// Decodes `count` descriptors of the native `increment`.
    pub fn new(count: u32, increment: u32) -> Result<Self, &'static str> {
        // The engine's link is a dword at the slot's start. Any stride works: pop
        // multiplies, push divides (`div [heap+0x30]`), so the native RTV/DSV
        // increment needs no power of two.
        if increment < 4 {
            return Err(TARGET_INCREMENT);
        }
        if count == 0 {
            return Err(TARGET_SPAN);
        }
        (count as usize)
            .checked_mul(increment as usize)
            .ok_or(TARGET_SPAN)?;
        Ok(TargetPlan { count, increment })
    }

    /// Bytes of engine RAM (and of native handle space).
    pub const fn span(&self) -> usize {
        self.count as usize * self.increment as usize
    }

    /// The engine RAM block: zeroed, `span` bytes rounded up to `u64`s.
    pub fn engine_block(&self) -> Box<[u64]> {
        vec![0u64; self.span().div_ceil(8)].into_boxed_slice()
    }

    /// The native increment.
    pub const fn increment(&self) -> u32 {
        self.increment
    }
}

/// One published heap: engine start, native start, span and increment mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetRange {
    /// The CPU start the engine sees (engine RAM).
    pub engine_start: usize,
    /// The native heap's CPU start.
    pub native_start: usize,
    /// Bytes of handle space.
    pub span: usize,
    /// The native increment (any size >= 4: the device's RTV/DSV size, e.g.
    /// 224 for a DSV on RDNA3; never a power-of-two assumption).
    pub increment: usize,
}

impl TargetRange {
    /// The native handle of an engine handle inside this range.
    #[inline]
    pub fn native(&self, handle: usize) -> Option<usize> {
        let offset = handle.wrapping_sub(self.engine_start);
        // The engine's handles are `start + stride * i` with the stride the device
        // answered, so the boundary test is a remainder, not a mask.
        (offset < self.span && offset % self.increment == 0).then(|| self.native_start + offset)
    }

    /// As [`TargetRange::native`], for `count` descriptors from `handle` that
    /// all lie inside this range.
    #[inline]
    pub fn native_run(&self, handle: usize, count: u32) -> Option<usize> {
        let last = (count as usize).checked_sub(1)?.checked_mul(self.increment)?;
        self.native(handle.checked_add(last)?)?;
        self.native(handle)
    }
}

struct Slot {
    engine: AtomicUsize,
    native: AtomicUsize,
    span: AtomicUsize,
    increment: AtomicUsize,
}

impl Slot {
    const fn new() -> Self {
        Slot {
            engine: AtomicUsize::new(0),
            native: AtomicUsize::new(0),
            span: AtomicUsize::new(0),
            increment: AtomicUsize::new(0),
        }
    }

    #[inline]
    fn range(&self) -> Option<TargetRange> {
        let engine_start = self.engine.load(Ordering::Acquire);
        (engine_start != 0).then(|| TargetRange {
            engine_start,
            native_start: self.native.load(Ordering::Relaxed),
            span: self.span.load(Ordering::Relaxed),
            increment: self.increment.load(Ordering::Relaxed),
        })
    }
}

static RTV: Slot = Slot::new();
static DSV: Slot = Slot::new();
static SAMPLER: Slot = Slot::new();
static WRITER: Mutex<()> = Mutex::new(());

fn slot(kind: TargetKind) -> &'static Slot {
    match kind {
        TargetKind::Rtv => &RTV,
        TargetKind::Dsv => &DSV,
        TargetKind::Sampler => &SAMPLER,
    }
}

/// Publishes one live heap of `kind`. A second live heap of a kind is
/// `descriptor-target-second`.
pub fn publish(kind: TargetKind, range: TargetRange) -> Result<(), &'static str> {
    let _writer = WRITER.lock().unwrap_or_else(PoisonError::into_inner);
    let slot = slot(kind);
    if slot.engine.load(Ordering::Acquire) != 0 {
        return Err(TARGET_SECOND);
    }
    slot.native.store(range.native_start, Ordering::Relaxed);
    slot.span.store(range.span, Ordering::Relaxed);
    slot.increment.store(range.increment, Ordering::Relaxed);
    slot.engine.store(range.engine_start, Ordering::Release);
    Ok(())
}

/// Retires the live heap of `kind` whose engine start is `engine_start`.
pub fn retire(kind: TargetKind, engine_start: usize) {
    let _writer = WRITER.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = slot(kind)
        .engine
        .compare_exchange(engine_start, 0, Ordering::AcqRel, Ordering::Acquire);
}

/// The live range of `kind`.
#[inline]
pub fn range(kind: TargetKind) -> Option<TargetRange> {
    slot(kind).range()
}

/// The native CPU handle of an engine handle of `kind`, or `None` when the
/// handle is in no live heap of that kind (or not on a descriptor boundary).
#[inline]
pub fn native(kind: TargetKind, handle: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
    slot(kind)
        .range()?
        .native(handle.ptr)
        .map(|ptr| D3D12_CPU_DESCRIPTOR_HANDLE { ptr })
}
