// VINT, 2026-12-30. Original RPF and TTPF files are the only payload source.
//! One checked catalog, shared by the title's reads and DirectStorage. Keep
//! the files open with read sharing through play, so an update cannot replace
//! a stamped source underneath its reads. No per-piece conversion or index.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_cache::{AssetStore, Identity};
use enginehook_contract::progress::{Signal, note};
use enginehook_contract::refusal::Refusal;
use enginehook_formats::rpf9::walk;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use super::{convert, facts, pieces};
use super::convert::{ARCHIVE_IO, CANCELLED, STAMP, STAMP_WRITE};
use crate::dstorage::texture_store::{stamp, stored};

// VINT, 2026-12-31. Optional validation without a cache or graphics device.
#[path = "verify.rs"]
pub mod verify;

pub const KIND: &str = "direct";
const VERSION: &str = "direct-facts-1";
const CHANGED: Refusal = Refusal::new("direct-archives-changed");
const INCOMPLETE: Refusal = Refusal::new("direct-facts-incomplete");
const RANGE: Refusal = Refusal::new("direct-read-out-of-range");

fn identity() -> Identity {
    Identity { image_hash: String::new(), producer: "vint-direct".into(), producer_version: VERSION.into() }
}

struct Source {
    path: PathBuf,
    relative: String,
    len: u64,
    written: u64,
    rpf: bool,
    file: Option<File>,
    gpu: OnceLock<Result<u32, Refusal>>,
}

struct Catalog(BTreeMap<u64, Source>);

impl Catalog {
    fn scan(root: &Path, hold: bool) -> Result<Self, Refusal> {
        let mut sources = BTreeMap::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).map_err(|_| ARCHIVE_IO)? {
                let entry = entry.map_err(|_| ARCHIVE_IO)?;
                let kind = entry.file_type().map_err(|_| ARCHIVE_IO)?;
                let path = entry.path();
                if kind.is_dir() {
                    pending.push(path);
                    continue;
                }
                let ext = path.extension().unwrap_or_default();
                let rpf = ext.eq_ignore_ascii_case("rpf");
                if !rpf && !ext.eq_ignore_ascii_case("ttpf") {
                    continue;
                }
                if !kind.is_file() { return Err(ARCHIVE_IO); }
                let wide = crate::dstorage::texture_store::walk::relative(root, &path).ok_or(ARCHIVE_IO)?;
                let relative = String::from_utf16(&wide).map_err(|_| ARCHIVE_IO)?;
                let file = hold.then(|| File::options().read(true).share_mode(FILE_SHARE_READ).open(&path))
                    .transpose().map_err(|_| ARCHIVE_IO).inspect_err(|_| tracing::error!(%relative, "direct: cannot hold source for reading"))?;
                let metadata = match &file {
                    Some(file) => file.metadata(),
                    None => entry.metadata(),
                }.map_err(|_| ARCHIVE_IO)?;
                let len = metadata.len();
                let written = metadata.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .and_then(|t| u64::try_from(t.as_nanos()).ok()).ok_or(ARCHIVE_IO)?;
                let id = stored::archive_identity(&wide, len, written);
                let source = Source { path, relative, len, written, rpf, file, gpu: OnceLock::new() };
                if len == 0 || sources.insert(id, source).is_some() { return Err(CHANGED); }
            }
        }
        if !sources.values().any(|s| s.rpf) || !sources.values().any(|s| !s.rpf) {
            return Err(INCOMPLETE);
        }
        Ok(Self(sources))
    }

    fn stamp(&self, image: &str) -> Result<String, Refusal> {
        let rules = convert::rules_line(&crate::streamed_chunks::store_file_types()?);
        let mut out = format!("version {VERSION}\nimage {image}\n{rules}\n");
        for (id, src) in &self.0 {
            let kind = if src.rpf { "archive" } else { "store" };
            out.push_str(&format!("{kind} {id:016x} {} {} {}\n", src.len, src.written, src.relative));
        }
        Ok(out)
    }

    fn archives(&self) -> Vec<u64> {
        self.0.iter().filter_map(|(&id, src)| src.rpf.then_some(id)).collect()
    }

    fn source(&self, id: u64, offset: u64, len: u32) -> Result<&Source, Refusal> {
        let src = self.0.get(&id).ok_or(CHANGED)?;
        if len == 0 || offset.checked_add(u64::from(len)).is_none_or(|end| end > src.len) {
            return Err(RANGE);
        }
        Ok(src)
    }
}

