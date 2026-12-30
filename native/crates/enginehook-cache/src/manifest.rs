//! `cache.toml`: the root manifest and one per cache kind.
//!
//! The root directory is passed in by the caller. A kind keeps one folder per
//! identity ([`crate::generation`]): asking another identity never touches
//! what an earlier one stored. An unknown root layout is refused, not deleted.

use std::fs;
use std::path::{Path, PathBuf};

use enginehook_contract::refusal::Refusal;
use serde::{Deserialize, Serialize};

use crate::generation;
use crate::refusals::{CACHE_IO, CACHE_LAYOUT_UNKNOWN, CACHE_MANIFEST_INVALID};

pub const ROOT_LAYOUT_VERSION: u32 = 1;
const FILE: &str = "cache.toml";

/// What produced a cache: the game image and the converter/translator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub image_hash: String,
    pub producer: String,
    pub producer_version: String,
}

#[derive(Serialize, Deserialize)]
struct RootFile {
    layout_version: u32,
    #[serde(flatten)]
    identity: Identity,
}

fn write_atomic(path: &Path, text: &str) -> Result<(), Refusal> {
    let tmp = path.with_extension("toml.tmp");
    enginehook_contract::durable::replace(&tmp, path, &[text.as_bytes()]).map_err(|_| CACHE_IO)
}

fn read_text(path: &Path) -> Result<Option<String>, Refusal> {
    match fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(CACHE_IO),
    }
}

/// Validates or creates the root manifest. A different layout version is
/// refused; a different image/producer is recorded (each kind decides for
/// itself whether it survives).
pub fn prepare_root(root: &Path, identity: &Identity) -> Result<(), Refusal> {
    fs::create_dir_all(root).map_err(|_| CACHE_IO)?;
    let path = root.join(FILE);
    if let Some(text) = read_text(&path)? {
        let file: RootFile = toml::from_str(&text).map_err(|_| CACHE_MANIFEST_INVALID)?;
        if file.layout_version != ROOT_LAYOUT_VERSION {
            return Err(CACHE_LAYOUT_UNKNOWN);
        }
        if file.identity == *identity {
            return Ok(());
        }
    }
    let file = RootFile { layout_version: ROOT_LAYOUT_VERSION, identity: identity.clone() };
    let text = toml::to_string(&file).map_err(|_| CACHE_MANIFEST_INVALID)?;
    write_atomic(&path, &text)
}

/// The identity the manifest in `dir` names; `None` without a readable one.
pub(crate) fn read_identity(dir: &Path) -> Result<Option<Identity>, Refusal> {
    Ok(read_text(&dir.join(FILE))?.and_then(|text| toml::from_str(&text).ok()))
}

/// Writes the manifest of the folder `dir`.
pub(crate) fn write_identity(dir: &Path, identity: &Identity) -> Result<(), Refusal> {
    let text = toml::to_string(identity).map_err(|_| CACHE_MANIFEST_INVALID)?;
    write_atomic(&dir.join(FILE), &text)
}

/// Returns the folder of `kind` for `identity` ([`generation::kind_dir`]),
/// created with its manifest on first use, and records it as the last used.
/// The folder of another identity is left as it is. A folder without a
/// readable manifest is cleared: nothing proves whose its entries are.
pub fn prepare_kind(root: &Path, kind: &str, identity: &Identity) -> Result<PathBuf, Refusal> {
    let dir = generation::kind_dir(root, kind, identity)?;
    if read_identity(&dir)?.as_ref() != Some(identity) {
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|_| CACHE_IO)?;
        }
        fs::create_dir_all(&dir).map_err(|_| CACHE_IO)?;
        write_identity(&dir, identity)?;
    }
    generation::note_use(root, kind, &dir)?;
    Ok(dir)
}

/// What [`adopt_kind`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Adopted {
    /// No folder or no readable manifest: nothing to adopt (the next open
    /// starts the kind as it always did).
    Absent,
    /// A folder of the kind already names `identity`.
    Current,
    /// The manifest named this earlier identity, which `adopts` accepted:
    /// it now names `identity` and every file of the kind stays.
    From(Identity),
    /// The manifest names an identity `adopts` refused: untouched (the next
    /// open starts a generation beside it).
    Refused(Identity),
}

/// Migrates a kind's manifest in place, without touching its data: when
/// `identity` has no folder yet and the manifest of `<root>/<kind>` names an
/// earlier identity that `adopts` accepts, it is rewritten (atomically) to name `identity`. For a kind
/// whose entries are keyed by everything they depend on, so that an
/// identity change (a field that no longer belongs in it) does not have to
/// throw valid entries away. `adopts` must accept only identities whose
/// entries are valid under `identity`'s rules: an adopted entry is served.
/// Takes no lock: call it under the kind's lock or before any open.
pub fn adopt_kind(root: &Path, kind: &str, identity: &Identity, adopts: &dyn Fn(&Identity) -> bool) -> Result<Adopted, Refusal> {
    let path = root.join(kind).join(FILE);
    let Some(text) = read_text(&path)? else { return Ok(Adopted::Absent) };
    let Ok(have) = toml::from_str::<Identity>(&text) else { return Ok(Adopted::Absent) };
    if have == *identity || generation::kind_dir(root, kind, identity)?.exists() {
        return Ok(Adopted::Current);
    }
    if !adopts(&have) {
        return Ok(Adopted::Refused(have));
    }
    let text = toml::to_string(identity).map_err(|_| CACHE_MANIFEST_INVALID)?;
    write_atomic(&path, &text)?;
    Ok(Adopted::From(have))
}

/// Clears the folder of `identity` and rewrites its manifest (used when its
/// index is damaged and must be refilled). Other generations stay.
pub fn reset_kind(root: &Path, kind: &str, identity: &Identity) -> Result<PathBuf, Refusal> {
    let dir = generation::kind_dir(root, kind, identity)?;
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|_| CACHE_IO)?;
    }
    prepare_kind(root, kind, identity)
}

#[cfg(test)]
#[path = "manifest/tests.rs"]
mod tests;
