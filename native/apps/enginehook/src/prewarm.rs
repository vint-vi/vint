//! `enginehook prewarm <exe>`: the boot's shader and pipeline work, and the
//! converted-asset cache of streamed textures, without the title, so the next
//! boot starts warm and play never compresses or stores anything.
//!
//! A game that starts unprepared runs it as its child ([`crate::prepare`]): no
//! process that plays walks the list.
//!
//! It runs the boot's own functions in the boot's order ([`crate::prepare`]),
//! in the foreground, and waits for each:
//!
//! 1. `title_settings::overlay::load` and `device::open_pipeline_device` (the
//!    title's device: adapter, requirements and pipeline facts), then the
//!    extra pre-create lists merged (`pipeline::merge_extra_lists`);
//! 2. `crate::pieces::ensure`: every archive zlib piece the title reads into
//!    CPU memory, inflated once into the `pieces` store;
//! 3. `crate::convert::ensure_textures`: every texture of every `.ttpf` store
//!    under the title's folder (the store walk), then every upgrade play
//!    missed (`assets/convert.list`), is read from the archives, decoded,
//!    detiled, GDeflate-compressed and stored per unit, on the worker pool with
//!    the conversion's threads; converted records leave the list and the stamp
//!    is written;
//! 4. `crate::precompile::ensure`: the shader stage (the boot's listing and
//!    stamp: the boot then skips it);
//! 5. `pipeline::walk_listed`: every listed pipeline compiled into the
//!    driver's own cache, its walk waited for to the end.
//!
//! The stages share the boot's progress view. Steps 2 and 3 each end with
//! their store's compaction pass when the manifest's dead bytes ask for it
//! (`convert::compact_stage`); the summary line reports the dead bytes left
//! and the bytes reclaimed.
//!
//! Nothing of the title runs: no image is loaded, no seam installed, no
//! window made. Every input is on disk: the containers in `shaders.rpf` and
//! the title image, the archives the texture list names, the texture list
//! (`assets/convert.list`) and the pre-create list (`p2/recipes.log`),
//! which holds each pipeline's root-signature blob, description and stage
//! keys as the title's creates recorded them. A pipeline no earlier run
//! created is not listed and is not pre-created here either.
//!
//! The driver keeps its own cache per process image: run the same
//! `enginehook.exe` the game runs for that cache to be the game's.
//!
//! `--pipelines-only` requires current archive and texture stamps, then skips
//! both conversions. It still merges lists, checks shaders, walks the full set
//! of eligible pipelines, flushes and reports the result.
//!
//! `--limit N` walks only the first `N` entries in walk order and
//! precompiles only the containers they read, under a stamp of its own and
//! without marking the walk finished: a test of the path, not a warm cache;
//! it converts no texture and no piece.
//!
//! `--fresh-driver-cache` first starts an empty driver shader cache under a
//! new name and deletes the old one's files and our marks of finished walks: every
//! listed pipeline compiles again (9 to 15 minutes). It is the only way to
//! drop the compiled code of pipelines no build asks for any more before the
//! next driver update does.
//!
//! When the driver's cache holds nearly only pipelines that nobody asks for any
//! more, the walk starts a new one by itself and makes nothing: the process ends as
//! [`NEW_DRIVER_CACHE`] and has to be started again.
//!
//! At its end it prints the entries of the driver's cache files
//! ([`pipeline::driver_files`]). A file past `pipeline::FULL_ENTRIES` costs
//! RAM, not speed, so it is only said; with `--fresh-driver-cache` it is the
//! failure `driver-cache-over-index`: everything is prepared and kept, but the
//! listed pipelines no longer fit.
//!
//! `--dry-run` runs step 3 only, without a device: every store and the list
//! are walked and keyed, the cache is asked and the counts printed; nothing
//! is read past the store headers, converted or stored. The cache is opened
//! as play opens it: an `assets` folder of another converter version is
//! cleared, as the next run would; one of the same version written under
//! another title image is adopted (kept, `dstorage::texture_store::stored::adopts`).

use std::cell::OnceCell;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

use anyhow::{Context, Result};
use enginehook_d3d12::pipeline::{self, PipelineWalk, PrecreateReport};

