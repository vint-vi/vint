//! Saves of another program that runs the same title, brought into ours.
//!
//! Every such program keeps the title's two blobs as the title wrote them,
//! in the layout our own store has: `<name>~<hash>/vN/{manifest,0,1}`, or
//! the older `<name>/<blob>` with a `.display` file. The source is only read:
//! nothing in it is converted, cleaned or deleted. Each save is checked with
//! the title's own rules ([`crate::title_rules`]) before anything of ours is
//! written, and a slot of ours that holds a save is written over only when
//! the player said so, after a copy of all saves ([`crate::copies`]).

use std::path::{Path, PathBuf};

use crate::copies::{self, Alone, Failed, Kind, Place};
use crate::store::{self, Source};
use crate::title_rules::{self, DATA_BLOB, HEADER_BLOB, Refused, Told};

/// The data folders other programs use by default, under the user's local
/// application data: the folder's name there.
pub const OTHER_PROGRAMS: [&str; 7] = ["victory", "revictory", "larp", "vtbr", "leonida", "darner", "leila-engine"]; // legacy-check: allow(folder names of other programs, only read for an import)

/// How deep a folder the player names is searched for saves.
const DEPTH: usize = 6;
/// The most folders looked at below one the player names.
const FOLDERS: usize = 20_000;
/// The largest blob read from a source: what one save of ours may hold.
const MOST: u64 = store::MAX_UPDATE as u64;

/// One save found in a source.
#[derive(Clone, Debug)]
pub struct Found {
    /// The container's name (`SARC0003`).
    pub name: String,
    pub display: String,
    /// What the save says, or why the title would not take it.
    pub verdict: Result<Told, Refused>,
    /// Blobs that are not the title's (another program's additions): left behind.
    pub others: usize,
}

impl Found {
    /// The title's settings: the player's own are kept unless asked.
    pub fn settings(&self) -> bool {
        self.verdict.as_ref().is_ok_and(|told| told.kind == title_rules::TYPE_SETTINGS)
    }
}

#[derive(Debug)]
pub enum Refusal {
    /// The game was never started here: there is no profile folder to write to.
    NoProfile,
    NotFound(String),
    /// The title would not take this save.
    Save(String, Refused),
    /// These slots hold saves of ours and the player did not say to replace them.
    SlotsInUse(Vec<String>),
    Work(Failed),
}

impl Refusal {
    pub fn name(&self) -> &'static str {
        match self {
            Refusal::NoProfile => "import-no-profile",
            Refusal::NotFound(_) => "import-not-found",
            Refusal::Save(_, refused) => refused.name(),
            Refusal::SlotsInUse(_) => "import-slot-in-use",
            Refusal::Work(failed) => failed.name(),
        }
    }

    pub fn words(&self) -> String {
        match self {
            Refusal::NoProfile => "Start the game once before importing: it has not made its save folder yet.".into(),
            Refusal::NotFound(name) => format!("The save {name} is no longer in that folder."),
            Refusal::Save(name, refused) => format!("{name}: {} Nothing was imported.", refused.words()),
            Refusal::SlotsInUse(names) => format!("These slots already hold a save of yours: {}. Nothing was imported.", names.join(", ")),
            Refusal::Work(failed) => failed.words(),
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name(), self.words())
    }
}

impl From<std::io::Error> for Refusal {
    fn from(e: std::io::Error) -> Refusal {
        Refusal::Work(Failed::Disk(e))
    }
}

fn real_dirs(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}

fn small_file(path: &Path) -> Option<Vec<u8>> {
    let info = std::fs::symlink_metadata(path).ok()?;
    (info.is_file() && info.len() <= MOST).then(|| std::fs::read(path).ok()).flatten()
}

/// A container folder as a source has it: name, display name and blobs.
type Read = (String, String, Vec<(String, Vec<u8>)>);

