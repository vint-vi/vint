//! The partial tier's exposed-compute table (module doc of
//! `gpu_time::exposed`): the collector the frame timers fill while they read
//! their executes, and `gpu-exposed.tsv` with one `gpu-exposed` log line,
//! written with the engine-pass report once per second by the reader thread.
//! One short lock per read execute or compute part; no timestamp, no wait.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use super::exposed::{tsv_row, Collector, Part, TSV_HEADER};

static COLLECTOR: Mutex<Collector> = Mutex::new(Collector::new());
/// The run's `gpu-exposed.tsv`, once the app named it.
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// Names the file the report appends to; once. Truncated with its header.
pub(super) fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, TSV_HEADER);
    }
}

/// One read direct execute of `frame` on the CPU's clock.
pub(super) fn direct(frame: u64, span: Option<(u64, u64)>) {
    COLLECTOR.lock().unwrap_or_else(PoisonError::into_inner).direct(frame, span);
}

/// One read compute list part of `frame`.
pub(super) fn compute(frame: u64, part: Option<Part>) {
    COLLECTOR.lock().unwrap_or_else(PoisonError::into_inner).compute(frame, part);
}

/// Writes the frames both queues moved past.
pub(super) fn report() {
    let (rows, dropped) = {
        let mut collector = COLLECTOR.lock().unwrap_or_else(PoisonError::into_inner);
        (collector.close(), std::mem::take(&mut collector.dropped))
    };
    if rows.is_empty() {
        return;
    }
    let ms = |ns: u64| ns as f64 / 1e6 / rows.len() as f64;
    let accel = |pick: fn(&(u8, u64, u64)) -> u64| ms(rows.iter().flat_map(|r| &r.accel).map(pick).sum());
    enginehook_contract::elog!(
        perf,
        info,
        "gpu-exposed frames={} compute_ms={:.3} exposed_ms={:.3} accel_ms={:.3} accel_exposed_ms={:.3} dropped={dropped}",
        rows.len(),
        ms(rows.iter().map(|r| r.busy).sum()),
        ms(rows.iter().map(|r| r.exposed).sum()),
        accel(|a| a.1),
        accel(|a| a.2),
    );
    let Some(path) = FILE.get() else { return };
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let text: String = rows.iter().map(tsv_row).collect();
    // A failed write loses a measurement, not the frame.
    let _ = file.write_all(text.as_bytes());
}
