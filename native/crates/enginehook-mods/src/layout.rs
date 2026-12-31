//! What is in a mod: its files, read as one of the layouts authors already
//! use, and each file's name as the title knows it.
//!
//! - standard (`openrage-mod/1`): `data/<device>/<path>`, `stream/<name>`,
//!   `files/<path under the game folder>`;
//! - mount folders: `common/…`, `platform/…`, `update/…` (data), `g/…`
//!   (whole files), `stream/…`;
//! - `loose/<name>/…` with the mount folders inside.
//!
//! Nothing is opened here: a mod is a list of relative paths and sizes
//! ([`TreeFile`]), from a folder ([`walk`]) or from a zip's directory.

use std::path::Path;

use crate::manifest::Manifest;
use crate::texts::{self, Said};

/// Most files of one mod.
pub const MAX_FILES: usize = 262_144;
/// Deepest folder inside a mod.
pub const MAX_DEPTH: usize = 24;
/// Longest name the title is given, in bytes (its path buffers hold 256).
pub const MAX_KEY: usize = 250;
/// Most sentences about single files of one mod.
const MAX_SAID: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Layer {
    /// A file the title opens by name from an archive device.
    Data,
    /// A streamed asset, by name.
    Stream,
    /// A whole file of the game folder.
    Files,
}

impl Layer {
    pub const ALL: [Layer; 3] = [Layer::Data, Layer::Stream, Layer::Files];

    pub const fn name(self) -> &'static str {
        match self {
            Layer::Data => "data",
            Layer::Stream => "stream",
            Layer::Files => "files",
        }
    }
}

/// A file of a mod: its path inside the mod, `/` between parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeFile {
    pub rel: String,
    pub size: u64,
}

/// A file of a mod under the name the title uses for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub layer: Layer,
    /// Lowercase, `/` between parts, no `:`; `common/data/x.meta`.
    pub key: String,
    pub rel: String,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Standard,
    MountFolders,
    Loose,
    /// No file of the game found.
    Nothing,
}

impl Shape {
    pub const fn words(self) -> &'static str {
        match self {
            Shape::Standard => "data/, stream/ and files/ (the openrage-mod standard)",
            Shape::MountFolders => "common/, platform/, update/, g/ and stream/ (mount folders)",
            Shape::Loose => "loose/<name>/ with mount folders inside",
            Shape::Nothing => "none",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Collected {
    pub shape: Shape,
    pub files: Vec<FileEntry>,
    pub said: Vec<Said>,
    /// Programs and scripts found (never loaded).
    pub code: Vec<String>,
    /// Whole archives and byte patches of game files found (never used).
    pub disk_changes: usize,
    pub has_edits: bool,
    pub has_scripts: bool,
}

/// The parts of a relative path that stays inside its folder, or `None`:
/// no drive, no leading slash, no `..`, no name Windows would change.
pub fn safe_relative(path: &str) -> Option<Vec<String>> {
    if path.is_empty() || path.starts_with(['/', '\\']) {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.ends_with(['.', ' ']) || part.chars().any(|c| (c as u32) < 0x20 || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*')) {
            return None;
        }
        let base = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        let numbered = |prefix: &str| base.len() == 4 && base.starts_with(prefix) && base.as_bytes()[3].is_ascii_digit();
        if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
            return None;
        }
        parts.push(part.to_owned());
    }
    if parts.is_empty() { None } else { Some(parts) }
}

/// What a walk left out, by its path inside the mod.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Skipped {
    pub links: Vec<String>,
    pub too_deep: Vec<String>,
    pub too_many: bool,
}

/// Every file under `root`, links not followed, hidden names (`.x`) skipped.
pub fn walk(root: &Path) -> std::io::Result<(Vec<TreeFile>, Skipped)> {
    let mut files = Vec::new();
    let mut skipped = Skipped::default();
    let mut stack = vec![(root.to_path_buf(), String::new(), 0usize)];
    while let Some((dir, prefix, depth)) = stack.pop() {
        let mut names: Vec<(String, std::path::PathBuf)> = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            // A name that is not Unicode cannot be a name of the title.
            if let Some(name) = entry.file_name().to_str() {
                names.push((name.to_owned(), entry.path()));
            }
        }
        names.sort();
        for (name, path) in names {
            if name.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            let meta = std::fs::symlink_metadata(&path)?;
            let kind = meta.file_type();
            if kind.is_symlink() || is_reparse_point(&meta) {
                skipped.links.push(rel);
            } else if kind.is_dir() {
                if depth + 1 >= MAX_DEPTH {
                    skipped.too_deep.push(rel);
                } else {
                    stack.push((path, rel, depth + 1));
                }
            } else if kind.is_file() {
                if files.len() >= MAX_FILES {
                    skipped.too_many = true;
                    return Ok((files, skipped));
                }
                files.push(TreeFile { rel, size: meta.len() });
            }
        }
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok((files, skipped))
}

#[cfg(windows)]
pub(crate) fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
pub(crate) fn is_reparse_point(_meta: &std::fs::Metadata) -> bool {
    false
}

