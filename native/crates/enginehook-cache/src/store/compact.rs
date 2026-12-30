//! Compaction of the asset store: reclaims the dead bytes of the data file.
//!
//! A converter whose rule for a key changed supersedes its entry
//! ([`AssetStore::put_replace_wait`]); the old payload stays in the data file,
//! unreferenced. Every manifest counts those dead bytes in its header
//! ([`crate::table`]), so whether a compaction is due is one 64-byte read
//! ([`AssetStore::dead`]); a manifest written before the count existed is
//! counted from its records once, at the first pass that opens it.
//!
//! The compaction runs only in the conversion step (prewarm, the boot's
//! conversion window), after the conversion finished, under the kind's lock.
//! It works inside the data file, in rounds of four steps:
//!
//! 1. payloads from the end of the file are copied, verbatim, into dead
//!    ranges before the cut ([`plan`]), then the file is synced. No manifest
//!    names a dead range, so nothing that is named changes;
//! 2. the new manifest (same keys, checksums, kinds and lengths, new offsets,
//!    a shorter data file) replaces `store.manifest` atomically and is on the
//!    disk before the next step ([`enginehook_contract::durable::replace_landed`]): this
//!    rename is the commit;
//! 3. the file is cut at its last live byte.
//!
//! A round moves at most as many bytes as are dead and needs room for one
//! manifest, no second copy of the payloads. Another one follows only while
//! it frees more than the manifests it writes: for payloads larger than every
//! dead range the first round empties a range they fit.
//! What stays dead after the last round fits no payload; the manifest says
//! so ([`Dead::Left`]) and the next pass waits until the store changes.
//!
//! A crash, failure or cancel before the commit leaves the old manifest,
//! which names only bytes the pass did not touch; one after it leaves the new
//! manifest and a file longer than it names, which the next open cuts
//! ([`cut_leftover`]). A checkpoint left from before the final manifest would
//! name bytes the pass overwrites: it is removed first. Moved payloads share
//! sectors with live ones, as appended payloads always did: a write is taken
//! to change no byte beside it.
//!
//! The place of a payload does not matter to play: each is one request of
//! its own, and DirectStorage asks no alignment. Runs of neighbours are
//! still moved together where a range has room for them.
//!
//! Compaction is maintenance: its caller reports a failure and goes on with
//! the store, which stays valid.
//!
//! Sources (ideas, no code): moving the last pages into free ones, then
//! cutting the file: <https://www.sqlite.org/pragma.html#pragma_auto_vacuum>;
//! the order of flush and commit, and writes that keep the bytes beside them:
//! <https://www.sqlite.org/atomiccommit.html>; free space is reused only once
//! no reader's version names it:
//! <https://github.com/LMDB/lmdb/blob/mdb.master/libraries/liblmdb/lmdb.h>;
//! <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-flushfilebuffers>,
//! <https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-setendoffile>,
//! <https://github.com/microsoft/DirectStorage/blob/main/Docs/DeveloperGuidance.md>.

use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;

use enginehook_contract::progress::{DiskWork, Signal, note};
use enginehook_contract::refusal::Refusal;

use super::{AssetStore, CHECKPOINT, MANIFEST, MANIFEST_COPY, data_name, free_space, load, load_final, old_layout, read_exact_at, recheck, room, synced, write_final};
use crate::index::Entry;
use crate::key::Key;
use crate::manifest::{Identity, prepare_kind};
use crate::pack::write_some;
use crate::refusals::{CACHE_COMPACT_CANCELLED, CACHE_IO, CACHE_STORE_LENGTH};
use crate::table::{HEADER_LEN, Header, REC, Table, mark_packed, mark_stamped};

mod plan;
use plan::{Extent, Plan, make_room, plan};

/// One read covers at most this much (a single larger payload is read alone).
const WINDOW: u64 = 16 << 20;
/// Payloads to move closer than this are read together with the bytes
/// between them; a larger gap starts a new read.
const GAP: u64 = 1 << 18;
/// Threads that move payloads. Each has its own handle: the system runs the
/// calls on one handle one after another.
const MOVERS: usize = 4;
/// Rounds of one pass at most. The second one moves what the first made room
/// for; more are rare.
const ROUNDS: usize = 4;
/// Free space asked beyond the new manifest.
const MARGIN: u64 = 16 << 20;

