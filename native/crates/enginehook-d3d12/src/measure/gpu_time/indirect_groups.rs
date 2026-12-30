//! The full measuring tier's group counts of compute `ExecuteIndirect`s,
//! per program.
//!
//! The title's producers write the dispatch arguments on the GPU, so no CPU
//! path holds them. As for the mesh executes (`work_on::sample_copy`), a
//! sampled execute copies its 12-byte `D3D12_DISPATCH_ARGUMENTS` record into
//! a readback slot, between two buffer barriers that move the title's buffer
//! from indirect-argument to copy-source access and back (the title's own
//! barrier made the producer's writes visible to the argument read). A
//! program is sampled at most once every [`EVERY`] presented frames; the
//! presented frame reads the arrived slots and keeps each program's largest
//! x, y and z. A program is logged when its first sample arrives and again
//! when one of its maxima grows (a few lines per program, never per call),
//! with the D3D12 per-dimension limit test. Telemetry only: nothing here
//! decides what runs.
//!
//! Only signatures of one plain `DISPATCH` argument are sampled (the title's
//! two dispatch signatures, `console/device/signature.rs`): their record is
//! the arguments at the execute's offset.
//!
//! A direct dispatch's counts are the call's own ([`direct`]): each program's
//! largest are kept beside the sampled ones and logged as `gpu-direct-groups`
//! from [`DIRECT_FLOOR`] on.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7, ID3D12Resource, D3D12_BARRIER_ACCESS,
    D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_GROUP,
    D3D12_BARRIER_GROUP_0, D3D12_BARRIER_SYNC, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_EXECUTE_INDIRECT,
    D3D12_BARRIER_TYPE_BUFFER, D3D12_BUFFER_BARRIER,
};

/// Samples in flight at once (one 16-byte readback slot each).
const SLOTS: usize = 64;
/// Programs told apart (open addressing on the host pipeline).
const PROGRAMS: usize = 1024;
/// Presented frames between two samples of one program.
const EVERY: u64 = 64;
/// A slot whose sample has not arrived after this many frames is freed (its
/// list was never executed).
const STALE: u64 = 1024;
/// The D3D12 group limit per dimension.
pub const LIMIT: u32 = 65_535;
/// The dispatch signatures told apart (the title creates two).
const SIGNATURES: usize = 8;
/// The bytes of `D3D12_DISPATCH_ARGUMENTS`.
const RECORD: u64 = 12;

struct Readback {
    resource: ID3D12Resource,
    mapped: *mut u32,
}

// SAFETY: a slot's words are written by the CPU only while the slot is
// claimed and read by the frame scan; telemetry tolerates a torn read. The
// COM object is free-threaded.
unsafe impl Send for Readback {}
// SAFETY: as above.
unsafe impl Sync for Readback {}

static READBACK: OnceLock<Readback> = OnceLock::new();
static DISPATCH: [AtomicUsize; SIGNATURES] = [const { AtomicUsize::new(0) }; SIGNATURES];
/// The pipeline a slot samples (0: free) and the frame it was claimed.
static SLOT_PIPELINE: [AtomicUsize; SLOTS] = [const { AtomicUsize::new(0) }; SLOTS];
static SLOT_FRAME: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
/// Per program: its pipeline, the first frame it may be sampled again, and
/// its largest x, y, z (0: none arrived).
static KEY: [AtomicUsize; PROGRAMS] = [const { AtomicUsize::new(0) }; PROGRAMS];
static NEXT: [AtomicU64; PROGRAMS] = [const { AtomicU64::new(0) }; PROGRAMS];
static MAX: [[AtomicU32; 3]; PROGRAMS] = [const { [const { AtomicU32::new(0) }; 3] }; PROGRAMS];
/// The same for its direct dispatches.
static DIRECT_MAX: [[AtomicU32; 3]; PROGRAMS] = [const { [const { AtomicU32::new(0) }; 3] }; PROGRAMS];
static FRAME: AtomicU64 = AtomicU64::new(0);

/// Direct counts below this are not told: a 7680x4320 picture has nine times
/// the pixels of a 2560x1440 one, and nine times fewer stays inside the limit.
const DIRECT_FLOOR: u32 = LIMIT / 9;