use crate::progress::{PIPELINES, Progress, Stage};

/// This process prepared everything but the pipelines and has to be started again:
/// the name of the driver's cache is given with the device. The launcher and a
/// starting game do so by themselves.
pub(crate) const NEW_DRIVER_CACHE: &str = "prewarm-driver-cache-new";

/// The command: from a console, or as the child of the launcher or of a
/// starting game (`for_game`), whose log and progress go where those of the
/// game do.
pub(crate) fn start(exe: &Path, limit: Option<usize>, dry_run: bool, fresh_driver_cache: bool, pipelines_only: bool, for_game: bool, channel: Option<&str>) -> Result<()> {
    use crate::{play, progress::link};
    // First: until then the launcher's pipes could reach another process.
    let connected = link::connect(channel);
    let config = enginehook_host::data_folder::open_for(Some(exe))?;
    let by_launcher = connected.inspect_err(|e| play::record_startup_error(&config, play::Log::Preparation, e))?;
    if by_launcher {
        play::open_log(&config, play::Log::Preparation, "preparation")?;
    }
    crate::init_logging();
    crate::say_data_folder(&config);
    if by_launcher {
        enginehook_seam::panic::install();
    }
    if let Some(dir) = exe.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        enginehook_host::privacy::game(dir);
    }
    let lock = if for_game { play::with_the_game } else { play::one_at_a_time };
    let done = play::check_build().and_then(|()| lock()).and_then(|()| run(exe, limit, dry_run, fresh_driver_cache, pipelines_only));
    if by_launcher && let Err(e) = &done {
        // Nobody sees the console's line: the launcher reads the log.
        enginehook_contract::sink::urgent(&format!("Error: {e:#}\n"));
    }
    done
}

