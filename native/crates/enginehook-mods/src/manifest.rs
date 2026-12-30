//! A mod's manifest: `mod.json` of the `openrage-mod/1` standard (every field
//! optional), or none, in which case the folder's name is the mod.

use crate::json::{self, Value};
use crate::texts::{self, Said};

pub const SCHEMA: &str = "openrage-mod/1";
/// A manifest that lists only changes to archives on disk.
pub const LEGACY_STATIC: &str = "openrage-gta6-mod";
pub const FILE: &str = "mod.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    ModJson,
    /// No manifest: named after its folder.
    Folder,
}

/// One rule of `targets`: empty or `*` matches everything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TargetRule {
    pub title: String,
    pub platform: String,
    pub builds: Vec<String>,
}

/// What the mod is used on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub title: String,
    pub platform: String,
    pub build: String,
    /// This program's version, `major.minor.patch`.
    pub program: String,
}

impl Target {
    /// The one title this program runs.
    pub fn this_program() -> Self {
        Self { title: "gta6".into(), platform: "xbox-series".into(), build: "1.0.2.1".into(), program: env!("CARGO_PKG_VERSION").into() }
    }

    pub fn words(&self) -> String {
        format!("{} {} {}", self.title, self.platform, self.build)
    }
}

impl TargetRule {
    pub fn matches(&self, target: &Target) -> bool {
        let one = |rule: &str, value: &str| rule.is_empty() || rule == "*" || rule.eq_ignore_ascii_case(value);
        one(&self.title, &target.title)
            && one(&self.platform, &target.platform)
            && (self.builds.is_empty() || self.builds.iter().any(|b| b == "*" || b == &target.build))
    }

    pub fn words(&self) -> String {
        let part = |s: &str| if s.is_empty() { "*".to_owned() } else { s.to_owned() };
        let builds = if self.builds.is_empty() { "*".to_owned() } else { self.builds.join(", ") };
        format!("{} {} {}", part(&self.title), part(&self.platform), builds)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    /// `data/…`, `stream/…` or `files/…`.
    pub virtual_path: String,
    /// A path inside the mod.
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub origin: Origin,
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub enabled: bool,
    pub targets: Vec<TargetRule>,
    pub requires: Vec<String>,
    pub conflicts: Vec<String>,
    pub load_after: Vec<String>,
    pub load_before: Vec<String>,
    /// The folders of the three layers inside the mod.
    pub data: String,
    pub stream: String,
    pub files: String,
    /// Whether `mod.json` names the layer folders itself.
    pub mounts_named: bool,
    pub replacements: Vec<Replacement>,
    /// Changes to archives on disk the manifest lists: never applied.
    pub archive_patches: usize,
    /// `enginehook.min_version`.
    pub min_program: Option<String>,
    /// The manifest of a plugin or a script of another loader.
    pub code_entry: Option<String>,
}

/// A stable id from any name: lowercase, `[a-z0-9._-]`, the rest `-`.
pub fn normalize_id(name: &str) -> String {
    let mut id: String = name
        .trim()
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '.' | '_' | '-') => c,
            _ => '-',
        })
        .collect();
    while id.contains("--") {
        id = id.replace("--", "-");
    }
    let id = id.trim_matches('-').to_owned();
    if id.is_empty() { "mod".to_owned() } else { id }
}

/// The folder's name without a `.disabled` or `.zip` ending.
pub fn stem(folder: &str) -> &str {
    let lower = folder.to_ascii_lowercase();
    for ending in [".disabled", ".zip"] {
        if lower.ends_with(ending) {
            return stem(&folder[..folder.len() - ending.len()]);
        }
    }
    folder
}

impl Manifest {
    /// The manifest of a folder without one.
    pub fn of_folder(folder: &str) -> Self {
        let name = stem(folder).to_owned();
        Self {
            origin: Origin::Folder,
            id: normalize_id(&name),
            name,
            version: String::new(),
            author: String::new(),
            description: String::new(),
            enabled: true,
            targets: Vec::new(),
            requires: Vec::new(),
            conflicts: Vec::new(),
            load_after: Vec::new(),
            load_before: Vec::new(),
            data: "data".into(),
            stream: "stream".into(),
            files: "files".into(),
            mounts_named: false,
            replacements: Vec::new(),
            archive_patches: 0,
            min_program: None,
            code_entry: None,
        }
    }

