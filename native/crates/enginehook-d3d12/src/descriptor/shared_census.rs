//! Measuring build: how often two recording threads fill one of the title's
//! shared tables in one frame, and what the second fill met
//! (`shared-tables.tsv`).
//!
//! The adapter's fill (`descriptors/shared.rs`) says when a table is filled
//! first ([`first`]) and when a second fill came ([`second`]); the list's
//! table bind notes which lists bound the table since ([`bound`]) and the
//! queue which lists it was handed ([`executed`]). Nothing reads these
//! figures to decide anything.
//!
//! # Cost
//! A table bind costs one load and a compare, plus a second load when the
//! place is taken by another table; a list handed to a queue two shared
//! writes. A second fill compares its records with the slots. Compiled out
//! without telemetry.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The title's shared tables (two sets of each).
pub const TABLES: usize = 62;
/// Lists kept per table and frame; more only make the figure a lower bound.
const LISTS: usize = 16;
/// Lists handed to a queue that are remembered.
const HANDED: usize = 4096;
/// Places of the table words: 124 words, so nearly every look ends at once.
const PLACES: usize = 1024;

struct Table {
    /// The table word of the set filled last.
    word: AtomicU32,
    /// The lists that bound it since its first fill, each with the count of
    /// lists handed over when it did.
    lists: [(AtomicUsize, AtomicU64); LISTS],
    noted: AtomicUsize,
    /// The frame of the first fill: finds a second one while the title's flag
    /// is not yet set.
    frame: AtomicU64,
    totals: [AtomicU64; Total::COUNT],
    last_slot: AtomicU32,
}

/// The columns of a table's row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Total {
    First,
    Second,
    /// Second fills that wrote the slots (switch off).
    Written,
    Waited,
    /// Second fills with a record other than the slot's descriptor.
    Differs,
    /// The same, in more than one record: one is the constants the title
    /// writes by themselves.
    DiffersMany,
    /// Second fills when a list that had bound the table was with the queue.
    Handed,
}

impl Total {
    const COUNT: usize = 7;
}

const HEADER: &str = "table\tfirst\tsecond\tsecond_written\twaited\tdiffers\tdiffers_many\tlist_handed\tlast_slot\n";

static KEPT: [Table; TABLES] = [const {
    Table {
        word: AtomicU32::new(0),
        lists: [const { (AtomicUsize::new(0), AtomicU64::new(0)) }; LISTS],
        noted: AtomicUsize::new(0),
        frame: AtomicU64::new(0),
        totals: [const { AtomicU64::new(0) }; Total::COUNT],
        last_slot: AtomicU32::new(0),
    }
}; TABLES];

/// `(word + 1) << 8 | table`, 0 when free.
static WORDS: [AtomicU64; PLACES] = [const { AtomicU64::new(0) }; PLACES];
static LISTS_HANDED: AtomicU64 = AtomicU64::new(0);
static RING: [AtomicUsize; HANDED] = [const { AtomicUsize::new(0) }; HANDED];

fn place(word: u32) -> usize {
    (word >> 5).wrapping_mul(0x9E37_79B1) as usize >> 22
}

fn table_of(word: u32) -> Option<usize> {
    let mut at = place(word);
    loop {
        let kept = WORDS[at].load(Relaxed);
        if kept == 0 {
            return None;
        }
        if kept >> 8 == u64::from(word) + 1 {
            return Some((kept & 0xFF) as usize);
        }
        at = (at + 1) % PLACES;
    }
}

fn keep(word: u32, table: usize) {
    let new = (u64::from(word) + 1) << 8 | table as u64;
    let mut at = place(word);
    // 124 words in 1,024 places: a free one is found.
    for _ in 0..PLACES {
        match WORDS[at].compare_exchange(0, new, Relaxed, Relaxed) {
            Ok(_) => return,
            Err(kept) if kept >> 8 == new >> 8 => return,
            Err(_) => at = (at + 1) % PLACES,
        }
    }
}

fn add(table: usize, total: Total) {
    KEPT[table].totals[total as usize].fetch_add(1, Relaxed);
}

