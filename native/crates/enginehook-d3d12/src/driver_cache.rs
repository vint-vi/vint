//! The AMD driver's on-disk shader cache for our AGS application name.
//!
//! The driver keeps `%LOCALAPPDATA%/AMD/DxcCache/<fnv1a32(app name)>.*` files
//! and walks them while a device is made (seconds, a lot more when they are
//! gigabytes). They hold the compiled code of every pipeline of every build;
//! our pipeline libraries hold keys into them. The game's application name
//! carries a generation ([`crate::pipeline::driver_cache_generation`]) that
//! changes with the adapter's driver, or when the user asks: the driver then
//! starts a fresh cache, and this module deletes the files of our own earlier
//! names, and only those.
//!
//! The names we used are kept in a small ledger in our cache folder. This is
//! housekeeping, not a seam: a delete that fails (file in use) is logged and
//! skipped, nothing waits on it.

use std::path::{Path, PathBuf};

/// Names kept in the ledger at most (the oldest are forgotten).
const LEDGER_MAX: usize = 64;

/// FNV-1a 32 over the UTF-16 little-endian bytes of `name`: the driver's file
/// key (`565e3a98` for "EngineHook").
pub(crate) fn name_hash(name: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for unit in name.encode_utf16() {
        for b in unit.to_le_bytes() {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
    }
    h
}

/// The game's application name for `generation`.
pub(crate) fn game_name(generation: &str) -> String {
    format!("{}-g{generation}", crate::ags::APP_NAME_GAME)
}

/// The files of `listing` (name, bytes) whose first dot-separated component is
/// the hash of one of `old` and not of `current`.
pub(crate) fn select<'a>(listing: &'a [(String, u64)], old: &[String], current: &str) -> Vec<&'a (String, u64)> {
    let keep = format!("{:08x}", name_hash(current));
    let doomed: Vec<String> = old.iter().map(|n| format!("{:08x}", name_hash(n))).filter(|h| *h != keep).collect();
    listing
        .iter()
        .filter(|(file, _)| file.split('.').next().is_some_and(|first| doomed.iter().any(|d| d.eq_ignore_ascii_case(first))))
        .collect()
}

/// The ledger after this run: `old` plus `current`, bounded, no repeats.
pub(crate) fn next_ledger(old: &[String], current: &str) -> Vec<String> {
    let mut all: Vec<String> = old.iter().filter(|n| *n != current).cloned().collect();
    all.push(current.to_owned());
    let skip = all.len().saturating_sub(LEDGER_MAX);
    all.split_off(skip)
}

/// Deletes in `dir` the files of the names in `old` (not `current`); returns
/// (files, bytes) removed. A failure is logged and skipped.
pub(crate) fn remove_old(dir: &Path, old: &[String], current: &str) -> (u64, u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return (0, 0) };
    let listing: Vec<(String, u64)> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            Some((e.file_name().to_string_lossy().into_owned(), meta.len()))
        })
        .collect();
    let (mut files, mut bytes) = (0, 0);
    for (file, len) in select(&listing, old, current) {
        match std::fs::remove_file(dir.join(file)) {
            Ok(()) => {
                files += 1;
                bytes += len;
            }
            Err(error) => tracing::warn!(%error, file = %file, "driver shader cache file not removed (in use?), skipped"),
        }
    }
    (files, bytes)
}

/// The bytes `dir` holds for `name`: read once per boot, for the log.
fn held(dir: &Path, name: &str) -> u64 {
    let key = format!("{:08x}", name_hash(name));
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().split('.').next().is_some_and(|first| first.eq_ignore_ascii_case(&key)))
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

pub(crate) fn dxc_cache() -> Option<PathBuf> {
    Some(enginehook_host::config::local_app_data()?.join("AMD").join("DxcCache"))
}

fn ledger_path() -> Option<PathBuf> {
    Some(enginehook_host::Config::load().ok()?.cache_dir.join(enginehook_host::layout::DRIVER_NAMES))
}

