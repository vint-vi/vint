use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use xxhash_rust::xxh3::xxh3_64;

/// The most new bytes one version takes.
pub const MAX_UPDATE: usize = 16 << 20;
/// The file of a version that names its container and its blobs.
pub const MANIFEST: &str = "manifest";
/// How much of a container's name its folder shows.
const READABLE: usize = 100;

pub static SAVES: Mutex<()> = Mutex::new(());

pub fn saves_lock() -> std::sync::MutexGuard<'static, ()> {
    SAVES.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn file_name(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn decode(file: &str) -> Option<String> {
    if file.contains('.') {
        return None;
    }
    let mut out = Vec::new();
    let mut bytes = file.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

pub fn container_dir(root: &Path, name: &str) -> PathBuf {
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    let mut readable = file_name(name);
    readable.truncate(READABLE);
    root.join(format!("{readable}~{hash:016x}"))
}

pub fn valid_container(name: &str) -> bool {
    let (path, file) = name.rsplit_once('/').unwrap_or(("", name));
    name.len() <= 256
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'/')
        && !file.is_empty()
        && !file.ends_with('.')
        && !file.contains("..")
        && file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub struct Version {
    pub dir: PathBuf,
    pub highest: u64,
    pub name: String,
    pub display: String,
    pub blobs: Vec<String>,
    /// The hash of each blob as it was written; [`NO_HASH`] where none is known.
    pub hashes: Vec<u64>,
}

impl Version {
    pub fn blob(&self, i: usize) -> PathBuf {
        self.dir.join(i.to_string())
    }

    pub fn sizes(&self) -> Vec<(String, u64)> {
        let size = |i| std::fs::metadata(self.blob(i)).map_or(0, |m| m.len());
        let blobs = self.blobs.iter().enumerate();
        blobs.map(|(i, n)| (n.clone(), size(i))).collect()
    }
}

pub fn manifest(name: &str, display: &str, blobs: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for s in [name, display].into_iter().chain(blobs.iter().copied()) {
        out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }
    out
}

pub fn parse_manifest(bytes: &[u8]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let (len, tail) = rest.split_first_chunk::<4>()?;
        let len = u32::from_le_bytes(*len) as usize;
        out.push(String::from_utf8(tail.get(..len)?.to_vec()).ok()?);
        rest = &tail[len..];
    }
    (out.len() >= 2).then_some(out)
}

/// Beside the manifest since 27 Dec 2026: what each blob was when it was
/// written. A file of its own, so that the manifest stays as every version of
/// the program reads it, and a save without this file opens as before.
pub const CHECK: &str = "check";
const CHECK_HEAD: &[u8; 8] = b"EHSAVE1\n";
/// A blob kept from a save without [`CHECK`]: only its length is known.
pub const NO_HASH: u64 = 0;

/// The head, length and hash of each blob, and the hash of all that: a file
/// the disk did not keep whole says nothing, rather than against a good save.
pub fn check(blobs: &[(u64, u64)]) -> Vec<u8> {
    let mut out = CHECK_HEAD.to_vec();
    for (len, hash) in blobs {
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&hash.to_le_bytes());
    }
    out.extend_from_slice(&xxh3_64(&out).to_le_bytes());
    out
}

pub fn parse_check(bytes: &[u8], blobs: usize) -> Option<Vec<(u64, u64)>> {
    let (body, own) = bytes.split_last_chunk::<8>()?;
    let entries = body.strip_prefix(CHECK_HEAD)?;
    if xxh3_64(body) != u64::from_le_bytes(*own) || entries.len() != blobs * 16 {
        return None;
    }
    let word = |b: &[u8]| u64::from_le_bytes(b.try_into().expect("8 bytes"));
    Some(entries.chunks_exact(16).map(|e| (word(&e[..8]), word(&e[8..]))).collect())
}

pub fn version_number(file: &str) -> Option<u64> {
    let n = file.strip_prefix('v')?.parse::<u64>().ok()?;
    (n > 0 && format!("v{n}") == file).then_some(n)
}

/// A version as its folder has it: name, display name, blobs and their hashes.
type Loaded = (String, String, Vec<String>, Vec<u64>);

