//! The stamp of a finished texture conversion: the boot converts
//! every streamed texture before the title starts when the stamp does not
//! match, and play opens the `assets` store only under a matching stamp.
//!
//! - Text: the converter version and how mips are grouped into units
//!   ([`GROUPING`]), the title image's BLAKE3 (a new image
//!   walks every store again, since play's reads may key differently; the
//!   store itself is content-keyed and kept, [`super::stored::identity`])
//!   and every `.ttpf` store under the title folder with
//!   its archive identity ([`super::stored::file_identity_under`]: the
//!   identity the keys carry). The check reads file metadata only.
//! - Incremental: a store an earlier stamp of the same version and image
//!   lists with the same identity is not walked again
//!   ([`converted_before`]); a stored unit is never rebuilt.
//! - Dead bytes of the `assets` store are reclaimed by the compaction pass
//!   after the stamp ([`compact`], the same pass as the `pieces` store's).
//! - A play miss ([`invalidate`]) marks the stamp stale before its stop, so
//!   the next boot converts again, the missed record (listed) included.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use enginehook_cache::{AssetStore, CACHE_ENTRY_CORRUPT, CACHE_STORE_CORRUPT, CACHE_STORE_LENGTH};
use enginehook_cache::records::write_atomic;
use enginehook_contract::refusal::Refusal;

use super::stored::{CONVERTER_VERSION, file_identity_under};
use super::units::GROUPING;

/// Stamp file in the `assets` folder, written after its final manifest.
pub const STAMP: &str = "complete.stamp";
/// The cache folder kind of the texture store.
pub const STORE_KIND: &str = "assets";

/// Play's install found no finished conversion for this boot's stamp.
pub const INCOMPLETE: Refusal = Refusal::new("stored-texture-incomplete");
/// The boot recorded no stamp before the device was made.
pub const NO_STAMP: Refusal = Refusal::new("stored-texture-no-stamp");
pub const STAMP_WRITE: Refusal = Refusal::new("stored-texture-stamp-write");
pub const STAMP_TWICE: Refusal = Refusal::new("stored-texture-stamp-twice");

/// One `.ttpf` store: its path under the title folder and its identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreId {
    pub relative: String,
    pub identity: u64,
}

/// Every `.ttpf` store under `title_dir` with its identity, sorted by path.
pub fn stores(title_dir: &Path) -> Vec<StoreId> {
    use std::os::windows::ffi::OsStrExt;
    let root: Vec<u16> = title_dir.as_os_str().encode_wide().collect();
    super::walk::stores(title_dir)
        .into_iter()
        .map(|path| {
            let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
            let relative = super::walk::relative(title_dir, &path).map(|w| String::from_utf16_lossy(&w)).unwrap_or_default();
            StoreId { relative, identity: file_identity_under(&root, &wide) }
        })
        .collect()
}

/// The conversion's version. Another grouping walks every store again and
/// converts only the units it does not share with the last one.
pub fn version() -> String {
    format!("{CONVERTER_VERSION} {GROUPING}")
}

/// The stamp's first line.
fn version_line() -> String {
    format!("version {}", version())
}

/// The stamp text of a finished conversion of `stores` for the image
/// `image_hash` (pure).
pub fn stamp_text(image_hash: &str, stores: &[StoreId]) -> String {
    let mut s = format!("{}\nimage {image_hash}\n", version_line());
    for store in stores {
        s.push_str(&format!("store {:016x} {}\n", store.identity, store.relative));
    }
    s
}

/// The stamp of the current stores under `title_dir` (the boot's check).
pub fn current_stamp(title_dir: &Path, image_hash: &str) -> String {
    stamp_text(image_hash, &stores(title_dir))
}

/// Whether the `assets` store's manifest records dead bytes past the
/// default threshold, or records none yet (one header read).
pub fn compaction_wanted(cache_root: &Path) -> bool {
    enginehook_cache::AssetStore::dead(cache_root, STORE_KIND, &super::stored::identity()).wants_pass(&enginehook_cache::Compaction::default())
}

