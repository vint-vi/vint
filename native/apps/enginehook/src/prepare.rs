//! What the boot prepares before the title starts, with one progress view
//! ([`crate::progress`], shown from the start):
//!
//! First it asks, before any device is made, whether the pipelines are prepared
//! for this build, driver and card. If not, a child does all of the work below
//! and ends ([`child`]); then this process finds it done. Otherwise, or after
//! it:
//!
//! 1. the title's device (no step of the view): the shaders are keyed by
//!    the facts it reports, the textures are laid out by it, the pipelines
//!    are made on it, and the title's own create takes it
//!    (`device::hand_over`). A first start chooses its display settings on it
//!    (`title_settings::overlay::first_start`);
//! 2. the archive pieces ([`crate::pieces`]);
//! 3. the textures ([`crate::convert`]);
//! 4. the shaders ([`crate::precompile`]);
//! 5. the list of pipelines, opened for the title's creates. None of the listed
//!    ones is made here: that is the child's work, which leaves them in the
//!    driver's own cache for the title's creates.
//!
//! Stages 2 to 4 are mandatory: the title starts when they are complete. The
//! player may skip the pipelines: that ends the child, and the next launch goes
//! on with them. Stopping ends the process and the next launch continues from
//! what is stored. `enginehook prewarm` runs the same functions in the same
//! order.

mod child;

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

use enginehook_adapter::device;
use enginehook_adapter::dstorage::texture_store::stamp;
use enginehook_adapter::title_settings::overlay;
use enginehook_contract::boot_step;
use enginehook_contract::refusal::{Value, stop, stop_with};
use enginehook_d3d12::pipeline;

use self::child::{Asked, End};
use crate::launcher::session::{Kind, Session};
use crate::precompile::{Title, left_out_now};
use crate::progress::{PIPELINES, Progress, STEPS, Snapshot, Stage};

/// The seam of the preparation's child.
const CHILD_SEAM: &str = "prepare/child";

/// Every stage, then what play needs of them: the pieces store open, the
/// texture stamp recorded, the device handed over. Stops by name. `logs`: the
/// folder of the runs' logs.
pub(crate) fn boot(logs: PathBuf, cache: &Path, title_dir: &Path, exe: &Path, image_hash: &str, flight: bool) {
    crate::progress::stop_if_asked();
    // Shown from the start: the driver may take most of a minute to open.
    let window = OnceCell::new();
    let progress = window.get_or_init(|| Progress::boot(flight));
    in_child(progress, &logs, cache, exe, image_hash);
    progress.waiting(crate::launcher::splash::DRIVER);
    let open = device::open_pipeline_device(Some(cache), false);
    crate::progress::stop_if_asked();
    // Without a settings file the display settings wait for the card's answer.
    progress.waiting("Checking display settings");
    overlay::first_start(&open).unwrap_or_else(|r| stop("settings/first-start", r));
    overlay::saved_model(&open).unwrap_or_else(|r| stop("settings/fsr4-model", r));
    overlay::card_limits(&open);
    progress.waiting("Checking game archives");
    let (pieces, _) = crate::pieces::ensure(cache, title_dir, exe, image_hash, &window).unwrap_or_else(|r| stop(crate::pieces::SEAM, r));
    // VINT, 2026-12-31. Direct has no converted texture store or texture stamp.
    let direct = enginehook_settings::hub::settings().storage_mode == enginehook_settings::model::StorageMode::Direct;
    let textures = (!direct).then(|| {
        progress.waiting("Checking textures");
        crate::convert::ensure_textures(cache, title_dir, image_hash, &window, &open, None)
            .unwrap_or_else(|r| stop(crate::convert::TEXTURE_SEAM, r)).0
    });
    let title = Title::with_hash(title_dir, exe, image_hash.to_owned());
    progress.waiting("Checking shaders");
    crate::precompile::ensure(&title, cache, None, &window).unwrap_or_else(|e| e.stop_at(crate::precompile::SEAM));
    stores_told(direct);
    progress.waiting("Loading pipeline cache");
    pipeline::install_disk_cache(open.device(), cache).unwrap_or_else(|e| e.stop_at(device::SEAM));
    progress.waiting("Starting game");
    crate::progress::stop_if_asked();
    // VINT, 2026-12-30. Choose the storage queue once, before handing over the device.
    use enginehook_adapter::dstorage::piece_store;
    if direct {
        piece_store::direct::install(cache, title_dir, &pieces).unwrap_or_else(|r| stop(crate::pieces::SEAM, r));
        enginehook_d3d12::storage::enable_direct();
    } else if let Err(r) = piece_store::pieces::install(cache, &pieces) {
        stop(crate::pieces::SEAM, r);
    }
    if let Some(textures) = textures && let Err(r) = stamp::set_expected(textures) {
        stop(crate::convert::TEXTURE_SEAM, r);
    }
    device::hand_over(open);
    drop(window);
    if !crate::benchmark::desktop::begin_flight() {
        crate::progress::link::finish(false);
    }
}

