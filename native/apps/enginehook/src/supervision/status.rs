//! VINT, 2026-12-30. Read-only status for the native workspace.

use std::path::Path;

use anyhow::{Result, anyhow};
use enginehook_adapter::dstorage::piece_store::{convert, pieces};
use enginehook_adapter::dstorage::texture_store::{stamp, stored};
use enginehook_d3d12::pipeline::{Inspection, Unprepared};
use enginehook_host::layout;
use enginehook_settings::effects::{Effect, Effects};
use enginehook_settings::model::StorageMode;

use super::{Event, Inputs, play, precompile};

const INITIAL: u64 = 190 << 30;
const SELECTIVE: u64 = 150 << 30;
// VINT, 2026-12-31. Room for facts, shader packs and pipeline preparation.
const DIRECT: u64 = 6 << 30;

// Changing policy keeps existing payloads. A partially populated Full store
// can contain tens of GiB of CPU data that Selective would not have written.
// Limit its credit so those bytes do not mask missing GPU and texture work.
fn estimate(selective: bool, archives: u64, textures: u64) -> u64 {
    if selective {
        SELECTIVE.saturating_sub(archives.min(60 << 30)).saturating_sub(textures.min(65 << 30))
    } else {
        INITIAL.saturating_sub(archives).saturating_sub(textures)
    }
}

#[derive(Debug)]
pub(super) struct Status {
    pub(super) ready: bool,
    stage: &'static str,
    pub(super) message: &'static str,
    stored: u64,
    remaining: u64,
}

impl Status {
    fn of(pieces: bool, textures: bool, inspection: Inspection, archives: u64, assets: u64, selective: bool) -> Self {
        let (stage, message) = match (pieces, textures, inspection) {
            (false, _, _) => ("pieces", "Archive pieces need preparation"),
            (_, false, _) => ("textures", "Textures need preparation"),
            (_, _, Inspection::Missing(why @ (Unprepared::NoShaders | Unprepared::StagesMissing))) => ("shaders", why.text()),
            (_, _, Inspection::Missing(why)) => ("pipelines", why.text()),
            (_, _, Inspection::Ready) => ("ready", "Preparation complete"),
            (_, _, Inspection::Optional) => ("ready", "Ready to play. Pipeline warmup is optional."),
            (_, _, Inspection::Empty) => ("ready", "No pipeline recipes yet. Play once to record them."),
        };
        let ready = pieces && textures && !matches!(inspection, Inspection::Missing(_));
        // Only the conversion can know the final compressed sizes. Count
        // current-generation payloads, never unrelated files or stale stores.
        let stored = archives.saturating_add(assets);
        let remaining = if pieces && textures { 0 } else { estimate(selective, archives, assets) };
        Self { ready, stage, message, stored, remaining }
    }

    fn for_mode(stores: Stores, inspection: Inspection, mode: StorageMode) -> Self {
        let mut status = Self::of(stores.pieces, stores.textures, inspection, stores.archive_bytes, stores.texture_bytes, mode == StorageMode::Selective);
        if mode == StorageMode::Direct {
            status.remaining = if status.ready { 0 } else { DIRECT };
            if !stores.pieces {
                status.message = "Prepare Direct for the current game files";
            }
        }
        status
    }

