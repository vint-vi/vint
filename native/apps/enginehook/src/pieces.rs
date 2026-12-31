//! The archive piece conversion before play: every zlib piece the title reads into CPU
//! memory is converted once or recorded for source reads, and every class-B
//! piece once into a GDeflate entry that DirectStorage loads into VRAM
//! (`dstorage::piece_store::convert`), and play reads it from there. The boot runs
//! the step in the foreground, with progress, when the stamp does not name
//! this image and these archives; the title does not start before it ends
//! ([`crate::prepare`]). `enginehook prewarm` runs the same step.

use std::cell::OnceCell;
use std::path::Path;
use std::time::Instant;

use enginehook_adapter::dstorage::piece_store::direct;
use enginehook_settings::model::StorageMode;
use enginehook_adapter::dstorage::piece_store::convert::{self, Compacted};
use enginehook_contract::refusal::Refusal;
use enginehook_host::conversion_threads;

use crate::progress::{CHECK, PIECES, Progress};

/// The seam a refusal of this step stops under.
pub(crate) const SEAM: &str = "content/stored-reencoded-reads";
const IMAGE_READ: Refusal = Refusal::new("stored-pieces-image-read");
const CHANGED: Refusal = Refusal::new("stored-pieces-archives-changed");
/// The product's directory (where `dstorage.dll` sits) is unknown.
const NO_DLL_DIR: Refusal = Refusal::new("stored-pieces-no-dll-dir");

/// The console's line for an archive; without a total it is being checked.
fn line(archive: &str, index: usize, count: usize, done: u64, total: u64) -> String {
    let at = index + 1;
    if total == 0 { format!("pieces           checking {archive} ({at}/{count})") } else { format!("pieces           {archive} ({at}/{count}): {done} / {total}") }
}

