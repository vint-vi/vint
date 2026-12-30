//! The device part of `gpu_time::cull`: the readback buffers, the copies
//! recorded behind the title's own barriers and the writer thread of
//! `gpu-cull.tsv`.
//!
//! In a frame that is not sampled a barrier call costs one load and test. In
//! a sampled one each flush adds a 32 KiB copy between two buffer barriers
//! and each view a 4-byte one. Nothing waits: the writer thread reads a
//! sample [`cull::AGE`] presented frames later.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Resource, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS};

use super::cull::{self, Flush, Period, Place, RESET_PHASE, RING_BYTES, UNWRITTEN, VIEWS};
use super::marker_on::presented;

/// Flush samples on their way: about four sampled frames of 60 flushes.
const SLOTS: usize = 256;
/// Total samples on their way per view.
const TOTAL_SLOTS: usize = 16;
/// How often finished samples are read.
const SCAN: Duration = Duration::from_millis(250);
/// Scans per written period (one second).
const SCANS: u32 = 4;

/// The buffers to sample, as the engine holds them now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Watch {
    /// The batch-cull ring's native resources.
    pub ring: [usize; 3],
    /// The compute-culling totals' native resources, by view.
    pub totals: [usize; VIEWS],
}

static RING: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];
static TOTALS: [AtomicUsize; VIEWS] = [const { AtomicUsize::new(0) }; VIEWS];
static PLACE: OnceLock<fn() -> Place> = OnceLock::new();

/// Names the buffers to sample (a store per changed one).
pub fn watch(w: &Watch) {
    for (slot, &now) in RING.iter().zip(&w.ring).chain(TOTALS.iter().zip(&w.totals)) {
        if slot.load(Ordering::Relaxed) != now {
            slot.store(now, Ordering::Release);
        }
    }
}

/// Names the reader of the title's recording place (once), called on the
/// recording thread.
pub fn set_place(reader: fn() -> Place) {
    let _ = PLACE.set(reader);
}

/// The title's render phase on this thread: its draw-list index, set when the
/// title begins a draw list and cleared when it ends it; 0 outside, on a thread
/// without title TLS and before [`set_place`].
#[inline]
pub fn phase() -> u32 {
    PLACE.get().map_or(0, |place| place().phase)
}

struct Readback {
    ring: ID3D12Resource,
    ring_words: *mut u32,
    totals: ID3D12Resource,
    total_words: *mut u32,
}

// SAFETY: a slot's words are written by the CPU while it is reserved and read
// after its copy finished; telemetry tolerates a torn read. The COM objects
// are free-threaded.
unsafe impl Send for Readback {}
// SAFETY: as above.
unsafe impl Sync for Readback {}

static READBACK: OnceLock<Readback> = OnceLock::new();

/// Creates the readback buffers (once).
pub(crate) fn init(device: &ID3D12Device) {
    if READBACK.get().is_some() {
        return;
    }
    let made = super::work_on::readback(device, SLOTS as u64 * RING_BYTES).and_then(|(ring, ring_words)| {
        let (totals, total_words) = super::work_on::readback(device, (VIEWS * TOTAL_SLOTS * 4) as u64)?;
        Ok(Readback { ring, ring_words: ring_words.cast(), totals, total_words: total_words.cast() })
    });
    match made {
        Ok(readback) => {
            let _ = READBACK.set(readback);
        }
        Err(e) => tracing::warn!(error = %e, "gpu cull readback not created: culling counts unsampled"),
    }
}

/// A flush sample: its presented frame and, once the title closed the flush,
/// its CPU counts.
#[derive(Clone, Copy)]
struct Sample {
    frame: u64,
    flush: Option<Flush>,
}

static SAMPLES: Mutex<[Option<Sample>; SLOTS]> = Mutex::new([None; SLOTS]);
/// Flushes that found no free slot.
static NO_SLOT: AtomicU64 = AtomicU64::new(0);

/// A view's totals: the frame each slot was copied in (0: free).
static TOTAL_FRAMES: [[AtomicU64; TOTAL_SLOTS]; VIEWS] = [const { [const { AtomicU64::new(0) }; TOTAL_SLOTS] }; VIEWS];