    /// Reads `mod.json`. The error is the sentence for the player.
    pub fn parse(text: &str, folder: &str) -> Result<Self, Said> {
        let shown = stem(folder).to_owned();
        let root = json::parse(text).map_err(|f| Said::new(texts::MANIFEST_NOT_READ).with("mod", shown.clone()).with("line", f.line.to_string()).with("what", f.what))?;
        if !matches!(root, Value::Object(_)) {
            return Err(Said::new(texts::MANIFEST_NOT_READ).with("mod", shown).with("line", "1").with("what", "it is not an object"));
        }
        let mut m = Self::of_folder(folder);
        m.origin = Origin::ModJson;
        let string = |key: &str| root.get(key).and_then(Value::as_str).map(str::to_owned);
        let list = |key: &str| -> Vec<String> {
            root.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(normalize_id)).collect()).unwrap_or_default()
        };
        if let Some(name) = string("name") {
            m.name = name;
        }
        if let Some(id) = string("id") {
            m.id = normalize_id(&id);
        }
        m.version = string("version").unwrap_or_default();
        m.description = string("description").unwrap_or_default();
        m.author = match root.get("author").or_else(|| root.get("authors")) {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            _ => String::new(),
        };
        m.enabled = root.get("enabled").and_then(Value::as_bool).unwrap_or(true);

        // Manifests of other loaders that carry code.
        let plugin = root.get("kind").and_then(Value::as_str) == Some("plugin");
        if let Some(entry) = string("entry").filter(|_| plugin).or_else(|| string("script")).or_else(|| string("library")) {
            m.code_entry = Some(entry);
            return Ok(m);
        }
        match string("schema") {
            Some(s) if s == SCHEMA => {}
            Some(s) => return Err(Said::new(texts::MANIFEST_SCHEMA).with("mod", shown).with("schema", s)),
            None if string("format").as_deref() == Some(LEGACY_STATIC) => {}
            // No schema at all: a manifest with only a name and an author is
            // read as the standard's.
            None => {}
        }
        m.requires = list("requires");
        m.conflicts = list("conflicts");
        m.load_after = list("load_after");
        m.load_before = list("load_before");
        if let Some(targets) = root.get("targets").and_then(Value::as_array) {
            for rule in targets {
                m.targets.push(TargetRule {
                    title: rule.get("title").and_then(Value::as_str).unwrap_or("*").to_owned(),
                    platform: rule.get("platform").and_then(Value::as_str).unwrap_or("*").to_owned(),
                    builds: rule.get("builds").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default(),
                });
            }
        }
        let inside = |path: &str| -> Result<String, Said> {
            crate::layout::safe_relative(path).map(|parts| parts.join("/")).ok_or_else(|| Said::new(texts::MANIFEST_PATH).with("mod", shown.clone()).with("path", path))
        };
        if let Some(mounts) = root.get("mounts") {
            for (key, slot) in [("data", &mut m.data), ("stream", &mut m.stream), ("files", &mut m.files)] {
                if let Some(path) = mounts.get(key).and_then(Value::as_str) {
                    *slot = inside(path)?;
                    m.mounts_named = true;
                }
            }
        }
        if let Some(replacements) = root.get("replacements").and_then(Value::as_array) {
            for r in replacements {
                let (Some(v), Some(s)) = (r.get("virtual").and_then(Value::as_str), r.get("source").and_then(Value::as_str)) else {
                    continue;
                };
                m.replacements.push(Replacement { virtual_path: inside(v)?, source: inside(s)? });
            }
        }
        m.archive_patches = root.get("archive_patches").and_then(Value::as_array).map_or(0, <[Value]>::len)
            + root.get("patches").and_then(Value::as_array).filter(|_| string("format").is_some()).map_or(0, <[Value]>::len);
        m.min_program = root.get("enginehook").and_then(|e| e.get("min_version")).and_then(Value::as_str).map(str::to_owned);
        Ok(m)
    }
}

/// `major.minor.patch` as numbers; missing parts are 0.
pub fn version_triple(text: &str) -> Option<[u32; 3]> {
    let mut out = [0u32; 3];
    let core = text.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.');
    for slot in &mut out {
        match parts.next() {
            Some(p) => *slot = p.parse().ok()?,
            None => break,
        }
    }
    if core.is_empty() { None } else { Some(out) }
}