/// The compaction pass of the `assets` store
/// ([`enginehook_cache::AssetStore::compact`]), after the conversion closed
/// it; a set `cancel` is `cache-compact-cancelled`, the store valid.
pub fn compact(cache_root: &Path, cancel: &std::sync::atomic::AtomicBool, progress: &(dyn Fn(u64, u64) + Sync)) -> Result<enginehook_cache::Compacted, Refusal> {
    let policy = enginehook_cache::Compaction::default();
    super::stored::adopt_earlier(cache_root)?;
    enginehook_cache::AssetStore::compact(cache_root, STORE_KIND, &super::stored::identity(), &policy, cancel, progress)
}

/// The folder of this converter version's `assets` store.
pub fn store_dir(cache_root: &Path) -> Result<PathBuf, Refusal> {
    enginehook_cache::kind_dir(cache_root, STORE_KIND, &super::stored::identity())
}

fn stamp_path(cache_root: &Path) -> Result<PathBuf, Refusal> {
    Ok(store_dir(cache_root)?.join(STAMP))
}

/// The stamp text on disk.
fn stamp_on_disk(cache_root: &Path) -> Option<String> {
    std::fs::read_to_string(stamp_path(cache_root).ok()?).ok()
}

/// Removes the stores of older converter versions once a conversion finished
/// ([`enginehook_cache::AssetStore::evict_older`]): this one and the one used
/// just before always stay, others within [`OLDER_PERCENT`].
pub fn evict_older(cache_root: &Path) -> Result<enginehook_cache::Evicted, Refusal> {
    enginehook_cache::AssetStore::evict_older(cache_root, STORE_KIND, &super::stored::identity(), OLDER_PERCENT)
}

/// What the stores of other converter versions may hold beside a finished
/// one, in percent of its bytes. Tens of GB each: one whole older store and
/// partial ones, not two whole ones. Used for `pieces` too.
pub(in crate::dstorage) const OLDER_PERCENT: u64 = 150;

/// Whether the store holds a finished conversion with exactly `stamp`.
pub fn stamp_matches(cache_root: &Path, stamp: &str) -> bool {
    stamp_on_disk(cache_root).is_some_and(|have| have == stamp)
}

/// Whether nothing is left to convert under `stamp`: it is the one on disk
/// and the store it speaks of is there, whole.
pub fn finished(cache_root: &Path, stamp: &str) -> bool {
    stamp_matches(cache_root, stamp) && AssetStore::finished(cache_root, STORE_KIND, &super::stored::identity())
}

/// Which of the `unchanged` stores the open `cache` still holds: none when it
/// starts empty or its open took damaged payloads out
/// ([`AssetStore::damaged`]), and then its stamp goes too (not in a dry run):
/// it lists what the store no longer holds.
pub(super) fn spared<'a>(cache_root: &Path, cache: &AssetStore, unchanged: &'a [u64], dry: bool) -> Result<&'a [u64], Refusal> {
    if !cache.is_empty() && cache.damaged() == 0 {
        return Ok(unchanged);
    }
    if !dry {
        remove(&stamp_path(cache_root)?).map_err(|_| STAMP_WRITE)?;
    }
    Ok(&[])
}

/// What the conversion shows while a store is opened for writing after a
/// session that did not end: every payload of `store` is read once
/// ([`enginehook_cache::Recheck`]). `progress` gets megabytes.
pub(in crate::dstorage) fn rechecked(store: &str, e: enginehook_cache::Recheck, progress: &dyn Fn(&str, usize, usize, u64, u64)) {
    use enginehook_cache::Recheck;
    const NAME: &str = "checking the store after an interrupted conversion";
    let gib = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
    match e {
        Recheck::Begin { entries, bytes } => {
            println!("prewarm        {store}: the last conversion did not end, checking {entries} units, {:.1} GiB", gib(bytes));
            progress(NAME, 0, 1, 0, bytes >> 20);
        }
        Recheck::Read { bytes, of, .. } => progress(NAME, 0, 1, bytes >> 20, of >> 20),
        Recheck::Done { entries, bytes, damaged, secs } => {
            println!("prewarm        {store}: checked {entries} units, {:.1} GiB in {secs:.0} s: {damaged} damaged, converted again", gib(bytes));
            tracing::info!(store, entries, bytes, damaged, secs, "conversion: the store was checked after a writing session that did not end");
        }
    }
}