/// Converts what is missing (or nothing, when the stamp matches), compacts
/// the store when its dead bytes ask for it (superseded entries,
/// [`crate::convert::compact_stage`]) and returns the stamp play checks at
/// install and the compaction. `window` is the boot's progress view,
/// opened here on first need.
pub(crate) fn ensure(cache: &Path, title_dir: &Path, exe: &Path, image_hash: &str, window: &OnceCell<Progress>) -> Result<(String, Compacted), Refusal> {
    // Play and prewarm load the same persisted settings before calling ensure.
    // VINT, 2026-12-30. Direct neither opens nor compacts the legacy stores.
    let mode = enginehook_settings::hub::settings().storage_mode;
    if mode == StorageMode::Direct {
        let start = Instant::now();
        let stamp = direct::current_stamp(title_dir, image_hash)?;
        if direct::finished(cache, &stamp) {
            told!("direct         archive identities and acceleration structures verified");
            return Ok((stamp, Compacted::default()));
        }
        let image = std::fs::read(exe).map_err(|_| IMAGE_READ)?;
        let window = window.get_or_init(Progress::open);
        window.stage(CHECK, 0);
        let threads = conversion_threads::now(conversion_threads::Phase::Own);
        let progress = |archive: &str, index, count, done, total| window.progress(archive, index, count, done, total);
        let result = direct::prepare(cache, title_dir, &image, image_hash, threads, window.cancel_flag(), &progress);
        if matches!(result, Err(r) if r == convert::CANCELLED) {
            told!("direct         preparation cancelled, completed archives are kept");
            std::process::exit(0);
        }
        let prepared = result?;
        if prepared != stamp || !direct::finished(cache, &stamp) {
            return Err(CHANGED);
        }
        told!("direct         prepared archive index and acceleration structures in {:.1} s", start.elapsed().as_secs_f64());
        return Ok((stamp, Compacted::default()));
    }
    let selective = mode == StorageMode::Selective;
    let stamp = convert::current_stamp_for(title_dir, image_hash, selective)?;
    // The window cell (the name `window` is the open window below).
    let cell = window;
    let compact = |window: &OnceCell<Progress>| -> Result<Compacted, Refusal> {
        if !convert::compaction_wanted(cache) {
            return Ok(Compacted::default());
        }
        Ok(crate::convert::compact_stage("pieces", 0, window, |cancel, progress| convert::compact(cache, cancel, progress)))
    };
    if convert::finished(cache, &stamp) {
        told!("pieces         converted for these archives");
        return Ok((stamp, compact(cell)?));
    }
    let begun = Instant::now();
    let image = std::fs::read(exe).map_err(|_| IMAGE_READ)?;
    let dll_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).ok_or(NO_DLL_DIR)?;
    told!("pieces         checking what there is to convert in the archives (once; later boots skip this)");
    let window = window.get_or_init(Progress::open);
    window.stage(CHECK, 0);
    let last = std::sync::Mutex::new((String::new(), Instant::now()));
    let progress = |archive: &str, index: usize, count: usize, done: u64, total: u64| {
        window.progress(archive, index, count, done, total);
        // The stdout line: at an archive's start and end, else once a second.
        if let Ok(mut l) = last.try_lock()
            && (l.0 != archive || done >= total || l.1.elapsed().as_secs() >= 1)
        {
            *l = (archive.to_owned(), Instant::now());
            println!("{}", line(archive, index, count, done, total));
        }
    };
    let cancel = window.cancel_flag();
    let result = convert::look_for(cache, title_dir, &image, image_hash, selective, cancel, &progress).and_then(|work| {
        if let Some((needed, free)) = work.short_of_room() {
            crate::convert::no_room("pieces", Some(needed), Some(free));
            return Err(convert::DISK_FULL);
        }
        // With nothing to convert only the store is closed: no conversion is shown.
        let threads = if work.is_done() {
            told!("pieces         checked: everything is converted already");
            1
        } else {
            let threads = conversion_threads::now(conversion_threads::Phase::Own);
            told!("pieces         converting archive pieces on {threads} threads");
            window.stage(PIECES, 0);
            threads
        };
        convert::convert(work, &dll_dir, threads, cancel, &progress).inspect_err(|r| crate::convert::tell_disk_full("pieces", *r, cache))
    });
    let r = match result {
        Err(c) if c == convert::CANCELLED => {
            told!("pieces         conversion cancelled (stopped); the next launch resumes where it left off");
            std::process::exit(0);
        }
        other => other?,
    };

    if selective {
        told!("pieces         selective: {} new CPU pieces ({} MiB decoded) will read from original archives", r.source, r.source_bytes >> 20);
    }
    told!(
        "pieces         {} archives ({} unchanged), {} nested, {} CPU pieces ({} of them CPU-store class B, {} already stored, {} superseded), {} raw + {} LZ4 written ({} MiB -> {} MiB), {} GPU pieces ({} already stored, {} unported) GDeflate ({} MiB -> {} MiB), {} packed BVHs in {} resources ({} archives already stored, {} old entries taken out), {:.1} s",
        r.archives,
        r.unchanged,
        r.census.archives,
        r.cpu_pieces,
        r.cpu_store_b,
        r.already,
        r.superseded,
        r.raw,
        r.lz4,
        r.raw_bytes >> 20,
        r.stored_bytes >> 20,
        r.gpu_pieces,
        r.gpu_already,
        r.gpu_unported,
        r.gpu_raw_bytes >> 20,
        r.gpu_stored_bytes >> 20,
        r.facts_structures,
        r.facts_resources,
        r.facts_kept,
        r.facts_dropped,
        begun.elapsed().as_secs_f64()
    );
    if !convert::stamp_matches(cache, &stamp) || convert::current_stamp_for(title_dir, image_hash, selective)? != stamp {
        return Err(CHANGED);
    }
    crate::convert::print_evicted("pieces", convert::evict_older(cache));
    Ok((stamp, compact(cell)?))
}