fn run(exe: &Path, limit: Option<usize>, dry_run: bool, fresh_driver_cache: bool, pipelines_only: bool) -> Result<()> {
    let begun = Instant::now();
    // The launcher's child has no window of its own, and its workers are at low priority.
    enginehook_hle::runtime::stay_at_full_speed();
    let cfg = enginehook_host::Config::load()?;
    // First: the pool's size is a setting.
    enginehook_adapter::title_settings::overlay::load(&cfg.data_dir);
    // The title is closed: the shared worker pool takes the conversion's threads.
    let pool = enginehook_d3d12::workers::start_shared_offline()
        .map_err(|r| anyhow::anyhow!("prewarm: worker pool: {}", r.name()))?;
    let title = crate::precompile::Title::of(exe).with_context(|| format!("reading {}", exe.display()))?;
    crate::run::known_build(&title.image_hash)?;
    let cache = cfg.cache_subdir(enginehook_host::layout::CONVERTED)?;
    let title_dir = exe.parent().context("prewarm: the title's folder")?;
    // VINT, 2026-12-31. No converted textures on any Direct path.
    let mode = enginehook_settings::hub::settings().storage_mode;
    let direct = mode == enginehook_settings::model::StorageMode::Direct;
    if pipelines_only {
        crate::supervision::status::Stores::inspect(&cache, title_dir, &title.image_hash, mode)?.require_converted()?;
    }
    if dry_run {
        if direct {
            enginehook_adapter::dstorage::piece_store::direct::current_stamp(title_dir, &title.image_hash)
                .map_err(|r| anyhow::anyhow!("prewarm: direct catalog: {}", r.name()))?;
        } else {
            dry_run_textures(pool, &cache, &title.image_hash, title_dir)?;
        }
        println!("prewarm        dry run done in {:.1} s", begun.elapsed().as_secs_f64());
        return Ok(());
    }
    crate::progress::stop_if_asked();
    let open = enginehook_adapter::device::open_pipeline_device(Some(&cache), fresh_driver_cache);
    println!("prewarm        device on {} (vendor {:04x})", open.adapter().name, open.adapter().vendor);
    pipeline::merge_extra_lists(&cache, shipped_list(&title.image_hash).as_ref()).map_err(|e| anyhow::anyhow!("prewarm: extra pipeline lists: {e}"))?;

    let window = OnceCell::new();
    let convert_stores = !pipelines_only && limit.is_none();
    let mut compacted = Vec::new();
    let pieces = Instant::now();
    if convert_stores {
        let (_, c) = crate::pieces::ensure(&cache, title_dir, exe, &title.image_hash, &window)
            .map_err(|r| anyhow::anyhow!("prewarm: pieces: {}", r.name()))?;
        compacted.push(c);
    }
    let pieces = pieces.elapsed();
    let textures = Instant::now();
    if convert_stores && !direct {
        let (_, c) = crate::convert::ensure_textures(&cache, title_dir, &title.image_hash, &window, &open, Some(pool))
            .map_err(|r| anyhow::anyhow!("prewarm: textures: {}", r.name()))?;
        compacted.push(c);
    }
    let textures = textures.elapsed();

    let shaders = Instant::now();
    let only = limit.map(|n| (format!("prewarm --limit {n}"), pipeline::prewarm_stage_keys(&cache, Some(n))));
    if let Some((_, keys)) = &only {
        println!("prewarm        --limit {}: {} stage keys", limit.unwrap_or_default(), keys.len());
    }
    crate::precompile::ensure(&title, &cache, only.as_ref().map(|(prefix, keys)| (prefix.as_str(), keys)), &window)
        .map_err(|e| anyhow::anyhow!("prewarm: shaders: {e}"))?;
    let shaders = shaders.elapsed();

    let pipelines = Instant::now();
    let tier = |e| anyhow::anyhow!("prewarm: pipeline disk tier: {e}");
    let walk = pipeline::walk_listed(open.device(), &cache, limit, crate::precompile::left_out_now()).map_err(tier)?;
    let report = wait(walk, &window).map_err(tier)?;
    pipeline::flush_disk_cache().map_err(tier)?;
    let pipelines = pipelines.elapsed();
    if pipelines_only && report.is_none() {
        anyhow::bail!("The pipeline list could not be opened. Close other sessions and try again.");
    }
    if report.as_ref().is_some_and(|r| r.new_driver_cache) {
        anyhow::bail!("{NEW_DRIVER_CACHE}: nearly all pipelines are new, so the driver starts an empty cache with the next process; run the preparation again");
    }
    drop(window);
    crate::progress::stop_if_asked();
    crate::progress::link::finish(true);
    match &report {
        Some(r) => {
            println!(
                "prewarm        pipelines: {} listed, {} created (compiled, or from the driver's cache), {} the same as another, {} known to be in the driver's cache, {} left until a draw asks, {} skipped",
                r.listed,
                r.created,
                r.present,
                r.known,
                r.unasked,
                r.skipped
            );
            for (name, n) in &r.skipped_by {
                println!("prewarm          skipped {name}: {n}");
            }
        }
        None => println!("prewarm        pipelines: no walk (the list could not be opened)"),
    }
    // Dead bytes left in the stores after the pass, and bytes reclaimed.
    let gib = |b: u64| b as f64 / (1u64 << 30) as f64;
    let dead_left: u64 = compacted.iter().filter(|c| !c.ran).map(|c| c.dead).sum();
    let reclaimed: u64 = compacted.iter().map(|c| c.reclaimed).sum();
    println!(
        "prewarm        done in {:.1} s (pieces {:.1} s, textures {:.1} s, shaders {:.1} s, pipelines {:.1} s); stores: {:.2} GiB dead, {:.2} GiB reclaimed",
        begun.elapsed().as_secs_f64(),
        pieces.as_secs_f64(),
        textures.as_secs_f64(),
        shaders.as_secs_f64(),
        pipelines.as_secs_f64(),
        gib(dead_left),
        gib(reclaimed)
    );
    driver_cache(&cache, fresh_driver_cache)
}

/// The list of pipelines this release brings, for the title `image_hash`: beside
/// this program, like its DLLs.
pub(crate) fn shipped_list(image_hash: &str) -> Option<pipeline::ShippedList> {
    let program = std::env::current_exe().ok()?;
    pipeline::ShippedList::new(program.with_file_name(enginehook_host::layout::PIPELINE_LIST), image_hash)
}