/// Creates the readback (once).
pub(super) fn init(device: &ID3D12Device) {
    if READBACK.get().is_some() {
        return;
    }
    match super::work_on::readback(device, SLOTS as u64 * 16) {
        Ok((resource, mapped)) => {
            let _ = READBACK.set(Readback { resource, mapped: mapped.cast() });
        }
        Err(e) => tracing::warn!(error = %e, "gpu indirect group readback not created: dispatch groups unsampled"),
    }
}

/// Notes the command signature created at `raw`: whether its record is one
/// plain dispatch. A released signature's address answers its new kind.
pub fn note_signature(raw: usize, dispatch: bool) {
    for slot in &DISPATCH {
        if slot.load(Ordering::Acquire) == raw && !dispatch {
            slot.store(0, Ordering::Release);
        }
    }
    if dispatch && !is_dispatch(raw) {
        for slot in &DISPATCH {
            if slot.compare_exchange(0, raw, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return;
            }
        }
    }
}

fn is_dispatch(raw: usize) -> bool {
    raw != 0 && DISPATCH.iter().any(|slot| slot.load(Ordering::Acquire) == raw)
}

/// The program entry of `pipeline`, made on first use; `None` when full.
fn program(pipeline: usize) -> Option<usize> {
    let start = (pipeline >> 4).wrapping_mul(0x9E37_79B9) % PROGRAMS;
    for step in 0..PROGRAMS {
        let at = (start + step) % PROGRAMS;
        match KEY[at].compare_exchange(0, pipeline, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(at),
            Err(key) if key == pipeline => return Some(at),
            Err(_) => {}
        }
    }
    None
}

/// Whether `pipeline`'s next sample is due this frame: claims it.
fn due(at: usize) -> bool {
    let frame = FRAME.load(Ordering::Relaxed);
    let next = NEXT[at].load(Ordering::Relaxed);
    next <= frame && NEXT[at].compare_exchange(next, frame + EVERY, Ordering::AcqRel, Ordering::Relaxed).is_ok()
}

fn buffer_barrier(resource: &ID3D12Resource, sync: [D3D12_BARRIER_SYNC; 2], access: [D3D12_BARRIER_ACCESS; 2]) -> D3D12_BUFFER_BARRIER {
    D3D12_BUFFER_BARRIER {
        SyncBefore: sync[0],
        SyncAfter: sync[1],
        AccessBefore: access[0],
        AccessAfter: access[1],
        // SAFETY: a borrowed interface pointer; `ManuallyDrop` never releases it.
        pResource: ManuallyDrop::new(Some(unsafe { std::mem::transmute_copy::<ID3D12Resource, ID3D12Resource>(resource) })),
        Offset: 0,
        Size: u64::MAX,
    }
}

fn barrier(list7: &ID3D12GraphicsCommandList7, barrier: D3D12_BUFFER_BARRIER) {
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: &barrier },
    };
    // SAFETY: an open list; the borrowed resource lives for the call.
    unsafe { list7.Barrier(std::slice::from_ref(&group)) };
}

/// One non-mesh `ExecuteIndirect` of `pipeline` (the bound compute program)
/// on `signature`'s records at `arguments` + `offset`, in indirect-argument
/// access: samples its group counts when the program is due.
pub fn sample(
    list: &ID3D12GraphicsCommandList,
    list7: Option<&ID3D12GraphicsCommandList7>,
    signature: usize,
    arguments: &ID3D12Resource,
    offset: u64,
    pipeline: usize,
) {
    let (Some(rb), Some(list7)) = (READBACK.get(), list7) else { return };
    if pipeline == 0 || !is_dispatch(signature) {
        return;
    }
    let Some(at) = program(pipeline) else { return };
    if !due(at) {
        return;
    }
    let Some(slot) = (0..SLOTS)
        .find(|&s| SLOT_PIPELINE[s].compare_exchange(0, pipeline, Ordering::AcqRel, Ordering::Acquire).is_ok())
    else {
        NEXT[at].store(0, Ordering::Relaxed);
        return;
    };
    SLOT_FRAME[slot].store(FRAME.load(Ordering::Relaxed), Ordering::Relaxed);
    for word in 0..3 {
        // SAFETY: inside the mapped buffer; the slot is claimed.
        unsafe { rb.mapped.add(slot * 4 + word).write_volatile(u32::MAX) };
    }
    let indirect = (D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT);
    let copy = (D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_COPY_SOURCE);
    barrier(list7, buffer_barrier(arguments, [indirect.0, copy.0], [indirect.1, copy.1]));
    // SAFETY: an open list; the readback is a copy destination for its whole
    // life; the slot is inside it and the record inside the title's buffer
    // (the execute reads the same 12 bytes).
    unsafe { list.CopyBufferRegion(&rb.resource, slot as u64 * 16, arguments, offset, RECORD) };
    barrier(list7, buffer_barrier(arguments, [copy.0, indirect.0], [copy.1, indirect.1]));
}