thread_local! {
    /// The sample copied for the flush this thread is filling.
    static OPEN: Cell<Option<usize>> = const { Cell::new(None) };
}

/// A copy to record between two barriers of the source buffer.
pub(crate) struct Copy {
    pub destination: &'static ID3D12Resource,
    pub offset: u64,
    pub bytes: u64,
}

/// Whether the current frame is sampled and there is something to sample.
#[inline]
pub(crate) fn armed() -> bool {
    cull::sampled(presented()) && RING[0].load(Ordering::Relaxed) != 0
}

/// The copy to record after the title's barrier that gave `resource` the
/// access `after`, on a direct list.
pub(crate) fn take(resource: usize, after: u32) -> Option<Copy> {
    if resource == 0 {
        return None;
    }
    let holds = |list: &[AtomicUsize]| list.iter().position(|r| r.load(Ordering::Acquire) == resource);
    if after & D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT.0 as u32 != 0 {
        holds(&RING).and_then(|_| take_ring(resource))
    } else if after & D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32 != 0 {
        holds(&TOTALS).and_then(|view| take_total(view, resource))
    } else {
        None
    }
}

/// Whether the live buffer `resource` holds at least `bytes`.
fn wide(resource: usize, bytes: u64) -> bool {
    let raw = resource as *mut std::ffi::c_void;
    // SAFETY: the live native buffer of the title's barrier, borrowed.
    unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.is_some_and(|r| unsafe { r.GetDesc() }.Width >= bytes)
}

fn take_ring(resource: usize) -> Option<Copy> {
    let readback = READBACK.get()?;
    if !cull::ring_is_current(PLACE.get()?()) || !wide(resource, RING_BYTES) {
        return None;
    }
    let at = {
        let mut samples = SAMPLES.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(at) = samples.iter().position(Option::is_none) else {
            NO_SLOT.fetch_add(1, Ordering::Relaxed);
            OPEN.set(None);
            return None;
        };
        samples[at] = Some(Sample { frame: presented(), flush: None });
        at
    };
    let words = RING_BYTES as usize / 4;
    for word in [0, words - cull::RECORD_BYTES / 4] {
        // SAFETY: inside slot `at` of the mapped buffer, reserved above.
        unsafe { readback.ring_words.add(at * words + word).write_volatile(UNWRITTEN) };
    }
    OPEN.set(Some(at));
    Some(Copy { destination: &readback.ring, offset: at as u64 * RING_BYTES, bytes: RING_BYTES })
}

fn take_total(view: usize, resource: usize) -> Option<Copy> {
    let readback = READBACK.get()?;
    // The reset pass: its barrier comes before the clear, so the buffer
    // holds the finished total of the frame before.
    if PLACE.get()?().phase != RESET_PHASE || !wide(resource, 4) {
        return None;
    }
    let frame = presented().max(1);
    let at = (frame / cull::EVERY) as usize % TOTAL_SLOTS;
    if TOTAL_FRAMES[view][at].compare_exchange(0, frame, Ordering::AcqRel, Ordering::Relaxed).is_err() {
        return None;
    }
    let word = view * TOTAL_SLOTS + at;
    // SAFETY: inside the mapped buffer, the slot reserved above.
    unsafe { readback.total_words.add(word).write_volatile(UNWRITTEN) };
    Some(Copy { destination: &readback.totals, offset: word as u64 * 4, bytes: 4 })
}

/// The title closed the flush this thread was filling.
pub fn flushed(flush: Flush) {
    if let Some(at) = OPEN.take() {
        let mut samples = SAMPLES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(sample) = &mut samples[at] {
            sample.flush = Some(flush);
        }
    }
}

static PYRAMIDS: Mutex<BTreeMap<(u32, bool), u64>> = Mutex::new(BTreeMap::new());

/// One depth-pyramid build of the title in `phase`.
pub fn pyramid(phase: u32, occluders: bool) {
    *PYRAMIDS.lock().unwrap_or_else(PoisonError::into_inner).entry((phase, occluders)).or_default() += 1;
}