/// Waits for the walk, always to its end: the player's Skip is the starting
/// game's, which then stops this process. Stopping it saves the list and
/// ends the process.
fn wait(walk: PipelineWalk, window: &OnceCell<Progress>) -> enginehook_d3d12::Result<Option<PrecreateReport>> {
    let window = window.get_or_init(Progress::open);
    window.stage(Stage { skip: false, ..PIPELINES }, 3);
    let last = Mutex::new(Instant::now());
    walk.wait(&|done, total| {
        window.progress("Pipelines used so far", 0, 1, done, total);
        if let Ok(mut l) = last.lock()
            && l.elapsed().as_secs() >= 1
        {
            *l = Instant::now();
            println!("pipelines        {done} / {total}");
        }
        if window.cancel_flag().load(Relaxed) {
            closed();
        }
    })
}

/// The player stopped the preparation during the walk: what is compiled is saved and the
/// process ends. Its walk threads sit in driver compiles, so the process is
/// terminated without running the DLLs' detach under them.
fn closed() -> ! {
    use std::io::Write;
    if let Err(error) = pipeline::flush_disk_cache() {
        told!("pipelines      list not saved: {error}");
    }
    told!("pipelines      cancelled (stopped); the next launch resumes where it left off");
    let _ = std::io::stdout().flush();
    // SAFETY: ends this process; nothing runs after it.
    unsafe { windows_sys::Win32::System::Threading::TerminateProcess(windows_sys::Win32::System::Threading::GetCurrentProcess(), 0) };
    std::process::abort()
}

/// Prints what the driver's cache files hold. The driver still has them open
/// here: when it lets nobody else read them, that is said, not guessed.
fn driver_cache(cache: &Path, fresh: bool) -> Result<()> {
    let files = match pipeline::driver_files(cache, &std::sync::atomic::AtomicBool::new(false)) {
        Ok(files) => files,
        Err(refusal) => {
            println!("prewarm        driver cache: entries not counted ({})", refusal.name());
            return Ok(());
        }
    };
    let (lines, over) = said(&files);
    lines.iter().for_each(|line| println!("prewarm        driver cache: {line}"));
    if over && fresh {
        anyhow::bail!("prewarm: {}: everything is prepared, but {}", pipeline::DRIVER_CACHE_OVER.name(), lines.join("; "));
    }
    Ok(())
}

/// A line for each file, and whether one is over the limit.
fn said(files: &[pipeline::DriverFile]) -> (Vec<String>, bool) {
    let line = |file: &pipeline::DriverFile| {
        let passed = if file.over() { ", limit passed: the driver takes more RAM" } else { "" };
        format!("{} holds {} entries of {}{passed}", file.name, file.entries, pipeline::FULL_ENTRIES)
    };
    (files.iter().map(line).collect(), files.iter().any(pipeline::DriverFile::over))
}

/// The dry run of step 3: every store and play's list keyed, the cache
/// asked, nothing converted or stored.
fn dry_run_textures(pool: &enginehook_d3d12::workers::Pool, cache: &Path, image_hash: &str, title_dir: &Path) -> Result<()> {
    use enginehook_adapter::dstorage::texture_store::prewarm;
    let exe = std::env::current_exe().context("prewarm: the product's own path")?;
    let dll_dir = exe.parent().context("prewarm: the product's directory")?;
    println!("prewarm        textures on {} threads (dry run)", pool.workers() + 1);
    let progress = |source: &str, _: usize, _: usize, done: u64, total: u64| println!("prewarm          {source}: {done} / {total}");
    let never = std::sync::atomic::AtomicBool::new(false);
    let r = prewarm::prewarm(None, pool, cache, image_hash, title_dir, dll_dir, &[], &never, &progress)
        .map_err(|r| anyhow::anyhow!("prewarm: textures: {}", r.name()))?;
    crate::convert::print_report(&r, false);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_past_the_limit_is_said() {
        let file = |entries| pipeline::DriverFile { name: "a.parc".into(), entries };
        let (lines, over) = said(&[file(131_072), file(131_073)]);
        assert!(over && lines.len() == 2);
        assert_eq!(lines[0], "a.parc holds 131072 entries of 131072");
        assert!(lines[1].ends_with("limit passed: the driver takes more RAM"));
        assert!(!said(&[file(131_072)]).1 && !said(&[]).1);
    }
}
