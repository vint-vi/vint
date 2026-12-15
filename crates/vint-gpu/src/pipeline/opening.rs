//! Compute pipelines actually dispatched during the opening world scene, plus
//! any compute pipeline whose on-demand load waited >= 50 ms
//! (ported from a fork of this layer, GPL-3.0-or-later).
//!
//! At 600 presented frames after entering the world, the set of dispatched
//! compute keys is saved atomically. Lazy launches eagerly load those keys,
//! legacy slow keys, the explicit profile and the learned warm set.
//! Set `VINT_LAZY_COMPUTE=0` to eagerly preload eligible compute PSOs.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::OnceLock;

const DIRECTORY: &str = "opening-compute-v1";
const SLOW_FILE: &str = "slow-compute-keys.txt";

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VINT_LAZY_COMPUTE").is_none_or(|v| v != "0"))
}

fn read(dir: &Path) -> HashSet<String> {
    let mut keys = HashSet::new();
    let Ok(files) = fs::read_dir(dir) else {
        return keys;
    };
    for file in files.flatten() {
        let path = file.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("keys") {
            continue;
        }
        let Ok(body) = fs::read_to_string(&path) else {
            continue;
        };
        let digest = blake3::hash(body.as_bytes()).to_hex();
        if path.file_stem().and_then(|stem| stem.to_str()) == Some(digest.as_str())
            && body
                .lines()
                .all(|key| key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            keys.extend(body.lines().map(str::to_owned));
        }
    }
    keys
}

/// Eligibility is independent of lazy loading. Even an eager launch may
/// have lost the usage text file before the last session could append it.
fn history(dir: &Path) -> HashSet<String> {
    let mut keys = read(&dir.join(DIRECTORY));
    let opening = keys.len();
    let mut slow = HashSet::new();
    if let Ok(body) = fs::read(dir.join(SLOW_FILE)) {
        slow.extend(
            body.split(|&b| b == b'\n')
                .filter_map(|row| std::str::from_utf8(row).ok())
                .map(str::trim)
                .filter(|k| k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_ascii_lowercase),
        );
    }
    let slow_compute = slow.len();
    keys.extend(slow);
    tracing::info!(
        opening_compute = opening,
        slow_compute,
        distinct = keys.len(),
        lazy = enabled(),
        "pipelines: historical compute requests (VINT_LAZY_COMPUTE=0 loads all eligible compute states)"
    );
    keys
}

pub(super) fn previous() -> &'static HashSet<String> {
    static KEYS: OnceLock<HashSet<String>> = OnceLock::new();
    KEYS.get_or_init(|| {
        super::blobs::dir()
            .map(|dir| history(dir))
            .unwrap_or_default()
    })
}

fn write(dir: &Path, mut keys: Vec<String>) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    keys.sort_unstable();
    keys.dedup();
    let body = keys.join("\n");
    let digest = blake3::hash(body.as_bytes()).to_hex();
    let tmp = dir.join(format!("{digest}.{}.tmp", std::process::id()));
    fs::write(&tmp, body)?;
    fs::rename(tmp, dir.join(format!("{digest}.keys")))
}

pub(super) fn record(keys: Vec<String>) {
    if !enabled() {
        return;
    }
    let Some(dir) = super::blobs::dir() else {
        return;
    };
    if keys.is_empty() || keys.iter().all(|key| previous().contains(key)) {
        return;
    }
    let compute = keys.len();
    match write(&dir.join(DIRECTORY), keys) {
        Ok(()) => tracing::info!(
            compute,
            "startup: saved compute pipelines used in the opening scene"
        ),
        Err(error) => {
            tracing::warn!(%error, "startup: could not save the opening scene's compute pipelines")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_compute_survives_without_an_opening_and_overlaps_only_once() {
        let dir = std::env::temp_dir().join(format!("vint-slow-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let a = "a".repeat(32);
        let b = "b".repeat(32);
        fs::write(
            dir.join(SLOW_FILE),
            format!("\n{a}\r\n{}\ninvalid\n", a.to_uppercase()),
        )
        .unwrap();
        assert_eq!(history(&dir), HashSet::from([a.clone()]));
        write(&dir.join(DIRECTORY), vec![a.clone(), b.clone()]).unwrap();
        assert_eq!(history(&dir), HashSet::from([a, b]));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_complete_openings_and_ignores_interrupted_recording() {
        let dir = std::env::temp_dir().join(format!("vint-opening-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let a = "a".repeat(32);
        let b = "b".repeat(32);
        fs::write(dir.join("unfinished.tmp"), &a).unwrap();
        fs::write(dir.join("damaged.keys"), &b).unwrap();
        assert!(read(&dir).is_empty());
        write(&dir, vec![a.clone()]).unwrap();
        write(&dir, vec![b.clone()]).unwrap();
        assert_eq!(read(&dir), HashSet::from([a, b]));
        fs::remove_dir_all(dir).unwrap();
    }
}
