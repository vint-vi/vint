//! Names the counters whose per-frame share goes into `frame-cpu.tsv`
//! (`enginehook_telemetry::frame_cpu`, the measuring build only) and starts its
//! writer beside `frame-times.tsv`.

use std::path::Path;

use enginehook_telemetry::Counter;

/// Column name and counter. `create` and `upload` are whole calls into the
/// resource book, on any thread; `execute`, `signal` and `fence_block` are the
/// queue's own calls; `rehydrate` and `accel_build` record acceleration work;
/// `rec_lists` and `batch` are the title's render phase (`record_phases`).
fn watched() -> Vec<(&'static str, &'static Counter)> {
    use enginehook_adapter::xdxr::{BUILD_TIME, REHYDRATE_TIME};
    use enginehook_d3d12::fence::FENCE_CPU_BLOCK_TIME;
    use enginehook_d3d12::queue::{EXECUTE_TIME, SIGNAL_TIME};
    let book = |what: &str| {
        let counters = enginehook_core::resources::BOOK_COUNTERS;
        counters.iter().copied().find(|c| c.name().strip_prefix("book/") == Some(what))
    };
    let mut out = Vec::new();
    out.extend(book("create").map(|c| ("create", c)));
    out.extend(book("upload").map(|c| ("upload", c)));
    out.extend([
        ("rehydrate", &REHYDRATE_TIME),
        ("accel_build", &BUILD_TIME),
        ("execute", &EXECUTE_TIME),
        ("signal", &SIGNAL_TIME),
        ("fence_block", &FENCE_CPU_BLOCK_TIME),
    ]);
    // The title's render phase: every list's recording and the batch.
    #[cfg(windows)]
    out.extend([("rec_lists", &enginehook_adapter::record_phases::LIST), ("batch", &enginehook_adapter::record_phases::BATCH)]);
    out
}

/// Starts the writer into `dir/frame-cpu.tsv`.
pub fn start(dir: &Path) {
    if let Err(error) = enginehook_telemetry::frame_cpu::start(&dir.join("frame-cpu.tsv"), &watched()) {
        eprintln!("telemetry: frame-cpu.tsv not created: {error}");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_watched_counter_is_found_once() {
        let watched = super::watched();
        let names: std::collections::HashSet<&str> = watched.iter().map(|(name, _)| *name).collect();
        assert_eq!(names.len(), if cfg!(windows) { 9 } else { 7 });
        assert!(watched.len() <= enginehook_telemetry::frame_cpu::WATCHED);
    }
}
