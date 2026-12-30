//! The boot's texture conversion before play, one of the stages of
//! [`crate::prepare`], when its stamp does not match. The title does not
//! start before it ends; play has no other producer for what it converts.
//! `enginehook prewarm` runs the same stage.
//!
//! It is the prewarm's conversion
//! ([`enginehook_adapter::dstorage::texture_store::prewarm`]): the store walk, then
//! play's list, detiled per unit on the title's device and
//! GDeflate-compressed. At boot it runs on a pool of its own with the
//! conversion's threads (the title is not running yet; the pool ends with the stage).
//! Incremental: stores an earlier stamp lists unchanged are not walked, and a
//! stored unit is never rebuilt.
//!
//! After each conversion stage (and on a boot whose stamp matches, when the
//! store's manifest header asks for it) the store's compaction pass runs in
//! the same view ([`compact_stage`]): the dead bytes of superseded entries
//! are reclaimed, never during play.

use std::cell::OnceCell;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use enginehook_adapter::dstorage::piece_store::convert::{COMPACT_CANCELLED, Compacted, DISK_FULL, Evicted};

use enginehook_adapter::dstorage::texture_store::prewarm::{self, Report, Section};
use enginehook_adapter::dstorage::texture_store::stamp;
use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::device::DeviceOpen;
use enginehook_d3d12::workers::Pool;
use enginehook_host::conversion_threads;

use crate::progress::{COMPACT, Progress, TEXTURES};

/// The seam a refusal of the texture stage stops under.
pub(crate) const TEXTURE_SEAM: &str = "content/stored-gpu";
/// The product's directory (where `dstorage.dll` sits) is unknown.
const NO_DLL_DIR: Refusal = Refusal::new("stored-texture-no-dll-dir");
/// A `.ttpf` store changed while it was converted.
const CHANGED: Refusal = Refusal::new("stored-texture-stores-changed");

/// The compaction pass of one store after its stage (`index`: the stage's
/// step), in the boot's view: progress in MiB moved, a stop cancels it (the
/// store stays valid; the next launch retries).
/// Prints the store's dead and reclaimed bytes. `run(cancel, progress)` is
/// the store's pass. Compaction is maintenance, not a seam: a pass skipped
/// for want of disk space or failed is printed and the store (still valid)
/// is used as it is; it never stops the boot.
pub(crate) fn compact_stage(
    label: &str,
    index: usize,
    window: &OnceCell<Progress>,
    run: impl FnOnce(&AtomicBool, &(dyn Fn(u64, u64) + Sync)) -> Result<Compacted, Refusal>,
) -> Compacted {
    let begun = Instant::now();
    let window = window.get_or_init(Progress::open);
    window.stage(COMPACT, index);
    let last = Mutex::new(Instant::now());
    let progress = |done: u64, total: u64| {
        window.progress(label, 0, 1, done >> 20, total >> 20);
        if let Ok(mut l) = last.try_lock()
            && (done >= total || l.elapsed().as_secs() >= 1)
        {
            *l = Instant::now();
            println!("{label:<15}  compacting: {} / {} MiB", done >> 20, total >> 20);
        }
    };
    let r = match run(window.cancel_flag(), &progress) {
        Err(c) if c == COMPACT_CANCELLED => {
            told!("{label:<15}compaction cancelled (stopped); the store is valid and the next launch retries");
            std::process::exit(0);
        }
        Err(r) => {
            told!("{label:<15}compaction failed ({}); the store is valid and stays in use, the next launch retries", r.name());
            return Compacted::default();
        }
        Ok(r) => r,
    };
    let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
    if let Some((needed, available)) = r.no_room {
        told!(
            "{label:<15}compaction skipped: needs {:.2} GiB free, {:.2} GiB available; {:.2} GiB no longer used stay on the disk until there is room",
            gib(needed),
            gib(available),
            gib(r.dead)
        );
    } else if r.ran {
        told!("{label:<15}compacted: {:.2} GiB dead of {:.2} GiB, {:.2} GiB moved, {:.2} GiB reclaimed, {} entries kept, {:.1} s", gib(r.dead), gib(r.data_len), gib(r.moved), gib(r.reclaimed), r.entries, begun.elapsed().as_secs_f64());
    } else {
        told!("{label:<15}{:.2} GiB dead of {:.2} GiB, nothing to reclaim", gib(r.dead), gib(r.data_len));
    }
    r
}

/// Starts the line of a conversion that found no room; the launcher shows it
/// ([`crate::launcher`], the last error).
pub(crate) const NO_ROOM: &str = "Not enough disk space:";

/// Says that a conversion has no room: `needed` bytes free on the cache's
/// drive when it is known, and the `free` ones. Its caller stops.
pub(crate) fn no_room(label: &str, needed: Option<u64>, free: Option<u64>) {
    told!("{label:<15}{}", no_room_text(needed, free));
}

fn no_room_text(needed: Option<u64>, free: Option<u64>) -> String {
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    let free = free.map_or_else(|| "an unknown amount of".to_owned(), |b| format!("{:.1} GB", gb(b)));
    match needed {
        Some(needed) => format!("{NO_ROOM} converting the game's files needs about {:.1} GB free on the cache's drive, which has {free} free. Nothing was changed.", gb(needed)),
        None => format!("{NO_ROOM} the cache's drive has {free} free. What is converted is kept: free some space and start again."),
    }
}

/// [`no_room`] when a conversion stopped at a full disk (`refusal`).
pub(crate) fn tell_disk_full(label: &str, refusal: Refusal, cache: &Path) {
    if refusal == DISK_FULL {
        no_room(label, None, enginehook_cache::free_space(cache).ok());
    }
}

