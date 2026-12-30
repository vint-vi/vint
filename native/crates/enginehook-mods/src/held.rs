//! Mods held off after a game that did not end in order.
//!
//! Before the title starts with mods in use, a marker is written; it is
//! removed when the title ends in order. A marker found at the
//! next start means the last one stopped on the way: whatever the cause, all
//! mods stay off until the player turns them on again, and the launcher says
//! so. Nothing is decided from logs or guesses about which mod it was.

use std::path::{Path, PathBuf};

const STARTING: &str = "starting";
const HELD: &str = "held-off";

fn own(mods_dir: &Path) -> PathBuf {
    mods_dir.join(crate::OWN_DIR)
}

/// At the start of the program, before the folder is read: a marker left by
/// the last start turns into the held-off state. Returns whether mods are
/// held off.
pub fn settle(mods_dir: &Path) -> std::io::Result<bool> {
    let dir = own(mods_dir);
    let starting = dir.join(STARTING);
    if starting.exists() {
        let ids = std::fs::read_to_string(&starting).unwrap_or_default();
        enginehook_contract::durable::save(&dir.join(HELD), ids)?;
        std::fs::remove_file(&starting)?;
    }
    Ok(is_held(mods_dir))
}

pub fn is_held(mods_dir: &Path) -> bool {
    own(mods_dir).join(HELD).exists()
}

/// The ids in use at the game that did not end in order.
pub fn held_ids(mods_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(own(mods_dir).join(HELD)).map(|t| t.lines().map(str::to_owned).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

/// Right before the title starts with the mods `ids` in use.
pub fn starting(mods_dir: &Path, ids: &[String]) -> std::io::Result<()> {
    let dir = own(mods_dir);
    std::fs::create_dir_all(&dir)?;
    enginehook_contract::durable::save(&dir.join(STARTING), ids.join("\n"))
}

/// The title ended in order: the game with mods was a good one.
pub fn ended_in_order(mods_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(own(mods_dir).join(STARTING)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The player turns the mods on again.
pub fn release(mods_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(own(mods_dir).join(HELD)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
