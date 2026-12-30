//! The boot's shader stage (`enginehook_d3d12::pipeline::precompile_stages`).
//!
//! The title's shader containers are the SGD5 records of `shaders.rpf` and
//! the raw `DXBC` containers of the title image. The stage lists them and
//! hands them to the precompile's workers, which translate each into the
//! pipeline stage store the PSO creates read. It runs in the first window
//! ([`crate::prepare`]) and the title starts when it is complete: at load the
//! title waits for thousands of creates, and one whose stage is missing
//! translates it itself behind a black screen. Stopping it keeps what is translated;
//! the next launch continues.
//!
//! After it, the programs of the screen effects the settings leave out are
//! prepared without them (`pipeline::leave_out_effects`): the only place that
//! hands those settings to the translator, for the boot, `enginehook prewarm`
//! and `enginehook precompile` alike.
//!
//! The stamp is the title image hash plus each source's size and write time:
//! once a complete run is recorded under it (and the translator build is the
//! same, see the store's manifest), later boots skip the listing entirely.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, UNIX_EPOCH};

use enginehook_d3d12::{Error, Result};
use enginehook_d3d12::pipeline::{self, Pass, Watch};
use enginehook_settings::effects::{Effect, Effects};

mod mapped;

use mapped::Mapped;

use crate::progress::{Progress, SHADERS};

/// The seam a refusal of the shader stage stops under.
pub(crate) const SEAM: &str = "create/shaders";

/// `enginehook precompile <exe>`: the boot's shader stage alone, without the
/// title (the stamp, store and translator are the boot's, so a later boot
/// finds the run recorded and skips it).
pub(crate) fn offline(exe: &Path) -> anyhow::Result<()> {
    crate::play::check_build()?;
    enginehook_hle::runtime::stay_at_full_speed();
    let cfg = enginehook_host::Config::load()?;
    let title = Title::of(exe)?;
    let cache = cfg.cache_subdir(enginehook_host::layout::CONVERTED)?;
    // The boot's settings and device facts before the store opens.
    enginehook_adapter::title_settings::overlay::load(&cfg.data_dir);
    let _open = enginehook_adapter::device::open_pipeline_device(Some(&cache), false);
    ensure(&title, &cache, None, &OnceCell::new()).map_err(|e| anyhow::anyhow!("precompile: {e}"))
}

/// The shader stage's inputs for the title image `exe`: its sources and
/// image hash (the BLAKE3 of the file, as the loader's).
pub(crate) struct Title {
    pub(crate) sources: Vec<PathBuf>,
    pub(crate) image_hash: String,
}

impl Title {
    pub(crate) fn of(exe: &Path) -> anyhow::Result<Self> {
        let original = Mapped::open(exe)?;
        let image_hash = blake3::hash(&original).to_hex().to_string();
        drop(original);
        Ok(Self::with_hash(exe.parent().unwrap_or(Path::new(".")), exe, image_hash))
    }

    /// [`Title::of`] with the hash the loader already took.
    pub(crate) fn with_hash(title_dir: &Path, exe: &Path, image_hash: String) -> Self {
        Self { sources: vec![title_dir.join("shaders.rpf"), exe.to_owned()], image_hash }
    }
}

// VINT, 2026-12-30. Status uses the same image and effect inputs as prewarm.
pub(crate) fn stamp(sources: &[PathBuf], image_hash: &str) -> String {
    let mut stamp = format!("image {image_hash}");
    for path in sources {
        let meta = std::fs::metadata(path).ok();
        let len = meta.as_ref().map_or(0, std::fs::Metadata::len);
        let written = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        stamp.push_str(&format!("; {name} {len} {written}"));
    }
    stamp
}