/// When a compaction is due: more dead bytes than `min_permille` of the
/// data file, or at least `min_bytes` of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Compaction {
    pub min_permille: u64,
    pub min_bytes: u64,
}

impl Default for Compaction {
    /// More than 5% of the file, or 1 GiB.
    fn default() -> Self {
        Self { min_permille: 50, min_bytes: 1 << 30 }
    }
}

impl Compaction {
    /// Whether `dead` bytes of a data file of `data_len` bytes call for a
    /// compaction (pure).
    pub fn due(&self, dead: u64, data_len: u64) -> bool {
        dead > 0 && (dead >= self.min_bytes || u128::from(dead) * 1000 > u128::from(data_len) * u128::from(self.min_permille))
    }
}

/// What the header of a store's final manifest says about its dead bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dead {
    /// No finished store (no final manifest, or a damaged one).
    NoStore,
    /// A manifest written before the count existed: counted at the next pass.
    Unknown { data_len: u64 },
    Known { dead: u64, data_len: u64 },
    /// What a compaction could not reclaim: no pass until the store changes.
    Left { dead: u64, data_len: u64 },
}

impl Dead {
    /// Whether the conversion step must open the store for a compaction
    /// pass: a due count, or one not recorded yet.
    pub fn wants_pass(&self, policy: &Compaction) -> bool {
        match *self {
            Dead::NoStore | Dead::Left { .. } => false,
            Dead::Unknown { .. } => true,
            Dead::Known { dead, data_len } => policy.due(dead, data_len),
        }
    }
}

/// What a compaction pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Compacted {
    /// Dead bytes and data-file length before the pass.
    pub dead: u64,
    pub data_len: u64,
    /// Bytes removed from the disk (0 when nothing ran).
    pub reclaimed: u64,
    /// Bytes moved, and the store's live entries (0 when nothing ran).
    pub moved: u64,
    pub entries: u64,
    pub ran: bool,
    /// A due pass skipped for want of space: bytes it needs free (one
    /// manifest and [`MARGIN`]) and bytes available.
    pub no_room: Option<(u64, u64)>,
}

/// A test's crash point: the pass stops there as a crash would, leaving the
/// files as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fail {
    None,
    /// So many reads of a round were moved.
    #[cfg(test)]
    Moving(usize),
    #[cfg(test)]
    BeforeSync,
    #[cfg(test)]
    BeforeCommit,
    #[cfg(test)]
    BeforeCut,
    /// The whole first round is done.
    #[cfg(test)]
    AfterCut,
    /// The cut fails, as with a file another program has mapped.
    #[cfg(test)]
    Cut,
    /// The volume reports no free space.
    #[cfg(test)]
    NoRoom,
}

/// The generation a data-file name carries (`store.data`: 0).
fn generation_in(name: &str) -> Option<u64> {
    if name == super::DATA {
        return Some(0);
    }
    name.strip_prefix("store-")?.strip_suffix(".data")?.parse().ok().filter(|&n| n > 0)
}

/// Removes every data file of `dir` but the one of `keep`: what an
/// interrupted compaction left. Failures are ignored (the next open retries).
pub(crate) fn remove_other_generations(dir: &Path, keep: u64) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name.to_str().and_then(generation_in).is_some_and(|g| g != keep) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn write_all_at(file: &File, buf: &[u8], at: u64) -> Result<(), Refusal> {
    let _disk = DiskWork::enter();
    let mut done = 0;
    while done < buf.len() {
        match write_some(file, &buf[done..], at + done as u64) {
            Ok(0) => return Err(CACHE_IO),
            Ok(n) => done += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(CACHE_IO),
        }
    }
    Ok(())
}

/// The live ranges `entries` (sorted by offset) name; entries that share bytes
/// make one, which moves as a whole.
fn extents(entries: &[(Key, Entry)]) -> Vec<Extent> {
    let mut out: Vec<Extent> = Vec::with_capacity(entries.len());
    for (_, e) in entries.iter().filter(|(_, e)| e.stored_len > 0) {
        let end = e.offset + u64::from(e.stored_len);
        match out.last_mut() {
            Some(last) if e.offset < last.end() => last.len = last.len.max(end - last.offset),
            _ => out.push(Extent { offset: e.offset, len: end - e.offset }),
        }
    }
    out
}