/// Whether the set at heap index `index` was already filled in this frame or
/// the one before. The title turns between two sets every frame, so the same
/// one comes back after two.
pub fn seen(table: usize, index: u32, frame: u64) -> bool {
    let kept = &KEPT[table];
    kept.word.load(Relaxed) == index * 32 && frame.wrapping_sub(kept.frame.load(Relaxed)) <= 1
}

/// `table`'s set at heap index `index` is filled for the first time in `frame`.
pub fn first(table: usize, index: u32, frame: u64) {
    let word = index * 32;
    keep(word, table);
    let kept = &KEPT[table];
    kept.noted.store(0, Relaxed);
    kept.frame.store(frame, Relaxed);
    kept.word.store(word, Relaxed);
    add(table, Total::First);
}

/// A second fill of `table`: `written` when it stored into the slots,
/// `differing` its records other than the slots' and the last such slot.
pub fn second(table: usize, written: bool, differing: (u32, u32)) {
    add(table, Total::Second);
    if written {
        add(table, Total::Written);
    }
    let (records, slot) = differing;
    if records != 0 {
        add(table, Total::Differs);
        KEPT[table].last_slot.store(slot, Relaxed);
    }
    if records > 1 {
        add(table, Total::DiffersMany);
    }
    if handed(&KEPT[table]) {
        add(table, Total::Handed);
    }
}

/// A recorder waited for another one's fill of `table`.
pub fn waited(table: usize) {
    add(table, Total::Waited);
}

fn handed(kept: &Table) -> bool {
    let now = LISTS_HANDED.load(Relaxed);
    kept.lists.iter().take(kept.noted.load(Relaxed).min(LISTS)).any(|(list, since)| {
        let list = list.load(Relaxed);
        let since = since.load(Relaxed).max(now.saturating_sub(HANDED as u64));
        (since..now).any(|at| RING[at as usize % HANDED].load(Relaxed) == list)
    })
}

/// The native list `list` binds the table whose word is `word`.
#[inline]
pub fn bound(word: u32, list: usize) {
    if let Some(table) = table_of(word) {
        note_bound(&KEPT[table], word, list);
    }
}

fn note_bound(kept: &Table, word: u32, list: usize) {
    if kept.word.load(Relaxed) != word {
        return;
    }
    let noted = kept.noted.load(Relaxed).min(LISTS);
    if kept.lists[..noted].iter().any(|(kept, _)| kept.load(Relaxed) == list) {
        return;
    }
    let at = kept.noted.fetch_add(1, Relaxed);
    if let Some((kept, since)) = kept.lists.get(at) {
        since.store(LISTS_HANDED.load(Relaxed), Relaxed);
        kept.store(list, Relaxed);
    }
}

/// The native list `list` is about to be handed to a queue.
pub fn executed(list: usize) {
    let at = LISTS_HANDED.fetch_add(1, Relaxed);
    RING[at as usize % HANDED].store(list, Relaxed);
}

/// The totals so far, one row a table that was filled.
pub fn render() -> String {
    use std::fmt::Write as _;
    let mut out = HEADER.to_owned();
    for (table, kept) in KEPT.iter().enumerate() {
        let totals = kept.totals.each_ref().map(|total| total.load(Relaxed));
        if totals.iter().all(|&total| total == 0) {
            continue;
        }
        let _ = write!(out, "{table}");
        for total in totals {
            let _ = write!(out, "\t{total}");
        }
        let _ = writeln!(out, "\t{}", kept.last_slot.load(Relaxed));
    }
    out
}

/// Writes [`render`] to `path` once a second, over the text before: the run
/// ends without notice. Once.
pub fn start(path: std::path::PathBuf) {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let run = move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                // A full disk loses the figures, never the run.
                let _ = std::fs::write(&path, render());
            }
        };
        if let Err(error) = std::thread::Builder::new().name("shared-tables".into()).spawn(run) {
            enginehook_contract::elog!(perf, warn, "shared table census not started: {error}");
        }
    });
}

#[cfg(test)]
#[path = "tests/shared_census.rs"]
mod tests;