/// Runs the shader stage when its stamp does not match, or when the last
/// walk met listed entries without their stage. `limited` is `enginehook
/// prewarm --limit`'s: a stamp prefix of its own (a later boot runs the
/// rest) and the default-form stage keys whose containers are wanted.
/// `window` is the boot's progress view, opened on first need; stopping it
/// ends the process.
pub(crate) fn ensure(title: &Title, root: &Path, limited: Option<(&str, &HashSet<[u8; 32]>)>, window: &OnceCell<Progress>) -> Result<()> {
    let stamp = stamp(&title.sources, &title.image_hash);
    stages(title, root, &stamp, limited, window)?;
    stop_if_cancelled(effects(title, root, &stamp, left_out_now(), window))
}

/// The screen effects this process's settings leave to the translator.
pub(crate) fn left_out_now() -> pipeline::Effects {
    left_out(&enginehook_settings::hub::settings().effects)
}

/// The screen effects the settings leave to the translator to remove (the aim
/// vignette is a patch of the title's code, `enginehook_adapter::screen_effects`).
pub(crate) fn left_out(effects: &Effects) -> pipeline::Effects {
    pipeline::Effects {
        vignette: !effects.on(Effect::Vignette),
        gradient: !effects.on(Effect::DarkEdges),
        depth_of_field: !effects.on(Effect::DepthOfField),
        heat_haze: !effects.on(Effect::HeatHaze),
    }
}

/// Every stage of the title as it ships, whatever the settings are.
fn stages(title: &Title, root: &Path, stamp: &str, limited: Option<(&str, &HashSet<[u8; 32]>)>, window: &OnceCell<Progress>) -> Result<()> {
    let mut stamp = stamp.to_owned();
    pipeline::interface_programs(root, &stamp, || interface_vertices(&title.sources))?;
    if let Some((prefix, _)) = limited {
        stamp = format!("{prefix}; {stamp}");
    }
    let whole = !pipeline::precompiled(root, &stamp)?;
    if !whole {
        told!("shaders        precompiled for this image and translator");
        if limited.is_some() || pipeline::listed_forms_pending(root)? == 0 {
            return Ok(());
        }
    }
    stop_if_cancelled(watched(window, |watch| {
        let files = mapped(title);
        let mut items: Vec<crate::shader::Source<'_>> = files.iter().flat_map(|data| crate::shader::sources(data)).collect();
        if let Some((_, only)) = limited {
            items.retain(|source| {
                source.bytes().is_some_and(|bytes| only.contains(&pipeline::stage_key(&bytes, pipeline::PixelForm::PLAIN)))
            });
        }
        if whole { containers(root, &stamp, &items, watch) } else { forms(root, &items, watch) }
    }))
}

/// The title's files, mapped read-only, not copied: the listing reads the
/// containers in place.
fn mapped(title: &Title) -> Vec<Mapped> {
    title
        .sources
        .iter()
        .filter_map(|path| Mapped::open(path).ok().filter(|data| (data.len() as u64) < crate::shader::MAX_FILE))
        .collect()
}