/// Gives `entries` the offsets of `plan` for `extents`, sorted again.
fn place(entries: &mut [(Key, Entry)], extents: &[Extent], plan: &Plan) {
    let mut at = 0;
    for (_, e) in entries.iter_mut() {
        if e.stored_len == 0 {
            // No byte: any place holds it, also after the cut.
            e.offset = 0;
            continue;
        }
        while e.offset >= extents[at].end() {
            at += 1;
        }
        e.offset = plan.to[at] + (e.offset - extents[at].offset);
    }
    entries.sort_unstable_by_key(|(_, e)| e.offset);
}

/// One copy inside the data file.
#[derive(Clone, Copy)]
struct Move {
    from: u64,
    to: u64,
    len: u64,
}

/// The copies of `plan` in file order, neighbours that stay neighbours in one.
fn moves(extents: &[Extent], plan: &Plan) -> Vec<Move> {
    let mut out: Vec<Move> = Vec::new();
    for (e, &to) in extents.iter().zip(&plan.to).filter(|(e, to)| **to != e.offset) {
        match out.last_mut() {
            Some(m) if m.from + m.len == e.offset && m.to + m.len == to && m.len + e.len <= WINDOW => m.len += e.len,
            _ => out.push(Move { from: e.offset, to, len: e.len }),
        }
    }
    out
}

/// The moves one read serves: from `start`, the index after the last.
fn read_together(moves: &[Move], start: usize) -> usize {
    let from = moves[start].from;
    let mut end = from + moves[start].len;
    let mut next = start + 1;
    while let Some(m) = moves.get(next)
        && m.from <= end + GAP
        && m.from + m.len - from <= WINDOW
    {
        end = m.from + m.len;
        next += 1;
    }
    next
}

/// Copies `moves` inside the file at `path`, on [`MOVERS`] threads, and syncs
/// it. `progress(done, total)` counts bytes.
fn carry_out(path: &Path, moves: &[Move], cancel: &AtomicBool, progress: &(dyn Fn(u64, u64) + Sync), fail: Fail) -> Result<(), Refusal> {
    let mut reads = Vec::new();
    let mut at = 0;
    while at < moves.len() {
        let next = read_together(moves, at);
        reads.push(&moves[at..next]);
        at = next;
    }
    let total: u64 = moves.iter().map(|m| m.len).sum();
    let (next, done) = (AtomicUsize::new(0), AtomicU64::new(0));
    let failed: Mutex<Option<Refusal>> = Mutex::new(None);
    let work = || -> Result<(), Refusal> {
        let file = open_to_write(path)?;
        let mut window = Vec::new();
        while let Some(read) = reads.get(next.fetch_add(1, Ordering::Relaxed)) {
            if cancel.load(Ordering::Relaxed) {
                return Err(CACHE_COMPACT_CANCELLED);
            }
            #[cfg(test)]
            if matches!(fail, Fail::Moving(n) if next.load(Ordering::Relaxed) > n) {
                return Err(CACHE_IO);
            }
            let (from, last) = (read[0].from, read[read.len() - 1]);
            let len = (last.from + last.len - from) as usize;
            // Only what the buffer grows by is zeroed.
            enginehook_telemetry::zeroed!(CACHE_REBUILD, len.saturating_sub(window.len()), window.resize(len.max(window.len()), 0));
            read_exact_at(&file, &mut window[..len], from)?;
            note(Signal::Convert);
            for m in *read {
                let at = (m.from - from) as usize;
                write_all_at(&file, &window[at..at + m.len as usize], m.to)?;
            }
            let moved: u64 = read.iter().map(|m| m.len).sum();
            progress(done.fetch_add(moved, Ordering::Relaxed) + moved, total);
        }
        Ok(())
    };
    std::thread::scope(|scope| {
        for _ in 0..MOVERS.min(reads.len()) {
            scope.spawn(|| {
                if let Err(r) = work() {
                    // The others stop at their next read.
                    next.store(reads.len(), Ordering::Relaxed);
                    if let Ok(mut f) = failed.lock() {
                        f.get_or_insert(r);
                    }
                }
            });
        }
    });
    if let Some(r) = failed.into_inner().map_err(|_| CACHE_IO)? {
        return Err(r);
    }
    #[cfg(test)]
    if fail == Fail::BeforeSync {
        return Err(CACHE_IO);
    }
    #[cfg(not(test))]
    let _ = fail;
    synced(|| OpenOptions::new().write(true).open(path)?.sync_data())
}