/// `None`: not a whole version of this container.
fn load(dir: &Path) -> std::io::Result<Option<Loaded>> {
    let bytes = match std::fs::read(dir.join(MANIFEST)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let Some(mut names) = parse_manifest(&bytes) else {
        return Ok(None);
    };
    let blobs = names.split_off(2);
    // A check that cannot be read says nothing about the save.
    let check = std::fs::read(dir.join(CHECK)).ok().and_then(|bytes| parse_check(&bytes, blobs.len()));
    for i in 0..blobs.len() {
        match std::fs::metadata(dir.join(i.to_string())) {
            Ok(info) if info.is_file() => {
                if let Some(written) = check.as_ref().map(|c| c[i].0).filter(|&len| len > info.len()) {
                    tracing::warn!(dir = %dir.display(), blob = i, written, found = info.len(), "game save: a file of this version is cut");
                    return Ok(None);
                }
            }
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    let [name, display] = <[String; 2]>::try_from(names).expect("two names, checked by the parser");
    // A version of another container (or of none: a manifest of zeros has
    // empty names) must not stand in for this one's last save.
    let own = dir.parent().is_some_and(|folder| folder.file_name() == container_dir(folder, &name).file_name());
    let hashes = check.map_or_else(|| vec![NO_HASH; blobs.len()], |c| c.into_iter().map(|(_, hash)| hash).collect());
    Ok(own.then_some((name, display, blobs, hashes)))
}

pub fn current(dir: &Path) -> std::io::Result<Option<Version>> {
    let mut committed = Vec::new();
    let mut highest = 0;
    for entry in std::fs::read_dir(dir)?.flatten() {
        let file = entry.file_name();
        let file = file.to_string_lossy();
        if file.ends_with(".new") {
            if let Err(e) = std::fs::remove_dir_all(entry.path()) {
                tracing::debug!(dir = %entry.path().display(), %e, "an unfinished save version stays for now");
            }
        } else if let Some(n) = version_number(&file) {
            highest = highest.max(n);
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                committed.push(n);
            }
        }
    }
    committed.sort_unstable_by(|a, b| b.cmp(a));
    if highest == 0 {
        return Ok(None);
    }
    for (at, &number) in committed.iter().enumerate() {
        let version = dir.join(format!("v{number}"));
        let Some((name, display, blobs, hashes)) = load(&version)? else {
            continue;
        };
        for old in &committed[at + 1..] {
            let path = dir.join(format!("v{old}"));
            if let Err(e) = std::fs::remove_dir_all(&path) {
                tracing::info!(dir = %path.display(), %e, "an older save version stays for now; it goes at a later save");
            }
        }
        return Ok(Some(Version {
            dir: version,
            highest,
            name,
            display,
            blobs,
            hashes,
        }));
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "no complete save version found",
    ))
}

/// The whole version of `name` now. A file another program holds is waited for,
/// as when a save is written.
pub fn current_named(dir: &Path, name: &str) -> std::io::Result<Option<Version>> {
    match while_held(|| current(dir)) {
        Ok(v) => Ok(v.filter(|v| v.name == name)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) if is_damaged(&e) => {
            tell_damaged(dir);
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// No version of the container is whole. Not a file that is held or cannot be
/// read for now: those keep the host's own error.
pub fn is_damaged(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::InvalidData && e.raw_os_error().is_none()
}

/// Says once per run that a container is damaged.
fn tell_damaged(dir: &Path) {
    static TOLD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if !told.iter().any(|d| d == dir) {
        told.push(dir.to_owned());
        tracing::warn!(dir = %dir.display(), "game save: no whole version of this save is left, it counts as empty; its files stay");
    }
}

/// The version a new one follows. A damaged container is moved aside, never
/// deleted, and the save begins a new one: else every later save of that slot
/// would be refused.
pub fn to_replace(dir: &Path) -> std::io::Result<Option<Version>> {
    match while_held(|| current(dir)) {
        // The game and import both commit highest + 1. Keep the last
        // readable version intact even if a stray folder exhausted the range.
        Ok(Some(version)) if version.highest == u64::MAX => {
            Err(std::io::Error::other("no save version number remains"))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) if is_damaged(&e) => {
            let aside = (1u32..).map(|n| dir.with_extension(format!("damaged-{n}"))).find(|to| !to.exists());
            let aside = aside.expect("a free number");
            while_held(|| std::fs::rename(dir, &aside))?;
            tracing::warn!(from = %dir.display(), to = %aside.display(), "game save: a damaged save was moved aside, a new one begins");
            Ok(None)
        }
        result => result,
    }
}

/// Waits between tries at a file another program holds, about 1.7 s in all.
const HELD_WAITS_MS: [u64; 7] = [10, 20, 50, 100, 250, 500, 750];

/// `run` again while the host answers that another program holds a file (a
/// virus scanner or the search indexer: access denied, sharing or lock
/// violation). Any other answer is the result.
pub fn while_held<T>(mut run: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    for wait in HELD_WAITS_MS {
        match run() {
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                tracing::info!(%e, wait, "game save: a file is held by another program, tried again");
                std::thread::sleep(std::time::Duration::from_millis(wait));
            }
            result => return result,
        }
    }
    run()
}

/// One file of a copy or an import, on the disk before the call returns.
pub fn put_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(data)?;
    file.sync_all()
}

/// The one rename that puts a staged folder in its place, or moves one aside.
pub fn move_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    while_held(|| std::fs::rename(from, to))
}

/// Between two changes on the disk. The program does nothing here; a test
/// program has itself stopped at one of them ([`at_step`]).
pub fn step() {
    #[cfg(feature = "crash-points")]
    if let Some(run) = AT_STEP.get() {
        run();
    }
}

#[cfg(feature = "crash-points")]
static AT_STEP: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// What this test program runs at every [`step`] from now on.
#[cfg(feature = "crash-points")]
pub fn at_step(run: fn()) {
    let _ = AT_STEP.set(run);
}

pub enum Source<'a> {
    Data(&'a [u8]),
    /// A blob of the version before, with its hash.
    Kept(PathBuf, u64),
}

pub fn commit(
    dir: &Path,
    number: u64,
    name: &str,
    display: &str,
    blobs: &[(&str, Source<'_>)],
) -> std::io::Result<()> {
    let staged = dir.join(format!("v{number}.new"));
    let done = stage_and_rename(dir, &staged, number, name, display, blobs);
    if done.is_err() {
        // Half a version must not keep its bytes on a disk that is full; a
        // folder that stays is taken away by the next look at the container.
        let _ = std::fs::remove_dir_all(&staged);
    }
    done
}

fn stage_and_rename(
    dir: &Path,
    staged: &Path,
    number: u64,
    name: &str,
    display: &str,
    blobs: &[(&str, Source<'_>)],
) -> std::io::Result<()> {
    if staged.exists() {
        std::fs::remove_dir_all(staged)?;
    }
    std::fs::create_dir_all(staged)?;
    let mut written = Vec::with_capacity(blobs.len());
    for (i, (_, source)) in blobs.iter().enumerate() {
        let path = staged.join(i.to_string());
        match source {
            Source::Data(data) => {
                put_file(&path, data)?;
                written.push((data.len() as u64, xxh3_64(data)));
            }
            Source::Kept(from, hash) => {
                std::fs::hard_link(from, &path).or_else(|_| put_file(&path, &std::fs::read(from)?))?;
                written.push((std::fs::metadata(from)?.len(), *hash));
            }
        }
        step();
    }
    // Not flushed: one that a power cut takes says nothing about the save.
    std::fs::write(staged.join(CHECK), check(&written))?;
    let names: Vec<&str> = blobs.iter().map(|(n, _)| *n).collect();
    put_file(&staged.join(MANIFEST), &manifest(name, display, &names))?;
    step();
    std::fs::rename(staged, dir.join(format!("v{number}")))?;
    step();
    Ok(())
}

pub fn containers(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        let file = entry.file_name().to_string_lossy().into_owned();
        if !path.is_dir() {
            continue;
        }
        if file.ends_with(".gone") {
            let _ = std::fs::remove_dir_all(&path);
        } else if file.contains('.') {
            // Moved aside (`to_replace`): no container's folder has a dot.
        } else if file.contains('~') {
            match current(&path) {
                Ok(Some(v)) => out.push((v.name, path)),
                Err(e) if is_damaged(&e) => tell_damaged(&path),
                _ => {}
            }
        } else if let Some(name) = decode(&file)
            && let Some(dir) = migrate(root, &name, &path)
        {
            out.push((name, dir));
        }
    }
    out.sort();
    // A folder of the old layout whose conversion was done before is found
    // twice: as itself and as its conversion.
    out.dedup();
    out
}

pub fn migrate(root: &Path, name: &str, old: &Path) -> Option<PathBuf> {
    let dir = container_dir(root, name);
    let done = to_replace(&dir).ok()?.is_some();
    if !done {
        let display = match std::fs::read_to_string(old.join(".display")) {
            Ok(display) => display,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return None,
        };
        let mut blobs: Vec<(String, Vec<u8>)> = Vec::new();
        for e in std::fs::read_dir(old).ok()?.flatten() {
            let Some(blob) = e.file_name().to_str().and_then(decode) else {
                continue;
            };
            blobs.push((blob, std::fs::read(e.path()).ok()?));
        }
        blobs.sort();
        let sources: Vec<_> = blobs
            .iter()
            .map(|(n, d)| (n.as_str(), Source::Data(d)))
            .collect();
        commit(&dir, 1, name, &display, &sources).ok()?;
    }
    std::fs::remove_dir_all(old).ok()?;
    tracing::info!("game save moved to the versioned layout");
    Some(dir)
}

pub fn used_bytes(root: &Path) -> u64 {
    containers(root)
        .iter()
        .filter_map(|(name, dir)| current_named(dir, name).ok().flatten())
        .map(|v| v.sizes().iter().map(|(_, size)| size).sum::<u64>())
        .sum()
}