pub fn current_stamp(title_dir: &Path, image_hash: &str) -> Result<String, Refusal> {
    Catalog::scan(title_dir, false)?.stamp(image_hash)
}

/// Directory belonging to this version, including a side generation.
pub fn active_dir(cache_root: &Path) -> Result<PathBuf, Refusal> {
    enginehook_cache::kind_dir(cache_root, KIND, &identity())
}

fn matches_stamp(dir: &Path, stamp: &str) -> bool {
    fs::read_to_string(dir.join(STAMP)).is_ok_and(|text| text == stamp)
}

/// An unrecognized identity must not be opened for play. Preparing a cache
/// generation with an unreadable identity can clear its directory.
fn stamped_dir(cache_root: &Path, stamp: &str) -> Option<PathBuf> {
    let dir = enginehook_cache::current_dir(cache_root, KIND, &identity()).ok()??;
    (matches_stamp(&dir, stamp) && AssetStore::finished_stamped(cache_root, KIND, &identity())).then_some(dir)
}

/// Read-only launcher check. Decode the same records as play: a checksum
/// alone cannot establish that the packed BVH table is usable.
pub fn finished(cache_root: &Path, stamp: &str) -> bool {
    let Some(dir) = stamped_dir(cache_root, stamp) else { return false };
    let Ok(store) = AssetStore::open_inspect(&dir) else { return false };
    let ids = stamp.lines()
        .filter_map(|line| line.strip_prefix("archive "))
        .map(|line| u64::from_str_radix(line.split_once(' ')?.0, 16).ok())
        .collect::<Option<Vec<_>>>();
    // Inspection holds no writer lock. A preparation starting during the
    // table walk removes the completion stamp before replacing any entries.
    store.stamped()
        && ids.is_some_and(|ids| !ids.is_empty() && ids.len() == store.len() && facts::load(&store, ids).is_ok())
        && matches_stamp(&dir, stamp)
}

/// Walk the nested archive indexes. Only packed acceleration structures
/// need any data bytes. Each completed archive is reusable after cancellation.
pub fn prepare(cache_root: &Path, title_dir: &Path, image: &[u8], image_hash: &str, threads: usize, cancel: &AtomicBool, progress: convert::Progress<'_>) -> Result<String, Refusal> {
    let catalog = Catalog::scan(title_dir, true)?;
    let text = catalog.stamp(image_hash)?;
    if cancel.load(Ordering::Relaxed) { return Err(CANCELLED); }
    if finished(cache_root, &text) { return Ok(text); }
    let keys = super::rpf9_keys::material(image, image_hash)?;
    let types = crate::streamed_chunks::store_file_types()?;
    let archives = catalog.archives();
    let store = AssetStore::open_write(cache_root, KIND, &identity())?;
    let path = store.dir().join(STAMP);
    stamp::remove(&path).map_err(|_| STAMP_WRITE)?;
    for (key, _) in store.entries()? {
        if !archives.iter().any(|&id| pieces::facts_key(id) == key) {
            store.drop_wait(key)?;
        }
    }
    for (index, &id) in archives.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) { return Err(CANCELLED); }
        let src = &catalog.0[&id];
        let file = src.file.as_ref().ok_or(ARCHIVE_IO)?;
        let report = |done, total| progress(&src.relative, index, archives.len(), done, total);
        report(0, 0);
        let mut packed = Vec::new();
        let mut read = |at, buf: &mut [u8]| {
            if cancel.load(Ordering::Relaxed) { return Err(walk::READ); }
            convert::read_exact_at(file, at, buf).map_err(|_| walk::READ)?;
            note(Signal::Convert);
            Ok(())
        };
        walk::walk(&mut read, &keys, src.len, 0, 0, &mut walk::Census::default(), &mut |piece| {
            if facts::facts_only(&piece, &types) { facts::group(&mut packed, piece); }
        }).map_err(|e| if cancel.load(Ordering::Relaxed) { CANCELLED } else { Refusal::new(e.0) })
            .inspect_err(|&r| {
                if r != CANCELLED {
                    tracing::error!(archive = %src.relative, refusal = r.name(), "direct: archive index walk failed");
                }
            })?;
        if facts::kept(&store, id, &packed).is_none() {
            facts::convert(&store, file, id, &packed, threads.max(1), cancel, &report)
                .inspect_err(|&r| {
                    if r != CANCELLED {
                        tracing::error!(archive = %src.relative, refusal = r.name(), "direct: failed to extract acceleration structure facts");
                    }
                })?;
        }
        let total = packed.len().max(1) as u64;
        report(total, total);
    }
    if cancel.load(Ordering::Relaxed) { return Err(CANCELLED); }
    store.finish()?;
    if current_stamp(title_dir, image_hash)? != text { return Err(CHANGED); }
    enginehook_cache::records::write_atomic(&path, text.as_bytes()).map_err(|_| STAMP_WRITE)?;
    Ok(text)
}