fn open_to_write(path: &Path) -> Result<File, Refusal> {
    OpenOptions::new().read(true).write(true).open(path).map_err(|_| CACHE_IO)
}

/// Cuts a data file longer than its final manifest names: what an interrupted
/// compaction leaves after its commit. Nothing names the bytes past `len`, so
/// a file another program holds stays as it is until the next open. Call
/// under the kind's lock, with no checkpoint in the folder.
pub(crate) fn cut_leftover(path: &Path, len: u64) -> bool {
    let cut = open_to_write(path).and_then(|file| file.set_len(len).map_err(|_| CACHE_IO)).is_ok();
    if !cut {
        tracing::warn!("cache: the store's data file was not cut; its unused end stays until the next open");
    }
    cut
}

impl AssetStore {
    /// The dead bytes the final manifest of `identity`'s store records: one
    /// 64-byte read, no lock, nothing opened for writing (the boot's check).
    pub fn dead(root: &Path, kind: &str, identity: &Identity) -> Dead {
        let Ok(dir) = crate::kind_dir(root, kind, identity) else { return Dead::NoStore };
        let mut head = [0u8; HEADER_LEN];
        let read = File::open(dir.join(MANIFEST)).and_then(|mut f| f.read_exact(&mut head));
        match read.ok().and_then(|()| Header::parse(&head)) {
            Some(h) if h.final_ => match h.dead {
                Some(dead) if h.packed => Dead::Left { dead, data_len: h.data_len },
                Some(dead) => Dead::Known { dead, data_len: h.data_len },
                None => Dead::Unknown { data_len: h.data_len },
            },
            _ => Dead::NoStore,
        }
    }

    /// The compaction pass of `<root>/<kind>` (see the module): takes the
    /// kind's lock, so it runs after the conversion closed its store. A
    /// finished store whose dead bytes `policy` finds due gives them back;
    /// one that is not due only gets its dead-byte count recorded when its
    /// manifest lacked it. An unfinished conversion (its checkpoint holds
    /// more than the final manifest) is left alone. `cancel` is checked per
    /// read (`cache-compact-cancelled`, the store valid); `progress(done,
    /// total)` counts the bytes a round moves, from the threads that do.
    pub fn compact(root: &Path, kind: &str, identity: &Identity, policy: &Compaction, cancel: &AtomicBool, progress: &(dyn Fn(u64, u64) + Sync)) -> Result<Compacted, Refusal> {
        compact_at(root, kind, identity, policy, cancel, progress, Fail::None)
    }
}

/// Whether a round that frees `freed` bytes is worth the manifest of `image`
/// bytes and its copy.
fn pays(freed: u64, image: u64) -> bool {
    freed > 2 * image
}

/// The next round over `live` and the one after it, for manifests of `image`
/// bytes.
fn two_rounds(live: &[Extent], image: u64) -> (Plan, Plan) {
    let first = plan(live);
    let second = plan(&first.applied(live));
    // Payloads larger than every hole hold the end of the file: another first
    // round may leave them one.
    if pays(second.len - plan::live(live), image) {
        let room = make_room(live, &first);
        let then = plan(&room.applied(live));
        if then.len < second.len {
            return (room, then);
        }
    }
    (first, second)
}