/// Runs `work` in the shader stage of the boot's progress view.
fn watched<R>(window: &OnceCell<Progress>, work: impl FnOnce(Watch<'_>) -> R) -> R {
    let window = window.get_or_init(Progress::open);
    window.stage(SHADERS, 2);
    window.progress(Pass::Containers.name(), 0, Pass::COUNT, 0, 0);
    let last = Mutex::new(Instant::now());
    let progress = |pass: Pass, done: u64, total: u64| {
        window.progress(pass.name(), pass.index(), Pass::COUNT, done, total);
        // The stdout line: at a pass's end, else once a second.
        if let Ok(mut l) = last.try_lock()
            && total > 0
            && (done >= total || l.elapsed().as_secs() >= 1)
        {
            *l = Instant::now();
            println!("shaders          {}: {done} / {total}", pass.name());
        }
    };
    work(Watch { cancel: window.cancel_flag(), progress: &progress })
}

/// The programs of the screen effects without what the settings leave out:
/// settled for this process, and the stages that lack prepared. Nothing while
/// every effect is on and always was.
fn effects(title: &Title, root: &Path, stamp: &str, left_out: pipeline::Effects, window: &OnceCell<Progress>) -> Result<()> {
    let workers = pipeline::precompile_workers();
    let programs = match pipeline::effect_programs(root, stamp)? {
        Some(programs) => programs,
        None if !left_out.any() => return Ok(()),
        None => watched(window, |watch| {
            let files = mapped(title);
            let items: Vec<crate::shader::Source<'_>> = files.iter().flat_map(|data| crate::shader::sources(data)).collect();
            pipeline::find_effect_programs(root, stamp, &items, crate::shader::Source::size_hint, unpack, workers, watch)
        })?,
    };
    if left_out.any() {
        told!("shaders        {} programs draw a screen effect; left out: {left_out:?}", programs.len());
    }
    if pipeline::leave_out_effects(root, left_out, &programs)? == 0 {
        return Ok(());
    }
    let report = watched(window, |watch| pipeline::precompile_effects(root, left_out, &programs, workers, watch))?;
    told!("shaders        screen effects: {} translated, {} other forms, refused {:?}", report.translated, report.forms, report.refused);
    Ok(())
}

/// A run the player stopped ends the process; the next launch goes on.
fn stop_if_cancelled(ran: Result<()>) -> Result<()> {
    match ran {
        Err(Error::Unsupported { shape: pipeline::PRECOMPILE_CANCELLED, .. }) => {
            told!("shaders        translation cancelled (stopped); the next launch resumes where it left off");
            std::process::exit(0);
        }
        other => other,
    }
}

/// The containers of the vertex programs only the title's interface draws
/// with, from the effect database in its shader archive.
fn interface_vertices(sources: &[PathBuf]) -> Option<Vec<Vec<u8>>> {
    let archive = Mapped::open(sources.first()?).ok()?;
    enginehook_game::effect_db::interface_vertices(&archive)?
        .into_iter()
        .map(|code| enginehook_game::sgd5::container(code).map(Cow::into_owned))
        .collect()
}

/// Every container of `items`, then the listed forms and the derivation.
fn containers(root: &Path, stamp: &str, items: &[crate::shader::Source<'_>], watch: Watch<'_>) -> Result<()> {
    let workers = pipeline::precompile_workers();
    told!("shaders        translating {} containers on {workers} threads (once; later boots skip this)", items.len());
    let report = pipeline::precompile_stages(root, stamp, items, |source| source.size_hint(), unpack, workers, watch)?;
    let refused: usize = report.refused.values().sum();
    told!(
        "shaders        precompiled {} distinct ({} translated, {} already stored, {refused} refused, {} of them already stored) in {:.1} s",
        report.distinct,
        report.translated,
        report.present,
        report.present_refused,
        report.elapsed.as_secs_f64()
    );
    if report.meshes + report.meshes_missing > 0 {
        told!("shaders        listed mesh creates: {} built, {} with a source not listed", report.meshes, report.meshes_missing);
    }
    if report.forms + report.forms_missing > 0 {
        told!("shaders        listed pixel forms: {} built, {} not made by any container", report.forms, report.forms_missing);
    }
    for (name, n) in &report.refused {
        told!("shaders          refused {name}: {n}");
    }
    Ok(())
}

/// The listed forms and the derivation alone, on a run the stamp skips.
fn forms(root: &Path, items: &[crate::shader::Source<'_>], watch: Watch<'_>) -> Result<()> {
    let report = pipeline::precompile_forms(root, items, unpack, pipeline::precompile_workers(), watch)?;
    told!("shaders        listed pixel forms: {} built, {} not made by any container", report.built, report.missing);
    Ok(())
}

/// The container bytes of one listed source (an SGD5 record is inflated).
fn unpack<'a>(source: &'a crate::shader::Source<'_>) -> Option<Cow<'a, [u8]>> {
    source.bytes()
}