/// What a finished conversion removed of older converter versions' stores.
/// Maintenance, as the compaction: a failure is reported and the next
/// finished conversion tries again.
pub(crate) fn print_evicted(label: &str, evicted: Result<Evicted, Refusal>) {
    match evicted {
        Ok(gone) if gone.generations > 0 => {
            told!("{label:<15}{} older stores removed, {:.2} GiB", gone.generations, gone.bytes as f64 / (1u64 << 30) as f64);
        }
        Ok(_) => {}
        Err(refusal) => told!("{label:<15}older stores not removed ({})", refusal.name()),
    }
}

/// The texture stage: converts what is missing (or nothing, when the stamp
/// matches), writes the stamp, compacts the store when its dead bytes ask
/// for it, and returns the stamp and the compaction. `open` is the title's
/// device; `pool` the prewarm's, `None` (the boot) starts one of its own.
pub(crate) fn ensure_textures(cache: &Path, title_dir: &Path, image_hash: &str, window: &OnceCell<Progress>, open: &DeviceOpen, pool: Option<&Pool>) -> Result<(String, Compacted), Refusal> {
    let stamp = stamp::current_stamp(title_dir, image_hash);
    // Before the stamp is looked for: it is in the adopted folder.
    enginehook_adapter::dstorage::texture_store::stored::adopt_earlier(cache)?;
    // The window cell (the name `window` is the open window below).
    let cell = window;
    let compact = |window: &OnceCell<Progress>| -> Result<Compacted, Refusal> {
        if !stamp::compaction_wanted(cache) {
            return Ok(Compacted::default());
        }
        Ok(compact_stage("textures", 1, window, |cancel, progress| stamp::compact(cache, cancel, progress)))
    };
    if stamp::finished(cache, &stamp) {
        told!("textures       converted for these stores");
        return Ok((stamp, compact(cell)?));
    }
    let begun = Instant::now();
    let dll_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).ok_or(NO_DLL_DIR)?;
    let unchanged = stamp::previous(cache, image_hash);
    let readers = enginehook_settings::hub::settings().texture_readers;
    told!("textures       at most {readers} independent reader(s) per store");
    let window = window.get_or_init(Progress::open);
    window.stage(TEXTURES, 1);
    let last = Mutex::new((String::new(), Instant::now()));
    let progress = |source: &str, index: usize, count: usize, done: u64, total: u64| {
        window.progress(source, index, count, done, total);
        // The stdout line: at a source's start and end, else once a second.
        if let Ok(mut l) = last.try_lock()
            && (l.0 != source || done >= total || l.1.elapsed().as_secs() >= 1)
        {
            *l = (source.to_owned(), Instant::now());
            println!("textures         {source}: {done} / {total}");
        }
    };
    let result = match pool {
        Some(pool) => {
            told!("textures       checking the streamed textures and converting what is missing on {} threads", pool.workers() + 1);
            prewarm::prewarm(Some(open.device()), pool, cache, image_hash, title_dir, &dll_dir, &unchanged, window.cancel_flag(), &progress)
        }
        None => {
            // This thread helps: it is one of the conversion's threads.
            let helpers = conversion_threads::now(conversion_threads::Phase::Own) - 1;
            let pool = Pool::start(helpers, helpers, "enginehook-convert")?;
            told!("textures       checking the streamed textures and converting what is missing on {} threads (once; later boots skip this)", helpers + 1);
            let r = prewarm::prewarm(Some(open.device()), &pool, cache, image_hash, title_dir, &dll_dir, &unchanged, window.cancel_flag(), &progress);
            pool.shutdown();
            r
        }
    };
    let report = match result.inspect_err(|r| tell_disk_full("textures", *r, cache)) {
        Err(c) if c == prewarm::CANCELLED => {
            told!("textures       conversion cancelled (stopped); the next launch resumes where it left off");
            std::process::exit(0);
        }
        other => other?,
    };
    print_report(&report, true);
    let reads = report.walk.source_reads + report.list.source_reads;
    let bytes = report.walk.source_bytes + report.list.source_bytes;
    let seconds = begun.elapsed().as_secs_f64();
    told!("textures       {reads} source requests, {} MiB at {:.1} MiB/s across conversion", bytes >> 20, bytes as f64 / 1048576.0 / seconds.max(0.001));
    told!("textures       done in {seconds:.1} s");
    if stamp::current_stamp(title_dir, image_hash) != stamp {
        return Err(CHANGED);
    }
    stamp::write(cache, &stamp)?;
    print_evicted("textures", stamp::evict_older(cache));
    Ok((stamp, compact(cell)?))
}

/// The texture conversion's counts (`converted`: false for a dry run).
pub(crate) fn print_report(r: &Report, converted: bool) {
    told!("textures       {} stores walked ({} unchanged, not walked), {} pages", r.stores, r.unchanged, r.pages);
    let verb = if converted { "converted" } else { "to convert" };
    let show = |what: &str, s: &Section| {
        told!(
            "textures       {what}: {} records, {} units (at most {} per record), {} {verb} ({} MiB -> {} MiB), {} already stored, {} unkeyed, {} refused",
            s.records,
            s.units,
            s.max_units,
            s.converted,
            s.raw_bytes >> 20,
            s.stored_bytes >> 20,
            s.already,
            s.unkeyed,
            s.refused.values().sum::<usize>()
        );
        for (name, n) in &s.refused {
            told!("textures         refused {name}: {n} (play stops by name if it reaches one)");
        }
    };
    show("store walk", &r.walk);
    show("play's list", &r.list);
    told!("textures       list: {} dropped, {} left listed", r.dropped, r.kept);
}