    pub(super) fn event(&self, kind: &'static str) -> Event<'_> {
        Event {
            ready: self.ready, remaining_bytes: self.remaining, stored_bytes: self.stored,
            ..Event::new(kind, self.stage, self.message)
        }
    }
}

// VINT, 2027-01-01. Only status may preview launcher choices that have
// not reached the settings file. Preparing and playing still use disk.
#[derive(clap::Args, Default, Clone, Copy)]
pub(crate) struct Preview {
    #[arg(long, hide = true, value_parser = parse_mode)]
    storage_mode: Option<StorageMode>,
    #[arg(long, hide = true, value_parser = parse_effects)]
    effects: Option<Effects>,
}

fn parse_mode(value: &str) -> Result<StorageMode, String> {
    StorageMode::ALL.into_iter().find(|mode| mode.key() == value)
        .ok_or_else(|| "expected direct, selective or full".to_owned())
}

// The four shader effects in launcher order. The aim vignette is a boot
// patch and never contributes to the preparation check.
fn parse_effects(value: &str) -> Result<Effects, String> {
    let fields = [Effect::DepthOfField, Effect::Vignette, Effect::DarkEdges, Effect::HeatHaze];
    if value.len() != fields.len() || !value.bytes().all(|x| matches!(x, b'0' | b'1')) {
        return Err("expected four effect switches".to_owned());
    }
    let mut effects = Effects::default();
    for (field, bit) in fields.into_iter().zip(value.bytes()) {
        effects.set(field, bit == b'1');
    }
    Ok(effects)
}

pub(super) fn show(exe: &Path, json: bool, preview: Preview) -> Result<()> {
    let status = inspect_with(&Inputs::checked(Some(exe))?, preview)?;
    if json {
        status.event("status").send()?;
    } else {
        println!("{} (estimated remaining conversion bytes: {})", status.message, status.remaining);
    }
    Ok(())
}

pub(super) fn inspect(inputs: &Inputs) -> Result<Status> {
    inspect_with(inputs, Preview::default())
}

fn inspect_with(inputs: &Inputs, preview: Preview) -> Result<Status> {
    let config = &inputs.config;
    let _lock = play::hold(&config.data_dir)?;
    let cache = config.cache_dir.join(layout::CONVERTED);
    let folder = inputs.exe.parent().expect("checked executable");
    let title = &inputs.title;
    let settings = enginehook_settings::file::load(&config.data_dir.join(enginehook_settings::file::FILE_NAME))
        .map_err(|e| anyhow!("Invalid renderer settings: {e}"))?;
    let effects = preview.effects.unwrap_or(settings.effects);
    let mode = preview.storage_mode.unwrap_or(settings.storage_mode);
    let mut inspection = enginehook_adapter::device::inspect_preparation(
        &cache, &precompile::stamp(&title.sources, &title.image_hash), precompile::left_out(&effects),
    ).map_err(|e| anyhow!("{e}"))?;
    // VINT, 2027-01-01. The start asks the same.
    if !matches!(inspection, Inspection::Missing(_)) && crate::prewarm::shipped_list(&title.image_hash).is_some_and(|list| list.waits(&cache)) {
        inspection = Inspection::Missing(Unprepared::NewList);
    }
    let stores = Stores::inspect(&cache, folder, &title.image_hash, mode)?;
    Ok(Status::for_mode(stores, inspection, mode))
}

// Shared by status and the pipeline-only worker. Recheck under the worker's
// lock, since the title or conversion policy may have changed since Check.
pub(crate) struct Stores {
    pieces: bool,
    textures: bool,
    archive_bytes: u64,
    texture_bytes: u64,
}

impl Stores {
    pub(crate) fn inspect(cache: &Path, folder: &Path, image_hash: &str, mode: StorageMode) -> Result<Self> {
        if mode == StorageMode::Direct {
            use enginehook_adapter::dstorage::piece_store::direct;
            let catalog = direct::current_stamp(folder, image_hash).map_err(|why| anyhow!("{}", why.name()))?;
            return Ok(Self {
                pieces: direct::finished(cache, &catalog),
                // The Direct stamp includes every texture archive identity.
                textures: true,
                archive_bytes: payload(Some(&direct::active_dir(cache).map_err(|why| anyhow!("{}", why.name()))?)),
                texture_bytes: 0,
            });
        }
        let selective = mode == StorageMode::Selective;
        let piece_stamp = convert::current_stamp_for(folder, image_hash, selective).map_err(|why| anyhow!("{}", why.name()))?;
        let texture_stamp = stamp::current_stamp(folder, image_hash);
        let current = |kind, identity| enginehook_cache::current_dir(cache, kind, &identity).map_err(|why| anyhow!("{}", why.name()));
        let archives = current(pieces::STORE_KIND, pieces::identity())?;
        let textures = current(stamp::STORE_KIND, stored::identity())?;
        Ok(Self {
            pieces: archives.is_some() && convert::finished(cache, &piece_stamp),
            textures: textures.is_some() && stamp::finished(cache, &texture_stamp),
            archive_bytes: payload(archives.as_deref()),
            texture_bytes: payload(textures.as_deref()),
        })
    }

