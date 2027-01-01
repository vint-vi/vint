//! The mods folder of the data folder: every mod in it, which are used and in
//! which order, and the table of the files they replace.
//!
//! A mod is a folder or a zip, read in the layouts authors already use
//! ([`layout`]), with the `openrage-mod/1` manifest and load order
//! ([`manifest`], [`order`]). This crate knows no fact of the title and
//! installs nothing: the seams that serve a replaced file take the finished
//! [`Index`]. With no mod in use the index is empty and no seam is installed.
//! See [layouts](../../../docs/modding.md) and the launcher's
//! [Direct data mods](../../../../docs/engineering/full-renderer.md#direct-data-mods).

pub mod check;
pub mod held;
pub mod json;
pub mod layout;
pub mod manifest;
pub mod order;
pub mod report;
pub mod texts;
pub mod zip;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_order;
#[cfg(test)]
mod tests_zip;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

pub use layout::{FileEntry, Layer, Shape};
pub use manifest::{Manifest, Target};
pub use order::LoadOrder;
pub use texts::Said;

/// The folder of mods inside the data folder.
pub const DIR: &str = "mods";
/// What this program keeps inside the mods folder (unpacked zips, state, report).
pub const OWN_DIR: &str = ".enginehook";
/// A folder with this ending is parked: seen, not used.
pub const PARKED: &str = ".disabled";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Not decided yet (inside [`scan`] only).
    Candidate,
    Active,
    /// Good, but none of its files is of a kind this program replaces yet.
    NotYet,
    /// Switched off by the player or by its own manifest.
    Off,
    Parked,
    /// Off after a game that did not end in order ([`held`]).
    Held,
    /// Off for this one start (`--no-mods`).
    NotThisStart,
    Unreadable,
    OtherTarget,
    NeedsNewerProgram,
    MissingDependency,
    DeclaredConflict,
    DuplicateId,
    /// Only programs or scripts in it.
    CodeOnly,
    /// Only changes to the game's files on disk in it.
    DiskChangesOnly,
    Empty,
}

impl Status {
    /// The fixed word of the log and the report.
    pub const fn name(self) -> &'static str {
        match self {
            Status::Candidate => "candidate",
            Status::Active => "active",
            Status::NotYet => "not_used_yet",
            Status::Off => "disabled",
            Status::Parked => "parked",
            Status::Held => "held_off",
            Status::NotThisStart => "not_this_start",
            Status::Unreadable => "invalid_manifest",
            Status::OtherTarget => "skipped_target",
            Status::NeedsNewerProgram => "needs_newer_program",
            Status::MissingDependency => "missing_dependency",
            Status::DeclaredConflict => "declared_conflict",
            Status::DuplicateId => "duplicate_id",
            Status::CodeOnly => "code_only",
            Status::DiskChangesOnly => "static_only",
            Status::Empty => "empty",
        }
    }

    /// Whether the player's switch can turn it on.
    pub const fn can_switch(self) -> bool {
        matches!(self, Status::Active | Status::NotYet | Status::Off | Status::Parked | Status::MissingDependency | Status::DeclaredConflict)
    }
}

/// One mod of the folder.
#[derive(Clone, Debug)]
pub struct Mod {
    /// Its folder's or zip's name in the mods folder.
    pub folder: String,
    /// Where its files are read from (for a zip: where it is unpacked).
    pub root: PathBuf,
    pub from_zip: bool,
    /// A zip that is not unpacked yet.
    pub unpack_pending: bool,
    pub parked: bool,
    pub manifest: Manifest,
    pub status: Status,
    /// What the player is told about it.
    pub said: Vec<Said>,
    pub shape: Shape,
    pub files: Vec<FileEntry>,
    pub code: Vec<String>,
    pub has_edits: bool,
    pub has_scripts: bool,
}

impl Mod {
    /// The name in sentences.
    pub fn shown(&self) -> String {
        if self.manifest.name.is_empty() { manifest::stem(&self.folder).to_owned() } else { self.manifest.name.clone() }
    }

    pub(crate) fn leave_out(&mut self, status: Status, said: Said) {
        self.status = status;
        self.said.insert(0, said);
    }

    pub fn count(&self, layer: Layer) -> usize {
        self.files.iter().filter(|f| f.layer == layer).count()
    }

    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// A replaced file: whose it is and where it lies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Index into [`Scan::mods`].
    pub owner: usize,
    pub path: PathBuf,
    pub size: u64,
}

/// Two or more mods with one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub layer: Layer,
    pub key: String,
    pub winner: usize,
    /// In the order they lost.
    pub losers: Vec<usize>,
}

