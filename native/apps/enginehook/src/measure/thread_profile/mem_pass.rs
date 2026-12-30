//! The address-space pass: private regions grouped and ranked into
//! `mem-regions.tsv`, written beside and renamed over. Each row carries the
//! bytes resident in the working set, and the engine's CPU heap arenas are
//! named, so their touched part is read off directly.

use std::path::Path;

use super::{regions_tsv, sys};

/// How many of the largest regions the file lists.
const TOP_REGIONS: usize = 20;

/// Walks the address space and writes `path`.
pub fn write(path: &Path) {
    let _kept = enginehook_telemetry::hitch::work("telemetry/region-pass", 0);
    let arenas = enginehook_adapter::cpu_heaps::arenas();
    let owners: Vec<(usize, &str)> =
        arenas.iter().filter(|(base, _)| *base != 0).map(|(base, _)| (*base, "cpu-heap-arena")).collect();
    let body = regions_tsv(&sys::private_regions(), TOP_REGIONS, &sys::resident_pages(), &owners);
    let staging = path.with_extension("tsv.part");
    if std::fs::write(&staging, body).is_ok() {
        let _ = std::fs::rename(&staging, path);
    }
}