    pub(crate) fn require_converted(&self) -> Result<()> {
        anyhow::ensure!(self.pieces && self.textures, "Prepare the archive pieces and textures before warming pipelines.");
        Ok(())
    }
}

fn payload(dir: Option<&Path>) -> u64 {
    let Some(entries) = dir.and_then(|d| d.read_dir().ok()) else { return 0 };
    entries.flatten().filter_map(|entry| {
        let name = entry.file_name();
        let name = name.to_str()?;
        let generation = name.strip_prefix("store-").and_then(|s| s.strip_suffix(".data"));
        if name != "store.data" && !generation.is_some_and(|n| n.parse::<u64>().is_ok()) {
            return None;
        }
        let meta = entry.metadata().ok()?;
        meta.is_file().then_some(meta.len())
    }).max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_status_previews_storage_and_effects() {
        use clap::Parser;
        let args = |verb, mode, mask| crate::Cli::try_parse_from([
            "vint-native", verb, "game.exe", "--progress-json", "--storage-mode", mode, "--effects", mask,
        ]);
        for verb in ["prewarm", "play", "benchmark", "check-game-files"] {
            assert!(args(verb, "direct", "1001").is_err());
        }
        for bad in ["", "111", "00001", "10x0", "1234"] {
            assert!(args("status", "full", bad).is_err());
        }
        assert!(args("status", "other", "0000").is_err());
        for mode in StorageMode::ALL {
            let command = args("status", mode.key(), "1010").unwrap().command;
            let crate::Command::Status { preview, progress_json, .. } = command else { panic!("expected status") };
            assert!(progress_json);
            assert_eq!(preview.storage_mode, Some(mode));
            let effects = preview.effects.unwrap();
            assert!(effects.on(Effect::DepthOfField) && effects.on(Effect::DarkEdges));
            assert!(!effects.on(Effect::Vignette) && !effects.on(Effect::HeatHaze));
            assert_eq!(effects.on(Effect::AimVignette), Effect::AimVignette.default_on());
        }
        let command = crate::Cli::try_parse_from(["vint-native", "status", "game.exe"]).unwrap().command;
        let crate::Command::Status { preview, .. } = command else { panic!("expected status") };
        assert!(preview.storage_mode.is_none() && preview.effects.is_none());
    }

    #[test]
    fn direct_needs_no_texture_store_but_still_requires_current_shaders() {
        let inspect = |pieces, inspection| Status::for_mode(
            Stores { pieces, textures: true, archive_bytes: 7 << 20, texture_bytes: 0 },
            inspection, StorageMode::Direct,
        );
        let stale = inspect(false, Inspection::Ready);
        assert!(!stale.ready);
        assert_eq!(stale.remaining, 6 << 30);
        assert_eq!(inspect(true, Inspection::Missing(Unprepared::NoShaders)).remaining, 6 << 30);
        let ready = inspect(true, Inspection::Optional);
        assert!(ready.ready);
        assert_eq!((ready.remaining, ready.stored), (0, 7 << 20));
    }

    #[test]
    fn every_store_must_be_current() {
        assert_eq!(Status::of(false, true, Inspection::Ready, 0, 0, false).remaining, INITIAL);
        assert_eq!(estimate(true, 0, 0), SELECTIVE);
        assert_eq!(estimate(true, 102 << 30, 15 << 30), 75 << 30);
        assert_eq!(estimate(true, u64::MAX, u64::MAX), 25 << 30);
        assert_eq!(Status::of(true, true, Inspection::Ready, 1, 1, true).remaining, 0);
        assert!(!Status::of(false, true, Inspection::Ready, 102 << 30, 65 << 30, true).ready);
        assert_eq!(Status::of(true, false, Inspection::Ready, 13, 0, false).remaining, INITIAL - 13);
        for missing in [Unprepared::NoShaders, Unprepared::OtherDriver, Unprepared::NotWalked, Unprepared::Unmade] {
            let status = Status::of(true, true, Inspection::Missing(missing), INITIAL, 0, false);
            assert!(!status.ready);
            assert_eq!(status.remaining, 0);
        }
        assert!(Status::of(true, true, Inspection::Ready, 42, 0, false).ready);
        assert!(!Status::of(false, false, Inspection::Ready, INITIAL, 0, false).ready);
    }

    #[test]
    fn pipeline_only_requires_both_stamps_and_explains_a_first_run() {
        for (pieces, textures) in [(false, false), (true, false), (false, true), (true, true)] {
            let stores = Stores { pieces, textures, archive_bytes: INITIAL, texture_bytes: INITIAL };
            assert_eq!(stores.require_converted().is_ok(), pieces && textures);
            let status = Status::of(pieces, textures, Inspection::Empty, INITIAL, INITIAL, false);
            assert_eq!(status.ready, pieces && textures);
            assert_eq!(status.event("ready").message.contains("Play once"), pieces && textures);
        }
    }

    #[test]
    fn optional_pipeline_work_never_substitutes_for_converted_data() {
        for (pieces, textures) in [(false, false), (true, false), (false, true), (true, true)] {
            let status = Status::of(pieces, textures, Inspection::Optional, 0, 0, false);
            let event = status.event("status");
            assert_eq!(event.ready, pieces && textures);
            assert_eq!(event.message.contains("optional"), pieces && textures);
            assert_eq!(event.stage, if !pieces { "pieces" } else if !textures { "textures" } else { "ready" });
        }
    }

    #[test]
    fn estimates_only_count_one_store_generation_and_ignore_extras() {
        let tmp = tempfile::tempdir().unwrap();
        for (name, size) in [("store.data", 9), ("store-2.data", 11), ("store-backup.data", 100), ("other", 32)] {
            std::fs::write(tmp.path().join(name), vec![0; size]).unwrap();
        }
        assert_eq!(payload(Some(tmp.path())), 11);
        assert_eq!(payload(None), 0);
    }
}