/// The table the seams read: built once, before the title starts.
#[derive(Clone, Debug, Default)]
pub struct Index {
    pub data: HashMap<String, Source>,
    pub stream: HashMap<String, Source>,
    pub files: HashMap<String, Source>,
    /// A streamed file by its bare name (`stem.ext`) to its key in `stream`.
    pub stream_names: HashMap<String, String>,
}

impl Index {
    pub fn is_empty(&self) -> bool {
        self.data.is_empty() && self.stream.is_empty() && self.files.is_empty()
    }

    pub fn layer(&self, layer: Layer) -> &HashMap<String, Source> {
        match layer {
            Layer::Data => &self.data,
            Layer::Stream => &self.stream,
            Layer::Files => &self.files,
        }
    }

    fn layer_mut(&mut self, layer: Layer) -> &mut HashMap<String, Source> {
        match layer {
            Layer::Data => &mut self.data,
            Layer::Stream => &mut self.stream,
            Layer::Files => &mut self.files,
        }
    }

    /// The replacement of the title's `device:/path` (any case, `/` or `\`).
    pub fn data_for(&self, title_path: &str) -> Option<&Source> {
        if self.data.is_empty() {
            return None;
        }
        let parts = layout::safe_relative(&title_path.replace(':', ""))?;
        self.data.get(&parts.join("/").to_ascii_lowercase())
    }
}

/// How the folder is read.
#[derive(Clone, Debug)]
pub struct Mode<'a> {
    /// Unpack zips that are not unpacked yet (writes inside the mods folder).
    pub unpack: bool,
    /// This start runs without mods.
    pub no_mods: bool,
    /// The layers this program serves; files of another layer are named as
    /// not used yet.
    pub served: &'a [Layer],
}

/// The folder as read.
#[derive(Clone, Debug)]
pub struct Scan {
    /// Every mod found, by folder name.
    pub mods: Vec<Mod>,
    /// The mods in use, first to last: the last wins a shared file.
    pub order: Vec<usize>,
    pub index: Index,
    pub conflicts: Vec<Conflict>,
    /// What the player is told about the folder as a whole.
    pub notes: Vec<Said>,
    pub held: bool,
    pub used_load_order_file: bool,
}

impl Scan {
    pub fn active(&self) -> impl Iterator<Item = &Mod> {
        self.order.iter().map(|&i| &self.mods[i])
    }

    /// Every sentence for the player: the folder's, each mod's, each conflict's.
    pub fn sentences(&self) -> Vec<String> {
        let mut out: Vec<String> = self.notes.iter().map(Said::sentence).collect();
        for m in &self.mods {
            out.extend(m.said.iter().map(Said::sentence));
        }
        for c in &self.conflicts {
            for &loser in &c.losers {
                let said = Said::new(texts::SAME_FILE).with("winner", self.mods[c.winner].shown()).with("loser", self.mods[loser].shown()).with("file", format!("{}/{}", c.layer.name(), c.key));
                out.push(said.sentence());
            }
        }
        out
    }
}

fn manifest_fault(folder: &str, what: impl Into<String>) -> Said {
    Said::new(texts::MANIFEST_NOT_READ)
        .with("mod", manifest::stem(folder))
        .with("line", "1")
        .with("what", what)
}

// A missing manifest allows the folder defaults. An unreadable one may
// contain an opt-out or a target restriction, so the mod must stay off.
fn read_manifest(
    folder: &str,
    size: u64,
    read: impl FnOnce() -> Result<Vec<u8>, String>,
) -> Result<Manifest, Said> {
    if size > json::MAX_BYTES as u64 {
        return Err(manifest_fault(folder, "the file is too large"));
    }
    let bytes = read().map_err(|e| manifest_fault(folder, e))?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| manifest_fault(folder, "the file is not UTF-8"))?;
    Manifest::parse(text, folder)
}

fn manifest_entry<T>(entries: &[T], path: impl Fn(&T) -> &str, depth: usize) -> Option<&T> {
    entries
        .iter()
        .filter(|e| layout::stream_name(path(e)).eq_ignore_ascii_case(manifest::FILE))
        .min_by_key(|e| path(e).matches('/').count())
        .filter(|e| path(e).matches('/').count() <= depth)
}

