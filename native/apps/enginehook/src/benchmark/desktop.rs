//! VINT, 2026-12-31. A supervised desktop flight keeps its preparation
//! channel until the result is written. Play and standalone runs retain
//! their usual handoff at the end of preparation.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

use crate::progress::{self, Snapshot, Stage};

static ENABLED: AtomicBool = AtomicBool::new(false);
static CURRENT: Mutex<Option<Snapshot>> = Mutex::new(None);

pub(crate) fn enable() {
    ENABLED.store(true, Relaxed);
}

pub(crate) fn begin_flight() -> bool {
    if !ENABLED.load(Relaxed) {
        return false;
    }
    publish(progress::FLIGHT, "Loading the city", 0, 0);
    enginehook_adapter::benchmark::observe(|change| {
        if progress::cancelled() {
            // No result and no Done. The supervisor distinguishes a
            // requested stop from an unexpected early exit.
            enginehook_hle::modules::lifecycle::end_run();
        }
        if let Some((name, done, total)) = change {
            publish(progress::FLIGHT, name, done, total);
        }
    });
    true
}

fn publish(stage: Stage, name: &str, done: u64, total: u64) {
    let at = Snapshot { stage, name: name.into(), done, total, step: 0, index: 0, count: 0, seconds: 0 };
    *CURRENT.lock().unwrap_or_else(PoisonError::into_inner) = Some(at);
}

pub(crate) fn snapshot() -> Option<Snapshot> {
    CURRENT.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub(crate) fn written(file: &Path) {
    if ENABLED.load(Relaxed) {
        // Pass the exact basename, never a private path or an older report.
        publish(progress::REPORT, file.file_name().and_then(|n| n.to_str()).unwrap_or_default(), 1, 1);
        progress::link::finish(true);
    }
}
