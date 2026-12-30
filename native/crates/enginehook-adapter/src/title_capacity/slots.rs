//! The persistent descriptor slots' two ends.
//!
//! - **Empty list**: the engine hands back null when no slot is left and none
//!   of its 27 title callers checks. Its last four instructions run in a stub
//!   that stops by name on null, whoever asked.
//! - **Reading** (measuring build only): the same stub counts slots taken, a
//!   stub at the release counts them back, and once a second the constants
//!   pool's reporter writes the live count and the highest one seen.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use enginehook_contract::refusal::{Value, hex, stop_with};
use enginehook_core::budget::GAUGE;

use super::SEAM_DESCRIPTORS;
use crate::buffer::VA_RECORD_POOL_EMPTY;

/// Slots taken and not returned (measuring build; else 0).
pub(super) static LIVE: AtomicU64 = AtomicU64::new(0);
/// Draw-resource records handed out since the start (measuring build; else 0).
pub(super) static RECORDS_TAKEN: AtomicU64 = AtomicU64::new(0);
static PEAK: AtomicU64 = AtomicU64::new(0);
/// The addresses of the two halves of the configured count, and the shift.
static COUNTS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static SHIFT: AtomicU64 = AtomicU64::new(0);

pub(super) fn set_facts(counts: [usize; 2], shift: u8) {
    SHIFT.store(u64::from(shift), Ordering::Release);
    for (to, at) in COUNTS.iter().zip(counts) {
        to.store(at, Ordering::Release);
    }
}

/// The title's configured count of slots; 0 before the rows are installed or
/// the title wrote its configuration.
fn title_slots() -> u64 {
    COUNTS
        .iter()
        .map(|at| match at.load(Ordering::Acquire) {
            0 => 0,
            // SAFETY: the title's two `.data` counts (verified row), read only.
            at => u64::from(unsafe { (at as *const u32).read_volatile() }),
        })
        .sum()
}

/// Reached from the allocator's stub with no slot left, the stack as at a
/// function entry of the allocator's caller.
pub extern "system" fn slots_empty() -> ! {
    let title = title_slots();
    let frames = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        SEAM_DESCRIPTORS,
        VA_RECORD_POOL_EMPTY,
        &[
            ("slots", Value::U(title << SHIFT.load(Ordering::Acquire))),
            ("title_slots", Value::U(title)),
            ("counted_live", Value::U(LIVE.load(Ordering::Relaxed))),
            ("counted_peak", Value::U(PEAK.load(Ordering::Relaxed))),
            ("local_budget", hex(GAUGE.budget())),
            ("local_used", hex(GAUGE.used())),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}

/// The measuring build's line: the live slots now, of all, and the highest
/// count any call saw; `None` before the title made its list.
pub fn line() -> Option<String> {
    let slots = title_slots() << SHIFT.load(Ordering::Acquire);
    if slots == 0 {
        return None;
    }
    let live = LIVE.load(Ordering::Relaxed);
    let peak = PEAK.fetch_max(live, Ordering::Relaxed).max(live);
    Some(render(live, peak, slots))
}

/// The measuring build's line: the draw-resource records (48 bytes each)
/// handed out since the call before, per presented frame. One caller.
#[cfg(feature = "telemetry")]
pub fn records_line() -> String {
    static BEFORE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
    let now = [RECORDS_TAKEN.load(Ordering::Relaxed), enginehook_telemetry::perf::presents()];
    let [records, frames] = [0, 1].map(|i| now[i] - BEFORE[i].swap(now[i], Ordering::Relaxed));
    render_records(records, frames)
}

#[cfg(any(test, feature = "telemetry"))]
pub(super) fn render_records(records: u64, frames: u64) -> String {
    format!("draw-records taken={records} frames={frames} per_frame={:.0}", records as f64 / frames.max(1) as f64)
}

pub(super) fn render(live: u64, peak: u64, slots: u64) -> String {
    let pct = |n: u64| n as f64 * 100.0 / slots as f64;
    format!("descriptor-slots live={live}/{slots}({:.1}%) peak={peak}({:.1}%)", pct(live), pct(peak))
}
