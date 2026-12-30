//! VINT, 2026-12-30. Read-only status for the native workspace.

use std::path::Path;

use anyhow::{Result, anyhow};
use enginehook_adapter::dstorage::piece_store::{convert, pieces};
use enginehook_adapter::dstorage::texture_store::{stamp, stored};
use enginehook_d3d12::pipeline::Unprepared;
use enginehook_host::layout;

use super::{Event, Inputs, play, precompile};

const INITIAL: u64 = 190 << 30;

#[derive(Debug)]
pub(super) struct Status {
    pub(super) ready: bool,
    stage: &'static str,
    pub(super) message: &'static str,
    stored: u64,
    remaining: u64,
}

impl Status {
    fn of(pieces: bool, textures: bool, missing: Option<Unprepared>, stored: u64) -> Self {
        let (stage, message) = match (pieces, textures, missing) {
            (false, _, _) => ("pieces", "Archive pieces need preparation"),
            (_, false, _) => ("textures", "Textures need preparation"),
            (_, _, Some(why @ (Unprepared::NoShaders | Unprepared::StagesMissing))) => ("shaders", why.text()),
            (_, _, Some(why)) => ("pipelines", why.text()),
            (_, _, None) => ("ready", "Preparation complete"),
        };
        let ready = pieces && textures && missing.is_none();
        // Only the conversion can know the final compressed sizes. Count
        // current-generation payloads, never unrelated files or stale stores.
        let remaining = if pieces && textures { 0 } else { INITIAL.saturating_sub(stored) };
        Self { ready, stage, message, stored, remaining }
    }

    pub(super) fn event(&self, kind: &'static str) -> Event<'_> {
        Event {
            ready: self.ready, remaining_bytes: self.remaining, stored_bytes: self.stored,
            ..Event::new(kind, self.stage, self.message)
        }
    }
}

pub(super) fn show(exe: &Path, json: bool) -> Result<()> {
    let status = inspect(&Inputs::checked(Some(exe))?)?;
    if json {
        status.event("status").send()?;
    } else {
        println!("{} (estimated remaining conversion bytes: {})", status.message, status.remaining);
    }
    Ok(())
}

pub(super) fn inspect(inputs: &Inputs) -> Result<Status> {
    let config = &inputs.config;
    let _lock = play::hold(&config.data_dir)?;
    let cache = config.cache_dir.join(layout::CONVERTED);
    let folder = inputs.exe.parent().expect("checked executable");
    let title = &inputs.title;
    let settings = enginehook_settings::file::load(&config.data_dir.join(enginehook_settings::file::FILE_NAME))
        .map_err(|e| anyhow!("Invalid full renderer settings: {e}"))?;
    let missing = enginehook_adapter::device::inspect_preparation(
        &cache, &precompile::stamp(&title.sources, &title.image_hash), precompile::left_out(&settings.effects),
    ).map_err(|e| anyhow!("{e}"))?;
    let piece_stamp = convert::current_stamp(folder, &title.image_hash).map_err(|why| anyhow!("{}", why.name()))?;
    let texture_stamp = stamp::current_stamp(folder, &title.image_hash);
    let current = |kind, identity| enginehook_cache::current_dir(&cache, kind, &identity).map_err(|why| anyhow!("{}", why.name()));
    let archives = current(pieces::STORE_KIND, pieces::identity())?;
    let textures = current(stamp::STORE_KIND, stored::identity())?;
    Ok(Status::of(
        archives.is_some() && convert::finished(&cache, &piece_stamp),
        textures.is_some() && stamp::finished(&cache, &texture_stamp),
        missing,
        payload(archives.as_deref()).saturating_add(payload(textures.as_deref())),
    ))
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
    fn every_store_must_be_current() {
        assert_eq!(Status::of(false, true, None, 0).remaining, INITIAL);
        assert_eq!(Status::of(true, false, None, 13).remaining, INITIAL - 13);
        for missing in [Unprepared::NoShaders, Unprepared::OtherDriver, Unprepared::NotWalked, Unprepared::Unmade] {
            let status = Status::of(true, true, Some(missing), INITIAL);
            assert!(!status.ready);
            assert_eq!(status.remaining, 0);
        }
        assert!(Status::of(true, true, None, 42).ready);
        assert!(!Status::of(false, false, None, INITIAL).ready);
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