struct Installed {
    catalog: Catalog,
    _store: AssetStore,
}

static INSTALLED: OnceLock<Installed> = OnceLock::new();

pub fn install(cache_root: &Path, title_dir: &Path, stamp: &str) -> Result<(), Refusal> {
    if installed() || pieces::store().is_some() { return Err(pieces::INSTALLED_TWICE); }
    let image = stamp.lines().nth(1).and_then(|s| s.strip_prefix("image ")).ok_or(INCOMPLETE)?;
    let catalog = Catalog::scan(title_dir, true)?;
    if catalog.stamp(image)? != stamp { return Err(CHANGED); }
    let dir = stamped_dir(cache_root, stamp).ok_or(INCOMPLETE)?;
    let store = AssetStore::open_read_exact(cache_root, KIND, &identity())?;
    // Recheck the generation under the play lock. Read each payload once,
    // from the exact store whose tables will remain installed.
    let archives = catalog.archives();
    if store.dir() != dir || !store.stamped() || store.len() != archives.len() || !matches_stamp(&dir, stamp) {
        return Err(INCOMPLETE);
    }
    let table = facts::read(&store, archives).inspect_err(|_| {
        let _ = stamp::remove(&store.dir().join(STAMP));
    })?;
    crate::packed_bvh::set_table(table)?;
    INSTALLED.set(Installed { catalog, _store: store }).map_err(|_| pieces::INSTALLED_TWICE)
}

pub fn installed() -> bool { INSTALLED.get().is_some() }

pub fn report_failure(id: u64, offset: u64, refusal: Refusal) {
    if let Some(state) = INSTALLED.get() {
        let archive = state.catalog.0.get(&id).map_or("unlisted", |s| s.relative.as_str());
        tracing::error!(archive, id, offset, refusal = refusal.name(), "direct: source read failed");
    }
}

fn source(id: u64, offset: u64, len: u32) -> Result<&'static Source, Refusal> {
    INSTALLED.get().ok_or(pieces::NOT_INSTALLED)?.catalog.source(id, offset, len)
}

pub fn archive(id: u64, offset: u64, len: u32) -> Result<&'static Path, Refusal> {
    Ok(&source(id, offset, len).inspect_err(|&r| report_failure(id, offset, r))?.path)
}

pub(super) fn piece(id: u64, offset: u64, len: u32) -> Result<(), Refusal> {
    if !source(id, offset, len)?.rpf { return Err(CHANGED); }
    Ok(())
}

// VINT, 2026-12-31. The catalog holds this file for all pending workers.
pub(in crate::dstorage) fn texture(id: u64, offset: u64, len: u32) -> Result<&'static File, Refusal> {
    let src = source(id, offset, len)?;
    if src.rpf { return Err(CHANGED); }
    src.file.as_ref().ok_or(ARCHIVE_IO)
}

pub(super) fn gpu_file(id: u64, offset: u64, len: u32, open: impl FnOnce(&Path) -> Result<u32, Refusal>) -> Result<u32, Refusal> {
    let src = source(id, offset, len)?;
    if !src.rpf { return Err(CHANGED); }
    *src.gpu.get_or_init(|| open(&src.path))
}

#[cfg(test)]
#[path = "tests_direct.rs"]
mod tests;