/// The newest whole version of a versioned container folder. Only reads.
fn versioned(dir: &Path) -> Option<Read> {
    let mut numbers: Vec<u64> = real_dirs(dir).iter().filter_map(|v| store::version_number(v.file_name()?.to_str()?)).collect();
    numbers.sort_unstable_by(|a, b| b.cmp(a));
    numbers.into_iter().find_map(|n| {
        let version = dir.join(format!("v{n}"));
        let mut names = store::parse_manifest(&small_file(&version.join(store::MANIFEST))?)?;
        let blobs = names.split_off(2);
        let read: Option<Vec<_>> = blobs.into_iter().enumerate().map(|(i, name)| Some((name, small_file(&version.join(i.to_string()))?))).collect();
        let [name, display] = <[String; 2]>::try_from(names).ok()?;
        // The folder is this container's: its name is made from the name inside.
        (dir.file_name() == store::container_dir(dir, &name).file_name()).then_some((name, display, read?))
    })
}

/// A container folder of the older layout: `<name>/<blob>` and `.display`.
fn flat(dir: &Path) -> Option<Read> {
    let name = store::decode(dir.file_name()?.to_str()?)?;
    // Asked before anything is read: any folder may be looked at here.
    if !dir.join(store::file_name(DATA_BLOB)).is_file() {
        return None;
    }
    let mut blobs = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        if let Some(blob) = entry.file_name().to_str().and_then(store::decode) {
            blobs.push((blob, small_file(&entry.path())?));
        }
    }
    let display = std::fs::read_to_string(dir.join(".display")).unwrap_or_default();
    blobs.iter().any(|(blob, _)| blob == DATA_BLOB).then_some((name, display, blobs))
}

fn container(dir: &Path) -> Option<Read> {
    let file = dir.file_name()?.to_str()?;
    if file.contains('.') {
        None
    } else if file.contains('~') {
        versioned(dir)
    } else {
        flat(dir)
    }
}

/// The saves in the folder `tree` (one that holds container folders).
pub fn scan(tree: &Path) -> Vec<Found> {
    let mut found: Vec<Found> = real_dirs(tree).iter().filter_map(|dir| container(dir)).map(|(name, display, blobs)| judge(name, display, &blobs).0).collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    // A converted folder of the older layout beside its conversion: one save.
    found.dedup_by(|a, b| a.name == b.name);
    found
}

fn judge(name: String, display: String, blobs: &[(String, Vec<u8>)]) -> (Found, Option<(Vec<u8>, Vec<u8>)>) {
    let blob = |wanted: &str| blobs.iter().find(|(blob, _)| blob == wanted).map(|(_, bytes)| bytes.as_slice());
    let (header, data) = (blob(HEADER_BLOB).unwrap_or_default(), blob(DATA_BLOB).unwrap_or_default());
    let verdict = if store::valid_container(&name) { title_rules::inspect(&name, header, data) } else { Err(Refused::Name) };
    let pair = verdict.is_ok().then(|| (header.to_vec(), data.to_vec()));
    let others = blobs.iter().filter(|(blob, _)| blob != HEADER_BLOB && blob != DATA_BLOB).count();
    (Found { name, display, verdict, others }, pair)
}

/// The folders under `folder` that hold saves: `folder` itself, or one below
/// it (a data folder, a title's folder, a profile's). Only reads.
pub fn trees(folder: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, left: &mut usize, out: &mut Vec<PathBuf>) {
        if *left == 0 {
            return;
        }
        *left -= 1;
        if !scan(dir).is_empty() {
            out.push(dir.to_owned());
        } else if depth > 0 {
            for below in real_dirs(dir) {
                walk(&below, depth - 1, left, out);
            }
        }
    }
    let mut out = Vec::new();
    let mut left = FOLDERS;
    walk(folder, DEPTH, &mut left, &mut out);
    out.sort();
    out
}

/// The data folders of other programs on this PC that hold saves, by the
/// program's folder name. `local` is the user's local application data.
pub fn usual_places(local: &Path) -> Vec<(&'static str, PathBuf)> {
    let places = OTHER_PROGRAMS.iter().flat_map(|program| trees(&local.join(program).join("data")).into_iter().map(move |tree| (*program, tree)));
    places.collect()
}

// Backups skip links. Refuse to replace a slot through a link, even with
// --replace, since that would discard a version the backup never saw.
fn check_destination(path: &Path) -> std::io::Result<()> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    let plain = meta.is_dir();
    #[cfg(windows)]
    let plain = plain && std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 == 0;
    if !plain {
        return Err(std::io::Error::other(format!(
            "expected a save folder without links at {}",
            path.display()
        )));
    }
    Ok(())
}