pub(crate) fn compact_at(root: &Path, kind: &str, identity: &Identity, policy: &Compaction, cancel: &AtomicBool, progress: &(dyn Fn(u64, u64) + Sync), fail: Fail) -> Result<Compacted, Refusal> {
    let _lock = crate::lock_kind(root, kind)?;
    let dir = prepare_kind(root, kind, identity)?;
    if old_layout(&dir) {
        return Ok(Compacted::default());
    }
    let Some(table) = load_final(&dir)?.filter(Table::is_final) else {
        return Ok(Compacted::default());
    };
    let (generation, data_len) = (table.generation(), table.data_len());
    // The pass changes no entry: the mark of who wrote them stays as it is.
    let stamped = table.is_stamped();
    let encode = |base: &Table, entries: &mut Vec<(Key, Entry)>, len: u64| {
        let mut image = Table::encode(base, entries, len, true, generation);
        if stamped {
            mark_stamped(&mut image);
        }
        image
    };
    let mut done = Compacted { dead: table.dead_bytes(), data_len, ..Compacted::default() };
    if let Ok(Some(c)) = load(&dir.join(CHECKPOINT))
        && c.generation() == generation
        && c.data_len() > data_len
    {
        return Ok(done);
    }
    // A writing session that did not end: the conversion checks it first.
    if recheck::marked(&dir) {
        return Ok(done);
    }
    let path = dir.join(data_name(generation));
    let have = fs::metadata(&path).map_err(|_| CACHE_STORE_LENGTH)?.len();
    if have < data_len {
        return Err(CACHE_STORE_LENGTH);
    }
    remove_other_generations(&dir, generation);
    if !policy.due(done.dead, data_len) {
        if table.dead_recorded().is_none() {
            write_final(&dir, &encode(&table, &mut Vec::new(), data_len))?;
        }
        return Ok(done);
    }
    let mut entries: Vec<(Key, Entry)> = table.iter().collect();
    drop(table);
    entries.sort_unstable_by_key(|(_, e)| e.offset);

    let image_len = (HEADER_LEN + entries.len() * REC) as u64;
    // The copy of the manifest goes before the new manifest is written.
    let copy = fs::metadata(dir.join(MANIFEST_COPY)).map_or(0, |m| m.len());
    let free = free_space(&dir)?.saturating_add(copy);
    #[cfg(test)]
    let free = if fail == Fail::NoRoom { 0 } else { free };
    if free < image_len + MARGIN {
        done.no_room = Some((image_len + MARGIN, free));
        return Ok(done);
    }
    // A checkpoint no newer than the manifest names bytes the pass overwrites.
    match fs::remove_file(dir.join(CHECKPOINT)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(CACHE_IO),
        _ => {}
    }

    // The pass writes into the data file: a writing session, marked until it
    // returns. One that died with the PC has its payloads read at the next
    // conversion.
    recheck::mark(&dir).map_err(|e| room::refusal(&e))?;
    let _session = Session(&dir);
    let count = entries.len() as u64;
    let mut len = data_len;
    let mut live = extents(&entries);
    for round in 1..=ROUNDS {
        let (now, next) = two_rounds(&live, image_len);
        let another = round < ROUNDS && pays(now.len - next.len, image_len);
        if !another && !pays(len - now.len, image_len) {
            // No payload fits: only the header is news.
            write_packed(&dir, &mut encode(&Table::empty(), &mut entries, len))?;
            break;
        }
        let moves = moves(&live, &now);
        carry_out(&path, &moves, cancel, progress, fail)?;
        #[cfg(test)]
        if fail == Fail::BeforeCommit {
            return Err(CACHE_IO);
        }
        place(&mut entries, &live, &now);
        let mut fresh = if another { entries.clone() } else { std::mem::take(&mut entries) };
        let mut image = encode(&Table::empty(), &mut fresh, now.len);
        if another { write_final(&dir, &image)? } else { write_packed(&dir, &mut image)? }
        #[cfg(test)]
        if fail == Fail::BeforeCut {
            return Err(CACHE_IO);
        }
        done.ran = true;
        done.entries = count;
        done.moved += moves.iter().map(|m| m.len).sum::<u64>();
        #[cfg(test)]
        let held = fail == Fail::Cut;
        #[cfg(not(test))]
        let held = false;
        // Without the cut there is nothing to gain from another round.
        if held || !cut_leftover(&path, now.len) {
            break;
        }
        done.reclaimed += len - now.len;
        #[cfg(test)]
        if fail == Fail::AfterCut {
            return Err(CACHE_IO);
        }
        if !another {
            break;
        }
        (len, live) = (now.len, now.applied(&live));
    }
    Ok(done)
}

/// The mark of the pass, taken away when it returns: by then what it wrote is
/// synced, or the manifest names none of it.
struct Session<'a>(&'a Path);

impl Drop for Session<'_> {
    fn drop(&mut self) {
        let _ = recheck::unmark(self.0);
    }
}

/// [`write_final`] of a manifest whose dead bytes no pass can reclaim.
fn write_packed(dir: &Path, image: &mut [u8]) -> Result<(), Refusal> {
    mark_packed(image);
    write_final(dir, image)
}

#[cfg(test)]
#[path = "compact/tests.rs"]
mod tests;