const MOUNTS: [&str; 3] = ["common", "platform", "update"];
const CODE: [&str; 13] = ["dll", "asi", "exe", "so", "lua", "luau", "bat", "cmd", "ps1", "py", "js", "sh", "com"];
const STREAM_NOTES: [&str; 3] = ["txt", "md", "ini"];

fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.contains('/') => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn lower_parts(rel: &str) -> Vec<String> {
    rel.split('/').map(str::to_ascii_lowercase).collect()
}

/// Steps over wrapping folders: an outer `mods/`, or one folder holding
/// everything (as zips often have). Returns the prefix to drop.
fn wrapper(tree: &[TreeFile], manifest: &Manifest) -> String {
    let layer_names = [manifest.data.to_ascii_lowercase(), manifest.stream.to_ascii_lowercase(), manifest.files.to_ascii_lowercase()];
    let known = |name: &str| layer_names.iter().any(|l| l == name) || MOUNTS.contains(&name) || matches!(name, "g" | "loose" | "rpf");
    let mut prefix = String::new();
    for _ in 0..3 {
        let inside: Vec<&str> = tree.iter().filter_map(|f| f.rel.strip_prefix(prefix.as_str())).collect();
        let tops: std::collections::BTreeSet<String> = inside.iter().filter(|r| r.contains('/')).map(|r| r.split('/').next().unwrap_or("").to_ascii_lowercase()).collect();
        if tops.iter().any(|t| known(t.as_str())) {
            break;
        }
        let step = if tops.contains("mods") {
            Some("mods".to_owned())
        } else if tops.len() == 1 && inside.iter().all(|r| r.contains('/')) {
            tops.iter().next().cloned()
        } else {
            None
        };
        let Some(step) = step else { break };
        // Keep the case the files have.
        let Some(real) = inside.iter().find_map(|r| r.split('/').next().filter(|p| r.contains('/') && p.eq_ignore_ascii_case(&step))) else { break };
        prefix = format!("{prefix}{real}/");
    }
    prefix
}

fn key_of(parts: &[String]) -> Option<String> {
    let joined = parts.join("/");
    safe_relative(&joined).map(|p| p.join("/").to_ascii_lowercase())
}