/// The folder our title's containers are in: `<saves>/<user>/<config>`, made
/// by the game at its first start. `user` is the id of the player the title
/// saves for.
pub fn our_tree(place: &Place, user: u64) -> Result<PathBuf, Refusal> {
    let saves = place.title.join(enginehook_host::layout::CONNECTED_STORAGE);
    let user = saves.join(format!("{user:016X}"));
    check_destination(&saves)?;
    check_destination(&user)?;
    let mut configs = real_dirs(&user);
    configs.sort();
    match configs.len() {
        0 => Err(Refusal::NoProfile),
        // More than one: the one the game wrote to last.
        _ => Ok(configs.into_iter().max_by_key(|c| std::fs::metadata(c).and_then(|m| m.modified()).ok()).expect("not empty")),
    }
}

fn slot_dirs(tree: &Path, name: &str) -> [PathBuf; 2] {
    [store::container_dir(tree, name), tree.join(store::file_name(name))]
}

/// A slot that cannot be read or decoded still needs the player's consent
/// and a backup. Only a missing or empty directory is free.
pub fn in_use(ours: &Path, wanted: &[String]) -> Vec<String> {
    let occupied = |dir: PathBuf| match std::fs::read_dir(dir) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    };
    wanted.iter().filter(|name| slot_dirs(ours, name).into_iter().any(occupied)).cloned().collect()
}

/// What an import did.
#[derive(Debug, Default)]
pub struct Imported {
    pub saves: Vec<String>,
    /// The copy of our saves made first, when a slot was replaced.
    pub copy: Option<String>,
}

/// Brings the saves `wanted` of the source folder `tree` into our store. All
/// of them are read and checked first; one refusal and nothing is written.
pub fn import(tree: &Path, wanted: &[String], replace: bool, place: &Place, user: u64, program: &str, alone: &Alone) -> Result<Imported, Refusal> {
    // Check the two title roots before settling a previous restore.
    for root in [&place.title, &place.copies] {
        if let Some(parent) = root.parent() {
            check_destination(parent)?;
        }
        check_destination(root)?;
    }
    copies::settle(place, alone).map_err(Refusal::Work)?;
    let ours = our_tree(place, user)?;
    check_destination(&ours)?;
    let mut ready = Vec::new();
    for name in wanted {
        for slot in slot_dirs(&ours, name) {
            check_destination(&slot)?;
        }
        let dir = slot_dirs(tree, name).into_iter().find_map(|dir| container(&dir));
        let (name, display, blobs) = dir.filter(|(found, ..)| found == name).ok_or_else(|| Refusal::NotFound(name.clone()))?;
        let (found, pair) = judge(name, display, &blobs);
        match (found.verdict, pair) {
            (Ok(_), Some((header, data))) => ready.push((found.name, found.display, header, data)),
            (Err(refused), _) => return Err(Refusal::Save(found.name, refused)),
            (Ok(_), None) => unreachable!("a save that passed has its two blobs"),
        }
    }
    let taken = in_use(&ours, wanted);
    let mut done = Imported::default();
    if !taken.is_empty() {
        if !replace {
            return Err(Refusal::SlotsInUse(taken));
        }
        done.copy = Some(copies::make(place, Kind::BeforeImport, program, alone).map_err(Refusal::Work)?.name);
    }
    for (name, display, header, data) in &ready {
        let _saves = store::saves_lock();
        let [dir, old] = slot_dirs(&ours, name);
        // A folder of the older layout becomes a version first, as at every start of the game.
        if old.is_dir() && store::migrate(&ours, name, &old).is_none() {
            return Err(Refusal::Work(Failed::Disk(std::io::Error::other("the slot's older folder could not be converted"))));
        }
        let current = store::to_replace(&dir)?;
        let number = current.as_ref().map_or(1, |v| v.highest + 1);
        let blobs = [(DATA_BLOB, Source::Data(data)), (HEADER_BLOB, Source::Data(header))];
        store::while_held(|| store::commit(&dir, number, name, display, &blobs))?;
        if let Some(old) = current {
            // It is in the copy made above.
            let _ = std::fs::remove_dir_all(&old.dir);
        }
        tracing::info!(save = %name, "saves: imported from another program");
        done.saves.push(name.clone());
    }
    if done.copy.is_some() {
        copies::prune(place, alone);
    }
    Ok(done)
}