/// Removes the stamp at `path`; none there is no failure.
pub(in crate::dstorage) fn remove(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Play's open of the finished store, stopped at `refusal`: when that says the
/// store is damaged, the stamp at `path` goes, so the next start converts
/// again instead of stopping there for ever. [`finished`] does not read the
/// records: play reads them all, and a healthy start would read them twice.
pub(in crate::dstorage) fn forget_damaged(path: Result<PathBuf, Refusal>, refusal: Refusal) {
    let damaged = [CACHE_STORE_CORRUPT, CACHE_STORE_LENGTH, CACHE_ENTRY_CORRUPT, crate::packed_bvh::table::TABLE];
    if damaged.contains(&refusal)
        && let Ok(path) = path
    {
        let forgotten = remove(&path).is_ok();
        tracing::warn!(refusal = refusal.name(), store = %path.display(), forgotten, "conversion: a finished store is damaged; the next start converts it again");
    }
}

/// Opens the finished store for play; a damaged one is converted again at the
/// next start ([`forget_damaged`]).
pub(super) fn open_store(cache_root: &Path) -> Result<AssetStore, Refusal> {
    AssetStore::open_read(cache_root, STORE_KIND, &super::stored::identity()).inspect_err(|&r| forget_damaged(stamp_path(cache_root), r))
}

/// The store identities an earlier finished stamp of this converter
/// version and image lists (pure): the stores not walked again.
pub fn converted_before(text: &str, image_hash: &str) -> Vec<u64> {
    let mut lines = text.lines();
    if lines.next() != Some(&version_line()) || lines.next() != Some(&format!("image {image_hash}")) {
        return Vec::new();
    }
    lines.filter_map(|l| l.strip_prefix("store ")).filter_map(|l| u64::from_str_radix(l.split(' ').next()?, 16).ok()).collect()
}

/// [`converted_before`] of the stamp on disk (none: nothing).
pub fn previous(cache_root: &Path, image_hash: &str) -> Vec<u64> {
    stamp_on_disk(cache_root).map(|t| converted_before(&t, image_hash)).unwrap_or_default()
}

/// Writes `stamp` (after the store's final manifest). A power loss leaves the
/// stamp before it or this one, never a cut one, which would have every store
/// walked again.
pub fn write(cache_root: &Path, stamp: &str) -> Result<(), Refusal> {
    write_atomic(&stamp_path(cache_root)?, stamp.as_bytes()).map_err(|_| STAMP_WRITE)
}

/// Marks the stamp stale (a play miss, before its stop): it no longer
/// matches, so the next boot converts again (the missed record is listed),
/// while its store lines still spare the walk of the unchanged stores. A
/// missing stamp stays missing.
pub fn invalidate(cache_root: &Path) {
    use std::io::Write;
    if let Ok(path) = stamp_path(cache_root)
        && let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(path)
    {
        let _ = f.write_all(MISSED);
    }
}

/// The line a play miss appends.
const MISSED: &[u8] = b"missed\n";

static EXPECTED: OnceLock<String> = OnceLock::new();

/// The boot records the stamp its conversion ended with; play's install
/// ([`super::stored::install`]) opens the store only under it.
pub fn set_expected(stamp: String) -> Result<(), Refusal> {
    EXPECTED.set(stamp).map_err(|_| STAMP_TWICE)
}

/// Play's install check: the stamp the boot recorded is the one on disk.
pub fn check_installed(cache_root: &Path) -> Result<(), Refusal> {
    let expected = EXPECTED.get().ok_or(NO_STAMP)?;
    if stamp_matches(cache_root, expected) { Ok(()) } else { Err(INCOMPLETE) }
}

#[cfg(test)]
#[path = "tests_stamp.rs"]
mod tests;
