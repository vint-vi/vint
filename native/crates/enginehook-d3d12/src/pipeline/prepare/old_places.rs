//! What earlier versions left of the pipelines' list, and the prepared logs of
//! driver caches that are gone, for the launcher's button ([`super::old_sets`]).
//!
//! - The list and the used variants (`pso-list/`) are imported once into the
//!   pipeline logs ([`super::precreate`], [`super::used_before`]) and stay on disk: an earlier version of
//!   the program still runs on them. The button takes them only after the
//!   import, for they cannot be made again without play.
//! - A prepared log says what one generation of the driver's cache holds
//!   ([`super::epoch`]). With another generation that cache was deleted.
//!
//! The files are known by name: one of any other name is never touched.

use std::path::{Path, PathBuf};

use enginehook_cache::CACHE_IO;
use enginehook_cache::pipeline_logs::Recipes;
use enginehook_contract::refusal::Refusal;

use super::precreate::stored::IMPORTED;
use super::super::stage::stage_store;
use super::used_before::TAKEN;

const LISTS: [&str; 2] = ["variants-used", "variants-used-recipes"];

fn is_list(name: &str) -> bool {
    name.starts_with("precreate.") || LISTS.contains(&name)
}

/// Whether `name` is a prepared log of another generation than `generation`.
/// Those of a flavour without generations (`none`) are not.
fn is_gone(name: &str, generation: &str) -> bool {
    let Some(rest) = name.strip_prefix("prepared.").and_then(|rest| rest.strip_suffix(".log")) else { return false };
    rest.rsplit_once('.').is_some_and(|(_, of)| of.len() == 8 && of.bytes().all(|b| b.is_ascii_hexdigit()) && of != generation)
}

/// Files, each with its bytes.
pub(in crate::pipeline) type Files = Vec<(PathBuf, u64)>;

pub(in crate::pipeline) fn bytes(files: &Files) -> u64 {
    files.iter().map(|(_, bytes)| bytes).sum()
}

/// The files of `dir` with a name `ours` knows; none when the folder is not there.
fn files(dir: &Path, ours: impl Fn(&str) -> bool) -> Result<Files, Refusal> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(CACHE_IO),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| CACHE_IO)?;
        let meta = entry.metadata().map_err(|_| CACHE_IO)?;
        if meta.is_file() && entry.file_name().to_str().is_some_and(&ours) {
            found.push((entry.path(), meta.len()));
        }
    }
    Ok(found)
}

/// The old lists under the cache folder `root` that the button may take: none
/// before their import. Refusal: `cache-io`.
pub(in crate::pipeline) fn lists(root: &Path) -> Result<Files, Refusal> {
    let old = files(&root.join("pso-list"), is_list)?;
    if old.is_empty() {
        return Ok(old);
    }
    let recipes = Recipes::read(&stage_store::folder(root)).map_err(|_| CACHE_IO)?;
    Ok(if recipes.marked(IMPORTED) && recipes.marked(TAKEN) { old } else { Vec::new() })
}

/// The prepared logs under `root` of other generations than `generation`.
/// Refusal: `cache-io`.
pub(in crate::pipeline) fn prepared(root: &Path, generation: &str) -> Result<Files, Refusal> {
    files(&stage_store::folder(root), |name| is_gone(name, generation))
}

#[cfg(test)]
#[path = "tests/old_places.rs"]
mod tests;
