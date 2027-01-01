//! Copies of the saves: made by the player or before a change of ours, listed,
//! and put back.
//!
//! Nothing here runs while the game does: every call that writes takes
//! [`Alone`], which the caller makes once it holds the data folder's lock (the
//! one a starting game takes). A copy is staged as `<name>.new` and renamed
//! when every file is on the disk; a restore is staged beside the live folders
//! and then goes forward from its mark, also after a crash ([`settle`]).
//! Only automatic copies past the bound are ever deleted without being asked.

use std::io;
use std::path::{Path, PathBuf};

use enginehook_contract::durable;
use enginehook_host::layout;

use crate::store::{move_dir, put_file};

/// The folder of the copies in the data folder.
pub const COPIES: &str = "save-copies";
/// What a copy holds of the title's folder.
const PARTS: [&str; 2] = [layout::CONNECTED_STORAGE, layout::LOCAL_STORAGE];
const INFO: &str = "copy.txt";
const VERSION_FILE: &str = "program-version.txt";
const MARK: &str = "restore.ready";
const STAGED: &str = "restore";
const BEFORE: &str = "before";

/// Automatic copies kept: the newest ones, at most this many and this large.
pub const AUTO_KEEP: usize = 10;
pub const AUTO_BYTES: u64 = 1 << 30;

/// The caller holds the data folder's lock: no game runs from it.
pub struct Alone(());

impl Alone {
    /// Only after the lock of the data folder was taken, and while it is held.
    pub fn with_the_data_folder_locked() -> Alone {
        Alone(())
    }
}

/// The title's folder and the folder of its copies.
#[derive(Clone, Debug)]
pub struct Place {
    pub title: PathBuf,
    pub copies: PathBuf,
}

impl Place {
    /// For the data folder `data` and the title folder name `id`.
    pub fn of(data: &Path, id: &str) -> Place {
        Place { title: layout::title_saves(data, id), copies: data.join(COPIES).join(id) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The player asked for it: never deleted by us.
    Manual,
    /// Before the first start of another version of this program.
    NewVersion,
    BeforeRestore,
    BeforeImport,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Manual => "manual",
            Kind::NewVersion => "new-version",
            Kind::BeforeRestore => "before-restore",
            Kind::BeforeImport => "before-import",
        }
    }

    fn from_name(name: &str) -> Option<Kind> {
        [Kind::Manual, Kind::NewVersion, Kind::BeforeRestore, Kind::BeforeImport].into_iter().find(|k| k.name() == name)
    }

    pub fn automatic(self) -> bool {
        self != Kind::Manual
    }
}

/// One whole copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    /// Its folder's name, which also orders the copies by time.
    pub name: String,
    pub kind: Kind,
    /// Unix seconds.
    pub made: u64,
    /// The version of the program that made it.
    pub program: String,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Debug)]
pub enum Failed {
    /// There is no save yet.
    NothingToCopy,
    NoSuchCopy,
    /// The copy lacks a file its list names, or one has another length.
    CopyDamaged,
    Disk(io::Error),
}

impl Failed {
    pub fn name(&self) -> &'static str {
        match self {
            Failed::NothingToCopy => "saves-nothing-to-copy",
            Failed::NoSuchCopy => "saves-no-such-copy",
            Failed::CopyDamaged => "saves-copy-damaged",
            Failed::Disk(_) => "saves-disk",
        }
    }

    pub fn words(&self) -> String {
        match self {
            Failed::NothingToCopy => "There are no saves yet, so there is nothing to copy.".into(),
            Failed::NoSuchCopy => "That copy is no longer there.".into(),
            Failed::CopyDamaged => "That copy is not whole (a file is missing or cut), so it was not put back. Your saves are as they were.".into(),
            Failed::Disk(e) if e.kind() == io::ErrorKind::StorageFull => "The disk is full. Nothing was changed.".into(),
            Failed::Disk(e) => format!("The disk refused the work ({e}). Your saves are as they were."),
        }
    }
}

impl From<io::Error> for Failed {
    fn from(e: io::Error) -> Failed {
        Failed::Disk(e)
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name(), self.words())
    }
}