pub(crate) fn read_mod(mods_dir: &Path, folder: &str, path: &Path, is_zip: bool) -> Mod {
    let parked = folder.to_ascii_lowercase().ends_with(PARKED);
    let mut m = Mod {
        folder: folder.to_owned(),
        root: path.to_path_buf(),
        from_zip: is_zip,
        unpack_pending: false,
        parked,
        manifest: Manifest::of_folder(folder),
        status: Status::Candidate,
        said: Vec::new(),
        shape: Shape::Nothing,
        files: Vec::new(),
        code: Vec::new(),
        has_edits: false,
        has_scripts: false,
    };
    let shown = m.shown();
    let (tree, skipped, manifest) = if is_zip {
        let archive = match zip::Archive::open(path) {
            Ok(a) => a,
            Err(zip::Refused(what)) => {
                m.leave_out(Status::Unreadable, Said::new(texts::ZIP_NOT_READ).with("mod", shown).with("what", what));
                return m;
            }
        };
        let dest = match zip::unpacked_dir(mods_dir, path) {
            Ok(d) => d,
            Err(e) => {
                m.leave_out(Status::Unreadable, Said::new(texts::ZIP_NOT_READ).with("mod", shown).with("what", e.to_string()));
                return m;
            }
        };
        m.unpack_pending = !zip::unpacked(&dest);
        m.root = dest;
        let tree = archive.tree();
        // `mod.json` at the top, or inside the one folder that wraps everything.
        let entry = manifest_entry(&archive.entries, |e| &e.rel, layout::MAX_DEPTH);
        let manifest = entry.map(|e| {
            read_manifest(folder, e.size, || {
                let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
                archive.read(&mut file, e).map_err(|e| e.0)
            })
        });
        (tree, layout::Skipped::default(), manifest)
    } else {
        let (tree, skipped) = match layout::walk(path) {
            Ok(t) => t,
            Err(e) => {
                m.leave_out(Status::Unreadable, Said::new(texts::FOLDER_NOT_READ).with("mod", shown).with("what", e.to_string()));
                return m;
            }
        };
        let entry = manifest_entry(&tree, |f| &f.rel, 1);
        // The walk deliberately omits links. A linked manifest must not
        // silently opt the mod in. A regular top-level manifest takes priority
        // over a file of the same name inside a subfolder.
        let depth = usize::from(entry.is_none_or(|f| f.rel.contains('/')));
        if let Some(link) = manifest_entry(&skipped.links, String::as_str, depth) {
            m.leave_out(Status::Unreadable, manifest_fault(folder, format!("{link} is a link")));
            return m;
        }
        let manifest = entry.map(|f| {
            read_manifest(folder, f.size, || {
                let mut bytes = Vec::new();
                std::fs::File::open(path.join(&f.rel))
                    .and_then(|file| file.take(json::MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
                    .map_err(|e| e.to_string())?;
                Ok(bytes)
            })
        });
        (tree, skipped, manifest)
    };
    match manifest {
        Some(Ok(manifest)) => m.manifest = manifest,
        Some(Err(said)) => {
            m.leave_out(Status::Unreadable, said);
            return m;
        }
        None => {}
    }
    let shown = m.shown();
    let collected = layout::collect(&shown, &m.manifest, &tree, &skipped);
    m.shape = collected.shape;
    m.files = collected.files;
    m.said = collected.said;
    m.code = collected.code;
    m.has_edits = collected.has_edits;
    m.has_scripts = collected.has_scripts;
    if m.files.is_empty() && !m.has_edits && !m.has_scripts {
        if let Some(file) = m.manifest.code_entry.clone().or_else(|| m.code.first().cloned()) {
            m.leave_out(Status::CodeOnly, Said::new(texts::ONLY_CODE).with("mod", shown).with("file", file));
        } else if collected.disk_changes > 0 || m.manifest.archive_patches > 0 {
            m.leave_out(Status::DiskChangesOnly, Said::new(texts::ONLY_ARCHIVE_PATCHES).with("mod", shown));
        } else {
            m.leave_out(Status::Empty, Said::new(texts::NOTHING_INSIDE).with("mod", shown));
        }
    }
    m
}

/// Reads the mods folder. Writes nothing unless `mode.unpack` (then only
/// inside the folder's own `.enginehook`). A folder that does not exist is an
/// empty one.
pub fn scan(mods_dir: &Path, target: &Target, mode: &Mode) -> Scan {
    let mut out = Scan { mods: Vec::new(), order: Vec::new(), index: Index::default(), conflicts: Vec::new(), notes: Vec::new(), held: held::is_held(mods_dir), used_load_order_file: false };

    // 1. Every folder and zip, by name; hidden names are skipped.
    let mut names: Vec<(String, PathBuf, bool)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(mods_dir) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            let lower = name.to_ascii_lowercase();
            if meta.file_type().is_symlink() || layout::is_reparse_point(&meta) {
                continue;
            } else if meta.is_dir() {
                names.push((name, path, false));
            } else if lower.ends_with(".zip") || lower.ends_with(".zip.disabled") {
                names.push((name, path, true));
            } else if [".dll", ".asi", ".exe"].iter().any(|e| lower.ends_with(e)) {
                out.notes.push(Said::new(texts::LOOSE_CODE).with("file", name));
            }
        }
    }
    names.sort_by_key(|(name, _, _)| (name.to_ascii_lowercase(), name.clone()));
    let order = match LoadOrder::read(mods_dir) {
        Ok(Some(order)) => {
            out.used_load_order_file = true;
            order
        }
        Ok(None) => LoadOrder::default(),
        Err(fault) => {
            out.notes.push(Said::new(texts::ORDER_NOT_READ).with("line", fault.line.to_string()).with("what", fault.what));
            LoadOrder::default()
        }
    };
    // VINT, 2026-12-31. Resolve before unpacking. A parked ZIP can be
    // explicitly enabled, while a normal ZIP can be disabled, incompatible
    // or contain only unserved files. A failed extraction also changes
    // dependency resolution. Revisit it only when another ZIP was refused.
    let mut failed = HashMap::<usize, String>::new();
    let keep = out.notes.len();
    let chosen = loop {
        out.notes.truncate(keep);
        out.mods = names.iter().map(|(name, path, is_zip)| read_mod(mods_dir, name, path, *is_zip)).collect();
        for (&i, reason) in &failed {
            let m = &mut out.mods[i];
            m.leave_out(Status::Unreadable, Said::new(texts::ZIP_NOT_READ).with("mod", m.shown()).with("what", reason.clone()));
        }
        let chosen = order::resolve(&mut out.mods, &order, target, &mut out.notes);
        if !mode.unpack || out.held || mode.no_mods {
            break chosen;
        }
        let before = failed.len();
        for &i in &chosen {
            let m = &mut out.mods[i];
            if m.unpack_pending && m.files.iter().any(|f| mode.served.contains(&f.layer)) {
                match zip::Archive::open(&names[i].1).and_then(|archive| archive.unpack(&m.root)) {
                    Ok(()) => m.unpack_pending = false,
                    Err(zip::Refused(reason)) => { failed.insert(i, reason); }
                }
            }
        }
        if failed.len() == before {
            break chosen;
        }
    };

    if out.held || mode.no_mods {
        if !chosen.is_empty() {
            out.notes.insert(0, Said::new(if out.held { texts::HELD_OFF } else { texts::NO_MODS_ONCE }));
        }
        for &i in &chosen {
            out.mods[i].status = if out.held { Status::Held } else { Status::NotThisStart };
        }
        return out;
    }

    // 8. The table: a later mod takes a shared file, and the clash is kept.
    let mut used = Vec::with_capacity(chosen.len());
    for &i in &chosen {
        let served = out.mods[i].files.iter().any(|f| mode.served.contains(&f.layer));
        out.mods[i].status = if served { Status::Active } else { Status::NotYet };
        if served {
            used.push(i);
        }
        for layer in Layer::ALL {
            let count = out.mods[i].count(layer);
            if count > 0 && !mode.served.contains(&layer) {
                let said = Said::new(texts::NOT_YET_KIND).with("mod", out.mods[i].shown()).with("count", count.to_string()).with("layer", layer.name());
                out.mods[i].said.push(said);
            }
        }
        let root = &out.mods[i].root;
        for file in &out.mods[i].files {
            if !mode.served.contains(&file.layer) {
                continue;
            }
            let source = Source { owner: i, path: file.rel.split('/').fold(root.clone(), |p, part| p.join(part)), size: file.size };
            if let Some(before) = out.index.layer_mut(file.layer).insert(file.key.clone(), source) {
                match out.conflicts.iter_mut().find(|c| c.layer == file.layer && c.key == file.key) {
                    Some(c) => {
                        c.losers.push(c.winner);
                        c.winner = i;
                    }
                    None => out.conflicts.push(Conflict { layer: file.layer, key: file.key.clone(), winner: i, losers: vec![before.owner] }),
                }
            }
            if file.layer == Layer::Stream {
                out.index.stream_names.insert(layout::stream_name(&file.key).to_owned(), file.key.clone());
            }
        }
    }
    out.order = used;
    out
}

/// The player switches the mod `id` on or off: written to `load_order.json`.
pub fn set_enabled(mods_dir: &Path, id: &str, on: bool) -> std::io::Result<()> {
    let mut order = LoadOrder::read(mods_dir).ok().flatten().unwrap_or_default();
    order.set_enabled(id, on);
    order.write(mods_dir)
}

/// The player moves the mod `id` one place: `by` -1 earlier, 1 later (a later
/// mod wins). `in_use` is the order shown, so that every mod has a line.
pub fn shift(mods_dir: &Path, in_use: &[String], id: &str, by: i32) -> std::io::Result<bool> {
    let mut order = LoadOrder::read(mods_dir).ok().flatten().unwrap_or_default().with_all(in_use);
    let moved = order.shift(id, by);
    if moved {
        order.write(mods_dir)?;
    }
    Ok(moved)
}
