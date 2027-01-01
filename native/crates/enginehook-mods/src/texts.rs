//! Every sentence about mods that a player or an author reads, in one place,
//! each under a name, in English. A sentence is a template: `{mod}`, `{file}`
//! and the like are filled by [`Said::sentence`]. Log lines, status names and
//! refusal names are not here: they stay English and fixed.

/// A sentence: its name and its English text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    pub name: &'static str,
    pub english: &'static str,
}

const fn text(name: &'static str, english: &'static str) -> Text {
    Text { name, english }
}

/// A sentence with what fills it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub text: Text,
    pub with: Vec<(&'static str, String)>,
}

impl Said {
    pub fn new(text: Text) -> Self {
        Self { text, with: Vec::new() }
    }

    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.with.push((name, value.into()));
        self
    }

    /// The English sentence.
    pub fn sentence(&self) -> String {
        fill(self.text.english, &self.with)
    }
}

/// `template` with each `{name}` replaced; a name that is not given stays.
pub fn fill(template: &str, with: &[(&'static str, String)]) -> String {
    // A manifest value can itself contain placeholders. Scan the template
    // once so those stay literal and cannot multiply later replacements.
    let mut rest = template;
    let mut out = String::with_capacity(template.len());
    while let Some((before, after)) = rest.split_once('{') {
        let Some((name, tail)) = after.split_once('}') else { break };
        out.push_str(before);
        if let Some((_, value)) = with.iter().find(|(key, _)| *key == name) {
            out.push_str(value);
        } else {
            out.push('{');
            out.push_str(name);
            out.push('}');
        }
        rest = tail;
    }
    out.push_str(rest);
    out
}

// Why a mod is not used.
pub const MANIFEST_NOT_READ: Text = text("mods.left-out.manifest", "\"{mod}\" is not used: its mod.json cannot be read (line {line}: {what}).");
pub const MANIFEST_SCHEMA: Text = text("mods.left-out.schema", "\"{mod}\" is not used: its mod.json is of a kind EngineHook does not know (\"{schema}\").");
pub const MANIFEST_PATH: Text = text("mods.left-out.path", "\"{mod}\" is not used: its mod.json names a path that leaves the mod's folder (\"{path}\").");
pub const OTHER_GAME: Text = text("mods.left-out.target", "\"{mod}\" is not used: it is made for another game or game version ({made_for}); this is {this}.");
pub const NEEDS_NEWER: Text = text("mods.left-out.newer", "\"{mod}\" is not used: it needs EngineHook {needs} or newer; this is {this}.");
pub const NEEDS_MOD: Text = text("mods.left-out.requires", "\"{mod}\" is not used: it needs the mod \"{other}\", which is missing or off.");
pub const CONFLICTS_WITH: Text = text("mods.left-out.conflict", "\"{mod}\" is not used: it says it cannot run together with \"{other}\", which comes first in your order.");
pub const SAME_ID: Text = text("mods.left-out.same-id", "\"{mod}\" is not used: the folder \"{other}\" holds a mod with the same id (\"{id}\").");
pub const ONLY_CODE: Text = text("mods.left-out.code", "\"{mod}\" is not used: it is a program ({file}), and EngineHook does not load code from mods.");
pub const ONLY_ARCHIVE_PATCHES: Text = text("mods.left-out.static", "\"{mod}\" is not used: it only changes the game's archives on disk, which EngineHook never does.");
pub const NOTHING_INSIDE: Text = text("mods.left-out.empty", "\"{mod}\" is not used: no file of the game was found in it. Files go under data/, stream/ or files/ (see docs/modding.md).");
pub const ZIP_NOT_READ: Text = text("mods.left-out.zip", "\"{mod}\" is not used: the zip cannot be unpacked ({what}). Unpack it by hand into a folder of its own.");
pub const FOLDER_NOT_READ: Text = text("mods.left-out.folder", "\"{mod}\" is not used: its folder cannot be read ({what}).");

// Parts of a mod that are set aside while the rest is used.
pub const FILE_ESCAPES: Text = text("mods.file.escapes", "\"{mod}\": the file \"{file}\" is left out, its path would leave the mod's folder.");
pub const FILE_LINK: Text = text("mods.file.link", "\"{mod}\": \"{file}\" is left out, it is a link to another place.");
pub const FILE_NAME_LONG: Text = text("mods.file.long", "\"{mod}\": the file \"{file}\" is left out, the game cannot take a path longer than {limit} bytes.");
pub const FILE_CODE: Text = text("mods.file.code", "\"{mod}\": \"{file}\" is a program and is not loaded; the rest of the mod is used.");
pub const FILE_ARCHIVE: Text = text("mods.file.archive", "\"{mod}\": \"{file}\" replaces a whole archive of the game and is not used; the rest of the mod is used.");
pub const FILE_RANGE_PATCH: Text = text("mods.file.range", "\"{mod}\": \"{file}\" changes bytes of a game file on disk and is not used; the rest of the mod is used.");
pub const TOO_MANY_FILES: Text = text("mods.file.many", "\"{mod}\": only its first {limit} files are used.");
pub const TOO_DEEP: Text = text("mods.file.deep", "\"{mod}\": the folder \"{file}\" is left out, it is nested too deep.");
pub const REPLACEMENT_MISSING: Text = text("mods.file.missing", "\"{mod}\": its mod.json names the file \"{file}\", which is not in the mod.");
pub const FILE_PACKED: Text = text("mods.file.packed", "\"{mod}\": {file} is {kind} of the game, not a plain data file. It is not used: plain files go under data/, packed ones under stream/.");
pub const DATA_PATH_LONG: Text = text("mods.file.data-path-long", "\"{mod}\": {file} is not used: with the mod's folder its path is longer than the 255 bytes the game can open. A shorter folder name for the mod fixes it.");
pub const DATA_NOT_READ: Text = text("mods.file.data-not-read", "\"{mod}\": {file} is not used: it cannot be read ({what}).");
pub const NO_DRIVE: Text = text("mods.data.no-drive", "Data files of mods are not used in this start: {what}.");
pub const NOT_YET_KIND: Text = text("mods.kind.not-yet", "\"{mod}\": its {count} files under {layer}/ are not used yet: EngineHook does not replace this kind of file so far.");

// Two mods, one file.
pub const SAME_FILE: Text = text("mods.conflict.file", "\"{winner}\" and \"{loser}\" both change {file}: \"{winner}\" is used, because it comes later in your order.");

// The folder as a whole.
pub const HELD_OFF: Text = text("mods.held", "The last game with mods did not end in order (it stopped or crashed), so all mods are off for now. To turn them on again, delete the file held-off in the folder .enginehook of your mods folder.");
pub const NO_MODS_ONCE: Text = text("mods.no-mods-once", "This start runs without mods; your choices are kept.");
pub const LOOSE_CODE: Text = text("mods.loose-code", "\"{file}\" in the mods folder is a program and is not loaded: EngineHook does not load code from mods.");
pub const ORDER_NOT_READ: Text = text("mods.order.not-read", "load_order.json cannot be read (line {line}: {what}); mods are used in the order of their folder names.");
pub const ORDER_CYCLE: Text = text("mods.order.cycle", "These mods each ask to load after the other: {mods}. They are used in the order of your list.");

// The check of one mod (`--check-mod`).
pub const CHECK_GOOD: Text = text("mods.check.good", "\"{mod}\" is in order: {data} data files, {files} whole files, {stream} streamed files.");
pub const CHECK_BAD: Text = text("mods.check.bad", "\"{mod}\" would not be used as it is.");
pub const CHECK_NOT_FOUND: Text = text("mods.check.not-found", "\"{path}\" is neither a folder nor a zip.");
pub const CHECK_NO_MANIFEST: Text = text("mods.check.no-manifest", "No mod.json: the mod is named after its folder (\"{mod}\"). A mod.json gives it a name, an author and a version.");
pub const CHECK_NO_TARGET: Text = text("mods.check.no-target", "Its mod.json names no game version (\"targets\"): it will also be used on versions it was never tried with.");
pub const CHECK_LAYOUT: Text = text("mods.check.layout", "Layout read: {layout}.");