/// One direct dispatch of `pipeline`: keeps the program's largest x, y and z
/// and logs it when one from [`DIRECT_FLOOR`] on grows.
pub fn direct(pipeline: usize, groups: [u32; 3]) {
    if pipeline == 0 || groups.iter().all(|&g| g < DIRECT_FLOOR) {
        return;
    }
    let Some(at) = program(pipeline) else { return };
    let mut grew = false;
    for (max, &count) in DIRECT_MAX[at].iter().zip(&groups) {
        grew |= max.fetch_max(count, Ordering::Relaxed) < count;
    }
    if grew {
        let [x, y, z] = std::array::from_fn(|d| DIRECT_MAX[at][d].load(Ordering::Relaxed));
        tracing::info!(
            program = %super::pass_on::pipeline_name(pipeline),
            x, y, z, over_limit = maxima_over_limit([x, y, z]),
            "gpu-direct-groups"
        );
    }
}

/// One presented frame: reads the arrived samples into their programs'
/// maxima, logs a program whose maximum grew, frees stale slots.
pub(super) fn frame() {
    let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
    let Some(rb) = READBACK.get() else { return };
    for slot in 0..SLOTS {
        let pipeline = SLOT_PIPELINE[slot].load(Ordering::Acquire);
        if pipeline == 0 {
            continue;
        }
        // SAFETY: inside the mapped buffer (telemetry tolerates a torn read).
        let words: [u32; 3] = std::array::from_fn(|w| unsafe { rb.mapped.add(slot * 4 + w).read_volatile() });
        if words.contains(&u32::MAX) {
            if frame.saturating_sub(SLOT_FRAME[slot].load(Ordering::Relaxed)) > STALE {
                SLOT_PIPELINE[slot].store(0, Ordering::Release);
            }
            continue;
        }
        SLOT_PIPELINE[slot].store(0, Ordering::Release);
        let Some(at) = program(pipeline) else { continue };
        let mut grew = false;
        for (max, &count) in MAX[at].iter().zip(&words) {
            grew |= max.fetch_max(count, Ordering::Relaxed) < count;
        }
        if grew {
            let [x, y, z] = std::array::from_fn(|d| MAX[at][d].load(Ordering::Relaxed));
            let over = maxima_over_limit([x, y, z]);
            tracing::info!(
                program = %super::pass_on::pipeline_name(pipeline),
                x, y, z, over_limit = over,
                "gpu-indirect-groups"
            );
        }
    }
}

/// Whether a dispatch of `groups` exceeds the D3D12 limit in a dimension.
pub fn maxima_over_limit(groups: [u32; 3]) -> bool {
    groups.iter().any(|&g| g > LIMIT)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_limit_is_per_dimension() {
        assert!(!super::maxima_over_limit([65_535, 65_535, 65_535]));
        assert!(super::maxima_over_limit([65_536, 1, 1]));
        assert!(super::maxima_over_limit([1, 1, 65_536]));
    }

    #[test]
    fn a_program_is_due_once_per_period() {
        let at = super::program(0x1230).expect("an entry");
        assert_eq!(super::program(0x1230), Some(at), "the same pipeline keeps its entry");
        assert!(super::due(at));
        assert!(!super::due(at), "not again in the same period");
    }
}