/// Reads `tree` as a mod. `shown` is the mod's name in sentences.
pub fn collect(shown: &str, manifest: &Manifest, tree: &[TreeFile], skipped: &Skipped) -> Collected {
    let mut out = Collected { shape: Shape::Nothing, files: Vec::new(), said: Vec::new(), code: Vec::new(), disk_changes: 0, has_edits: false, has_scripts: false };
    let say = |out: &mut Collected, said: Said| {
        if out.said.len() < MAX_SAID {
            out.said.push(said);
        }
    };
    for link in &skipped.links {
        say(&mut out, Said::new(texts::FILE_LINK).with("mod", shown).with("file", link.clone()));
    }
    for deep in &skipped.too_deep {
        say(&mut out, Said::new(texts::TOO_DEEP).with("mod", shown).with("file", deep.clone()));
    }
    if skipped.too_many {
        say(&mut out, Said::new(texts::TOO_MANY_FILES).with("mod", shown).with("limit", MAX_FILES.to_string()));
    }

    let prefix = wrapper(tree, manifest);
    let data = lower_parts(&manifest.data);
    let stream = lower_parts(&manifest.stream);
    let files = lower_parts(&manifest.files);
    let tops: std::collections::BTreeSet<String> =
        tree.iter().filter_map(|f| f.rel.strip_prefix(prefix.as_str())).filter(|r| r.contains('/')).map(|r| r.split('/').next().unwrap_or("").to_ascii_lowercase()).collect();
    let starts = |parts: &[String], with: &[String]| parts.len() > with.len() && parts[..with.len()] == *with;
    let standard = manifest.mounts_named || tree.iter().filter_map(|f| f.rel.strip_prefix(prefix.as_str())).any(|r| {
        let p = lower_parts(r);
        starts(&p, &data) || starts(&p, &files)
    });
    out.shape = if standard {
        Shape::Standard
    } else if tops.iter().any(|t| MOUNTS.contains(&t.as_str()) || t == "g") {
        Shape::MountFolders
    } else if tops.contains("loose") || tops.contains("rpf") {
        Shape::Loose
    } else if tops.contains(&stream.join("/")) || tops.contains("stream") {
        Shape::Standard
    } else {
        Shape::Nothing
    };

    for file in tree {
        let Some(rel) = file.rel.strip_prefix(prefix.as_str()) else {
            // Beside the wrapping folder: only programs are worth a word.
            if CODE.contains(&extension(&file.rel).as_str()) {
                out.code.push(file.rel.clone());
            }
            continue;
        };
        let parts = lower_parts(rel);
        let ext = extension(rel);
        if parts.len() == 1 {
            match parts[0].as_str() {
                "edits.toml" => out.has_edits = true,
                "scripts.toml" => out.has_scripts = true,
                _ => {}
            }
        }
        if CODE.contains(&ext.as_str()) {
            out.code.push(file.rel.clone());
            continue;
        }
        // (layer, the parts after the layer's folder)
        let placed: Option<(Layer, &[String])> = match out.shape {
            Shape::Standard => {
                if starts(&parts, &data) {
                    Some((Layer::Data, &parts[data.len()..]))
                } else if starts(&parts, &stream) {
                    Some((Layer::Stream, &parts[stream.len()..]))
                } else if starts(&parts, &files) {
                    Some((Layer::Files, &parts[files.len()..]))
                } else {
                    None
                }
            }
            Shape::MountFolders | Shape::Loose => {
                let inner: &[String] = if out.shape == Shape::Loose {
                    match parts.first().map(String::as_str) {
                        Some("loose") if parts.len() > 2 => &parts[2..],
                        Some("rpf") => {
                            out.disk_changes += 1;
                            say(&mut out, Said::new(texts::FILE_ARCHIVE).with("mod", shown).with("file", file.rel.clone()));
                            continue;
                        }
                        _ => &[],
                    }
                } else {
                    &parts[..]
                };
                match inner.first().map(String::as_str) {
                    Some(m) if MOUNTS.contains(&m) && inner.len() > 1 => Some((Layer::Data, inner)),
                    Some("g") if inner.len() > 1 => Some((Layer::Files, &inner[1..])),
                    Some("stream") if inner.len() > 1 => Some((Layer::Stream, &inner[1..])),
                    Some("patch") => {
                        out.disk_changes += 1;
                        say(&mut out, Said::new(texts::FILE_RANGE_PATCH).with("mod", shown).with("file", file.rel.clone()));
                        continue;
                    }
                    _ => None,
                }
            }
            Shape::Nothing => None,
        };
        let Some((layer, rest)) = placed else { continue };
        if ext == "rpf" {
            out.disk_changes += 1;
            say(&mut out, Said::new(texts::FILE_ARCHIVE).with("mod", shown).with("file", file.rel.clone()));
            continue;
        }
        if layer == Layer::Stream && (ext.is_empty() || STREAM_NOTES.contains(&ext.as_str())) {
            continue;
        }
        let Some(key) = key_of(rest) else {
            say(&mut out, Said::new(texts::FILE_ESCAPES).with("mod", shown).with("file", file.rel.clone()));
            continue;
        };
        if key.len() > MAX_KEY {
            say(&mut out, Said::new(texts::FILE_NAME_LONG).with("mod", shown).with("file", file.rel.clone()).with("limit", MAX_KEY.to_string()));
            continue;
        }
        out.files.push(FileEntry { layer, key, rel: file.rel.clone(), size: file.size });
    }

    for r in &manifest.replacements {
        let v = lower_parts(&r.virtual_path);
        let layer = match v.first().map(String::as_str) {
            Some("data") => Layer::Data,
            Some("stream") => Layer::Stream,
            Some("files") => Layer::Files,
            _ => continue,
        };
        let Some(key) = key_of(&v[1..]) else { continue };
        let Some(source) = tree.iter().find(|f| f.rel.eq_ignore_ascii_case(&r.source) || f.rel.strip_prefix(prefix.as_str()).is_some_and(|s| s.eq_ignore_ascii_case(&r.source))) else {
            say(&mut out, Said::new(texts::REPLACEMENT_MISSING).with("mod", shown).with("file", r.source.clone()));
            continue;
        };
        // A manifest remap must respect the same exclusions as a folder.
        let types = [extension(&source.rel), extension(&key)];
        if types.iter().any(|ext| CODE.contains(&ext.as_str()) || ext == "rpf") {
            let reason = if types.iter().any(|ext| ext == "rpf") { texts::FILE_ARCHIVE } else { texts::FILE_CODE };
            say(&mut out, Said::new(reason).with("mod", shown).with("file", r.source.clone()));
            continue;
        }
        out.files.retain(|f| !(f.layer == layer && f.key == key));
        out.files.push(FileEntry { layer, key, rel: source.rel.clone(), size: source.size });
        if out.shape == Shape::Nothing {
            out.shape = Shape::Standard;
        }
    }
    out.files.sort_by(|a, b| (a.layer, &a.key).cmp(&(b.layer, &b.key)));
    out.files.dedup_by(|a, b| a.layer == b.layer && a.key == b.key);
    if let Some(first) = out.code.first().cloned() {
        if !out.files.is_empty() {
            say(&mut out, Said::new(texts::FILE_CODE).with("mod", shown).with("file", first));
        }
    }
    out
}

/// The name of a streamed file without its folders: `stem.ext`.
pub fn stream_name(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

/// What the first bytes of a file say it is, when that is not a plain data
/// file: a packed resource or an archive of the title. Both carry a mark of
/// four letters, in either byte order.
pub fn packed(head: &[u8]) -> Option<&'static str> {
    let mark = head.get(..4)?;
    let is = |letters: &[u8; 3]| mark[..3] == letters[..] || (mark[1..] == [letters[2], letters[1], letters[0]]);
    if is(b"RSC") {
        Some("a packed resource")
    } else if is(b"RPF") {
        Some("an archive")
    } else {
        None
    }
}
