//! The measuring build's OS view of the GPU: [`crate::measure::gpu_load`] sampled
//! once a second on its own thread. A second without a figure leaves none.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use crate::measure::gpu_load::GpuLoad;

static STARTED: AtomicBool = AtomicBool::new(false);
static VALID: AtomicBool = AtomicBool::new(false);
/// Per mille: 3D, compute, copy.
static PERMILLE: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

/// Starts the sampling thread (once).
pub(super) fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("gpu-os-util".to_owned()).spawn(run);
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "gpu engine utilisation sampler not started");
    }
}

/// The newest sample (3D, compute, copy in %), when the last reading gave one.
pub(super) fn read() -> Option<[f64; 3]> {
    VALID.load(Ordering::Acquire).then(|| PERMILLE.each_ref().map(|p| f64::from(p.load(Ordering::Relaxed)) / 10.0))
}

fn run() {
    let mut load = match GpuLoad::open(None) {
        Ok(load) => load,
        Err(why) => {
            tracing::warn!(why, "gpu engine utilisation not read");
            return;
        }
    };
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let sum = load.read();
        for (p, v) in PERMILLE.iter().zip(sum.unwrap_or_default()) {
            p.store((v * 10.0).round().clamp(0.0, u32::MAX as f64) as u32, Ordering::Relaxed);
        }
        VALID.store(sum.is_some(), Ordering::Release);
    }
}