static LOD: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static LOD_KNOWN: AtomicBool = AtomicBool::new(false);

/// The title's LOD scale and the camera's vertical field of view (degrees).
pub fn lod(scale: f32, fov: f32) {
    LOD[0].store(scale.to_bits(), Ordering::Relaxed);
    LOD[1].store(fov.to_bits(), Ordering::Relaxed);
    LOD_KNOWN.store(true, Ordering::Release);
}

/// Moves every sample finished at presented frame `now` into `period`.
pub(crate) fn scan(period: &mut Period, now: u64) {
    if let Some(readback) = READBACK.get() {
        let words = RING_BYTES as usize / 4;
        for at in 0..SLOTS {
            let done = SAMPLES.lock().unwrap_or_else(PoisonError::into_inner)[at].filter(|s| cull::readable(s.frame, now));
            let Some(sample) = done else { continue };
            // A flush without batches executes nothing.
            if let Some(flush) = sample.flush.filter(|f| f.batches > 0) {
                // SAFETY: slot `at` of the mapped buffer; its copy finished
                // (`cull::AGE`) or never ran, and it is still reserved.
                let ring = unsafe { std::slice::from_raw_parts(readback.ring_words.add(at * words), words) };
                period.flush(sample.frame, flush, cull::counts(ring, flush.batches));
            }
            SAMPLES.lock().unwrap_or_else(PoisonError::into_inner)[at] = None;
        }
        for (view, frames) in TOTAL_FRAMES.iter().enumerate() {
            for (at, frame) in frames.iter().enumerate() {
                let copied = frame.load(Ordering::Acquire);
                if copied == 0 || !cull::readable(copied, now) {
                    continue;
                }
                // SAFETY: inside the mapped buffer, as above.
                let total = unsafe { readback.total_words.add(view * TOTAL_SLOTS + at).read_volatile() };
                if total != UNWRITTEN {
                    period.total(view, total);
                }
                frame.store(0, Ordering::Release);
            }
        }
    }
    period.lost += NO_SLOT.swap(0, Ordering::Relaxed);
    for ((phase, occluders), n) in std::mem::take(&mut *PYRAMIDS.lock().unwrap_or_else(PoisonError::into_inner)) {
        period.pyramid(phase, occluders, n);
    }
    if LOD_KNOWN.load(Ordering::Acquire) {
        let [scale, fov] = [0, 1].map(|i| f32::from_bits(LOD[i].load(Ordering::Relaxed)));
        period.value("lod-scale", scale);
        period.value("fov-degrees", fov);
        period.value("fov-factor", cull::fov_factor(fov));
    }
}

/// Names the run's `gpu-cull.tsv` and starts its writer thread (once). Every
/// period is flushed to the disk itself: a run that ends in a reset of the
/// machine keeps what it wrote.
pub fn set_file(path: PathBuf) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let started = std::thread::Builder::new().name("telemetry-cull".into()).spawn(move || {
        let Ok(mut file) = std::fs::File::create(&path) else {
            tracing::warn!("gpu-cull.tsv not created: culling counts unwritten");
            return;
        };
        let _ = file.write_all(cull::TSV_HEADER.as_bytes());
        for number in 1u64.. {
            let mut period = Period::default();
            let from = presented();
            for _ in 0..SCANS {
                std::thread::sleep(SCAN);
                scan(&mut period, presented());
            }
            let mut text = period.rows(number, presented() - from);
            let records = crate::measure::mesh_groups::take();
            text.push_str(&crate::measure::mesh_groups::rows(&records, number));
            text.push_str(&crate::measure::shadow_lights::rows(&crate::measure::shadow_lights::take(), &records.tagged, presented() - from, number));
            // A failed write loses a measurement, nothing else.
            if !text.is_empty() && file.write_all(text.as_bytes()).is_ok() {
                let _ = file.sync_data();
            }
        }
    });
    if let Err(e) = started {
        tracing::warn!(error = %e, "gpu cull writer not started");
    }
}