/// Boot, before the device is made: returns the application name of
/// `generation` and removes the driver cache files of our earlier names (the legacy plain
/// name and every name in the ledger), then records the current name.
#[cfg_attr(any(test, feature = "test-vendor-ags"), allow(dead_code))]
pub(crate) fn clean_old_generations(generation: &str) -> String {
    let current = game_name(generation);
    let ledger = ledger_path();
    let mut old: Vec<String> = vec![crate::ags::APP_NAME_GAME.to_owned()];
    if let Some(text) = ledger.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        old.extend(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned));
    }
    if let Some(dir) = dxc_cache() {
        let (files, bytes) = remove_old(&dir, &old, &current);
        let held = held(&dir, &current);
        tracing::info!(files, bytes, held, app_name = %current, "old driver shader cache files removed");
    }
    if let Some(path) = ledger {
        let names: Vec<String> = old.into_iter().skip(1).collect();
        let text = next_ledger(&names, &current).join("\n");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Whole or not at all: a ledger cut by a power loss would forget our
        // earlier names, and their driver cache files would stay for good.
        if let Err(error) = enginehook_contract::durable::save(&path, text) {
            tracing::warn!(%error, "driver cache name ledger not written");
        }
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hash_is_the_drivers_file_key() {
        assert_eq!(format!("{:08x}", name_hash("EngineHook")), "565e3a98");
    }

    #[test]
    fn only_our_old_names_are_selected() {
        let listing: Vec<(String, u64)> = [
            ("565e3a98.aaaa.0.parc", 10),
            ("565e3a98.bbbb.1.parc", 5),
            (&*format!("{:08x}.cccc.0.parc", name_hash("EngineHook-gold")), 7),
            (&*format!("{:08x}.dddd.0.parc", name_hash("EngineHook-gnew")), 9),
            ("deadbeef.eeee.0.parc", 3),
            ("565e3a98", 1),
        ]
        .iter()
        .map(|(n, b)| ((*n).to_owned(), *b))
        .collect();
        let old = vec!["EngineHook".to_owned(), "EngineHook-gold".to_owned(), "EngineHook-gnew".to_owned()];
        let picked: Vec<&str> = select(&listing, &old, "EngineHook-gnew").iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(picked.len(), 4);
        assert!(picked.iter().all(|n| !n.starts_with("deadbeef") && !n.contains("dddd")));
    }

    #[test]
    fn remove_old_deletes_only_selected_files_in_a_temp_dir() {
        let dir = std::env::temp_dir().join(format!("eh-dxc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cur = format!("{:08x}.x.0.parc", name_hash("EngineHook-gnew"));
        for (n, len) in [("565e3a98.a.0.parc", 4usize), ("deadbeef.b.0.parc", 2), (cur.as_str(), 3)] {
            std::fs::write(dir.join(n), vec![0u8; len]).unwrap();
        }
        let old = vec!["EngineHook".to_owned(), "EngineHook-gnew".to_owned()];
        assert_eq!(remove_old(&dir, &old, "EngineHook-gnew"), (1, 4));
        assert_eq!((held(&dir, "EngineHook-gnew"), held(&dir, "EngineHook")), (3, 0));
        assert!(dir.join("deadbeef.b.0.parc").exists() && dir.join(&cur).exists());
        assert!(!dir.join("565e3a98.a.0.parc").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ledger_is_bounded_and_ends_with_the_current_name() {
        let old: Vec<String> = (0..100).map(|i| format!("EngineHook-g{i}")).collect();
        let next = next_ledger(&old, "EngineHook-g5");
        assert_eq!(next.len(), LEDGER_MAX);
        assert_eq!(next.last().unwrap(), "EngineHook-g5");
        assert_eq!(next.iter().filter(|n| *n == "EngineHook-g5").count(), 1);
    }
}