/// Prepares in a child when the pipelines are not prepared for this build,
/// driver and card ([`pipeline::Preparation`]: asked before any device is
/// made). The device is opened only after it has ended, so one process at a
/// time writes the driver's cache.
fn in_child(progress: &Progress, logs: &Path, cache: &Path, exe: &Path, image_hash: &str) {
    let preparation = device::preparation(cache);
    let shipped = crate::prewarm::shipped_list(image_hash);
    let missing = || {
        let why = preparation.unprepared(left_out_now()).unwrap_or_else(|e| e.stop_at(device::SEAM));
        why.or_else(|| shipped.as_ref().is_some_and(|list| list.waits(cache)).then_some(pipeline::Unprepared::NewList))
    };
    let Some(why) = missing() else {
        told!("pipelines      prepared");
        return;
    };
    told!("pipelines      prepared first, in a process of its own: {}", why.text());
    let begun = Instant::now();
    // Progress for the watchdog, before the child says its first word.
    progress.waiting(crate::launcher::splash::DRIVER);
    boot_step::begin("Preparation");
    let program = std::env::current_exe();
    let start = || {
        let mut command = crate::launcher::child::for_the_game(program.as_deref().map_err(|e| std::io::Error::from(e.kind()))?, exe);
        Session::start(&mut command, &[], Kind::Prepare, logs.to_path_buf(), || {})
    };
    let mut relay = Relay::default();
    let ended = child::run(&preparation, &child::LIMITS, start, |session| {
        if let Some(at) = session.at() {
            relay.show(progress, &at);
        }
        if progress.cancel_flag().load(Relaxed) {
            Asked::Stop
        } else if progress.skip_flag().load(Relaxed) {
            Asked::Skip
        } else {
            Asked::Nothing
        }
    });
    pipeline::reread_driver_cache(cache).unwrap_or_else(|e| e.stop_at(device::SEAM));
    match ended {
        Ok(End::Left(Asked::Skip)) => told!("pipelines      skipped: the title's creates compile what they ask for, the next launch goes on"),
        // The stop itself is the caller's next line.
        Ok(End::Left(_)) => {}
        Ok(End::Prepared) => match missing() {
            None => told!("pipelines      prepared in {} s", begun.elapsed().as_secs()),
            // Not asked again: a first start has nothing to prepare yet.
            Some(still) => told!("pipelines      the preparation ended in {} s and leaves: {}", begun.elapsed().as_secs(), still.text()),
        },
        Err(broken) if missing().is_none() => {
            tracing::warn!(refusal = broken.refusal.name(), cause = %broken.cause, "preparation: the child failed after everything was prepared");
        }
        Err(broken) => {
            if broken.cause.starts_with(crate::convert::NO_ROOM) {
                // The launcher shows this line as it is.
                told!("{}", broken.cause);
                stop(CHILD_SEAM, broken.refusal);
            }
            stop_with(CHILD_SEAM, broken.refusal, &[("cause", Value::Show(&broken.cause))]);
        }
    }
    crate::progress::stop_if_asked();
}

/// What the child shows, in this process's own view.
#[derive(Default)]
struct Relay {
    stage: Option<&'static str>,
    shown: Option<(Instant, u64)>,
}

impl Relay {
    fn show(&mut self, progress: &Progress, at: &Snapshot) {
        // The child itself has nothing to skip to; the game has.
        let skip = at.stage.id == PIPELINES.id;
        if self.stage != Some(at.stage.id) {
            progress.stage(Stage { skip, ..at.stage }, at.step.min(STEPS.len() - 1));
            (self.stage, self.shown) = (Some(at.stage.id), None);
        }
        progress.progress(&at.name, at.index, at.count, at.done, at.total);
        if self.shown.is_none_or(|(when, done)| done != at.done && when.elapsed().as_secs() >= 1) {
            println!("{:<16} {}: {} / {}", at.stage.name, at.name, at.done, at.total);
            self.shown = Some((Instant::now(), at.done));
        }
    }
}

/// The versions of what is converted before play, for the log and for every
/// stop report.
fn stores_told(direct: bool) {
    use enginehook_adapter::dstorage::piece_store::pieces;
    let stores = if direct {
        format!("direct shaders:{}", pipeline::shaders_version())
    } else {
        format!("textures:{} pieces:{} in {} shaders:{}", stamp::version(), pieces::CONVERTER_VERSION, pieces::STORE_VERSION, pipeline::shaders_version())
    };
    tracing::info!(%stores, "conversion: every store is complete");
    enginehook_contract::sink::add_start_fact("stores", format!("({stores})"));
}