#[cfg(test)]
thread_local! {
    /// Steps still allowed before the next one fails as a crash would.
    pub(super) static CUT_AFTER: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Between two changes on the disk: a test cuts the work here.
pub(super) fn step() -> io::Result<()> {
    #[cfg(test)]
    if let Some(left) = CUT_AFTER.get() {
        if left == 0 {
            return Err(io::Error::other("cut"));
        }
        CUT_AFTER.set(Some(left - 1));
    }
    Ok(())
}

pub fn stamp(unix: u64) -> String {
    let (days, rest) = (unix / 86_400, unix % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rest / 3_600, rest % 3_600 / 60, rest % 60)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

fn inventory(root: &Path) -> io::Result<Vec<(PathBuf, u64)>> {
    let mut files = Vec::new();
    for part in PARTS {
        if real_dir(&root.join(part)) {
            files_of(root, Path::new(part), &mut files)?;
        }
    }
    files.sort();
    Ok(files)
}

/// Every file under `from`, as its path from there and its length. Staging
/// folders of the save store and links are no part of a copy.
fn files_of(from: &Path, under: &Path, out: &mut Vec<(PathBuf, u64)>) -> io::Result<()> {
    for entry in std::fs::read_dir(from.join(under))? {
        let entry = entry?;
        let name = entry.file_name();
        let kind = entry.file_type()?;
        let text = name.to_string_lossy();
        if kind.is_dir() && !(text.ends_with(".new") || text.ends_with(".gone")) {
            files_of(from, &under.join(&name), out)?;
        } else if kind.is_file() {
            out.push((under.join(&name), entry.metadata()?.len()));
        }
    }
    Ok(())
}

/// Copies the listed files of `from` into `to`, each flushed.
fn copy_files(from: &Path, to: &Path, files: &[(PathBuf, u64)]) -> io::Result<()> {
    for (file, len) in files {
        let target = to.join(file);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut source = std::fs::File::open(from.join(file))?;
        let mut output = std::fs::File::create_new(target)?;
        if io::copy(&mut source, &mut output)? != *len {
            return Err(io::Error::other("save file changed while copying"));
        }
        output.sync_all()?;
    }
    Ok(())
}

fn info_text(kind: Kind, made: u64, program: &str, files: &[(PathBuf, u64)]) -> String {
    let bytes: u64 = files.iter().map(|(_, len)| len).sum();
    let mut text = format!("kind={}\nmade={made}\nprogram={program}\nbytes={bytes}\nfiles={}\n", kind.name(), files.len());
    for (file, len) in files {
        text.push_str(&format!("file={len} {}\n", file.to_string_lossy().replace('\\', "/")));
    }
    text
}

/// The copy in `dir`, and the files it lists; `None` when it is not whole.
fn read_info(dir: &Path) -> Option<(Copy, Vec<(PathBuf, u64)>)> {
    if !real_dir(dir) || !std::fs::symlink_metadata(dir.join(INFO)).ok()?.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(dir.join(INFO)).ok()?;
    let field = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
    let files: Vec<(PathBuf, u64)> = text
        .lines()
        .filter_map(|l| l.strip_prefix("file="))
        .map(|l| l.split_once(' ').and_then(|(len, file)| Some((PathBuf::from(file), len.parse().ok()?))))
        .collect::<Option<_>>()?;
    let copy = Copy {
        name: dir.file_name()?.to_str()?.to_owned(),
        kind: Kind::from_name(field("kind")?)?,
        made: field("made")?.parse().ok()?,
        program: field("program")?.to_owned(),
        bytes: field("bytes")?.parse().ok()?,
        files: field("files")?.parse().ok()?,
    };
    let bytes = files.iter().try_fold(0u64, |sum, (_, len)| sum.checked_add(*len))?;
    (copy.files == files.len() as u64 && copy.bytes == bytes).then_some((copy, files))
}

/// The whole copies, newest first.
pub fn list(place: &Place) -> Vec<Copy> {
    let mut copies: Vec<Copy> = std::fs::read_dir(&place.copies)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().contains('.'))
        .filter_map(|e| read_info(&e.path()).map(|(copy, _)| copy))
        .collect();
    copies.sort_by(|a, b| b.name.cmp(&a.name));
    copies
}

/// Makes a copy of the saves as they are now.
pub fn make(place: &Place, kind: Kind, program: &str, _alone: &Alone) -> Result<Copy, Failed> {
    make_at(place, kind, program, now())
}

fn make_at(place: &Place, kind: Kind, program: &str, made: u64) -> Result<Copy, Failed> {
    let files = inventory(&place.title)?;
    if files.is_empty() {
        return Err(Failed::NothingToCopy);
    }
    std::fs::create_dir_all(&place.copies)?;
    let base = format!("{}-{}", stamp(made), kind.name());
    let name = (1u32..).map(|n| if n == 1 { base.clone() } else { format!("{base}-{n}") }).find(|n| !place.copies.join(n).exists());
    let name = name.expect("a free name");
    let staged = place.copies.join(format!("{name}.new"));
    if staged.exists() {
        std::fs::remove_dir_all(&staged)?;
    }
    std::fs::create_dir(&staged)?;
    step()?;
    copy_files(&place.title, &staged, &files)?;
    step()?;
    // The list is written last: a folder without it is no copy.
    put_file(&staged.join(INFO), info_text(kind, made, program, &files).as_bytes())?;
    step()?;
    let dir = place.copies.join(&name);
    move_dir(&staged, &dir)?;
    step()?;
    let (copy, _) = read_info(&dir).ok_or(Failed::CopyDamaged)?;
    tracing::info!(copy = %copy.name, files = copy.files, bytes = copy.bytes, "saves: a copy was made");
    Ok(copy)
}

/// Deletes the automatic copies past the bound, oldest first; the newest
/// automatic one and every copy the player made stay. Answers what went.
pub fn prune(place: &Place, _alone: &Alone) -> Vec<String> {
    let automatic: Vec<Copy> = list(place).into_iter().filter(|c| c.kind.automatic()).collect();
    let mut gone = Vec::new();
    let (mut kept, mut bytes) = (0usize, 0u64);
    for copy in automatic {
        if kept >= 1 && (kept >= AUTO_KEEP || bytes.saturating_add(copy.bytes) > AUTO_BYTES) {
            if remove(place, &copy.name).is_ok() {
                gone.push(copy.name);
            }
        } else {
            kept += 1;
            bytes += copy.bytes;
        }
    }
    gone
}

fn remove(place: &Place, name: &str) -> io::Result<()> {
    let dir = place.copies.join(name);
    let gone = place.copies.join(format!("{name}.gone"));
    move_dir(&dir, &gone)?;
    std::fs::remove_dir_all(&gone)
}

/// Deletes one copy because the player said so.
pub fn delete(place: &Place, name: &str, _alone: &Alone) -> Result<(), Failed> {
    if !list(place).iter().any(|c| c.name == name) {
        return Err(Failed::NoSuchCopy);
    }
    Ok(remove(place, name)?)
}

/// Before the game starts: when `program` is not the version that started it
/// last, the saves are copied first. Answers the copy it made.
pub fn before_new_version(place: &Place, program: &str, alone: &Alone) -> Result<Option<Copy>, Failed> {
    let file = place.copies.join(VERSION_FILE);
    if std::fs::read_to_string(&file).is_ok_and(|last| last.trim() == program) {
        return Ok(None);
    }
    let copy = match make(place, Kind::NewVersion, program, alone) {
        Ok(copy) => Some(copy),
        Err(Failed::NothingToCopy) => None,
        Err(e) => return Err(e),
    };
    std::fs::create_dir_all(&place.copies)?;
    durable::save(&file, program)?;
    prune(place, alone);
    Ok(copy)
}

/// Puts the copy `name` back in place of the saves. What is there now is
/// copied first (answered with the result). Whole or nothing: the new folders
/// are staged beside the live ones, a mark is written, and from the mark on
/// the work goes forward, here or at the next [`settle`].
pub fn restore(place: &Place, name: &str, program: &str, alone: &Alone) -> Result<Option<Copy>, Failed> {
    if name.is_empty() || name.contains(['.', '/', '\\', ':']) {
        return Err(Failed::NoSuchCopy);
    }
    settle(place, alone)?;
    let dir = place.copies.join(name);
    let (_, mut expected) = read_info(&dir).ok_or(Failed::NoSuchCopy)?;
    // copy.txt is a checklist, never a source of paths for staging. Use the same
    // walk as make_at so a copied manifest cannot redirect a read or write.
    expected.sort();
    let files = inventory(&dir)?;
    if files.is_empty() || files != expected {
        return Err(Failed::CopyDamaged);
    }
    let before = match make(place, Kind::BeforeRestore, program, alone) {
        Ok(copy) => Some(copy),
        Err(Failed::NothingToCopy) => None,
        Err(e) => return Err(e),
    };
    let done = stage_and_swap(place, &dir, &files);
    if done.is_err() {
        // Not at a cut of a test, which looks at the disk as a crash leaves it.
        #[cfg(not(test))]
        let _ = settle(place, alone);
    }
    done?;
    tracing::info!(copy = name, "saves: a copy was put back");
    prune(place, alone);
    Ok(before)
}

fn stage_and_swap(place: &Place, copy: &Path, files: &[(PathBuf, u64)]) -> io::Result<()> {
    std::fs::create_dir_all(&place.title)?;
    let parts: Vec<&str> = PARTS.into_iter().filter(|part| files.iter().any(|(f, _)| f.starts_with(part))).collect();
    for part in &parts {
        let own: Vec<(PathBuf, u64)> = files.iter().filter(|(f, _)| f.starts_with(part)).map(|(f, len)| (f.strip_prefix(part).expect("under the part").to_owned(), *len)).collect();
        let staged = place.title.join(format!("{part}.{STAGED}"));
        std::fs::create_dir(&staged)?;
        copy_files(&copy.join(part), &staged, &own)?;
        step()?;
    }
    durable::save(&place.title.join(MARK), parts.join("\n"))?;
    step()?;
    forward(place)
}

/// From the mark on: each staged folder takes the place of the live one.
fn forward(place: &Place) -> io::Result<()> {
    let mark = place.title.join(MARK);
    let parts = std::fs::read_to_string(&mark)?;
    for part in parts.lines().filter(|part| PARTS.contains(part)) {
        let (live, staged, before) = (place.title.join(part), place.title.join(format!("{part}.{STAGED}")), place.title.join(format!("{part}.{BEFORE}")));
        if !real_dir(&staged) {
            // Done before a cut.
            continue;
        }
        if real_dir(&live) {
            if real_dir(&before) {
                std::fs::remove_dir_all(&before)?;
            }
            move_dir(&live, &before)?;
            step()?;
        }
        move_dir(&staged, &live)?;
        step()?;
    }
    std::fs::remove_file(&mark)?;
    step()?;
    clean(place)
}

/// Takes away what a finished or a never marked restore left.
fn clean(place: &Place) -> io::Result<()> {
    for part in PARTS {
        let (live, staged, before) = (place.title.join(part), place.title.join(format!("{part}.{STAGED}")), place.title.join(format!("{part}.{BEFORE}")));
        if real_dir(&staged) {
            std::fs::remove_dir_all(&staged)?;
        }
        if real_dir(&before) {
            if real_dir(&live) {
                std::fs::remove_dir_all(&before)?;
            } else {
                move_dir(&before, &live)?;
            }
        }
    }
    Ok(())
}

/// Ends what a crash cut: a marked restore goes forward, an unmarked one is
/// taken away, a copy never finished is removed. Before the game starts and
/// before every change here.
pub fn settle(place: &Place, _alone: &Alone) -> Result<(), Failed> {
    if place.title.join(MARK).is_file() {
        forward(place)?;
    } else if real_dir(&place.title) {
        clean(place)?;
    }
    for entry in std::fs::read_dir(&place.copies).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.ends_with(".new") || name.ends_with(".gone") {
            std::fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}
