//! Measuring build only (`enginehook_telemetry::enabled()`): what lies in the
//! R3..R5 arena a frame and how much of it is written again with the same
//! bytes (`arena-census.tsv`).
//!
//! A thread of ours asks for a sample every [`EVERY`]: the views of two frames
//! in a row (`enginehook_d3d12::descriptor::arena_census`). It sorts them by
//! region and frame pool, joins what they cover, and reads the first
//! [`HASHED`] bytes of each constants block and data list once, [`SETTLE`]
//! after its frame closed. While the sample runs it also reads the cursors of
//! the title's six frame pools (rows `frame-pools`), so bytes that no view
//! names are counted too.
//!
//! A block of the second frame is `kept` when the same place held the same
//! bytes a frame earlier (or was not written at all), `again` when another
//! place did, `new` otherwise. `twin` counts the blocks of one frame whose
//! bytes another block of that frame already has. A block the title fills only
//! after the frame closed is read too early: figures, never proof.
//!
//! Nothing reads these figures to decide anything.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{Duration, Instant};

use enginehook_d3d12::descriptor::arena::{self, Region};
use enginehook_d3d12::descriptor::arena_census::{self as notes, FRAMES, Kind, Note};

use super::frame_pools::Tables;
use super::regions;

/// Between two samples.
const EVERY: Duration = Duration::from_secs(2);
/// Between two looks while a sample runs.
const LOOK: Duration = Duration::from_micros(500);
/// From a frame's end to the read of its blocks: late writers finish, and the
/// title's pools and blocks still hold them for at least one more frame.
const SETTLE: Duration = Duration::from_millis(2);
/// Bytes read of one block.
pub const HASHED: usize = 1024;
/// A view this wide is the title's view of the whole arena, not a list.
pub const WIDE: u32 = 16 << 20;
/// The title's frame pools and the most buffers one rotates through.
pub const POOLS: usize = 6;
pub const TURNS: usize = 3;

pub const HEADER: &str = "second\tframe\trow\tplace\tviews\tbytes\tdistinct_bytes\n";

/// The pools as the title laid them out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pools {
    pub starts: [[u64; TURNS]; POOLS],
    pub sizes: [u32; POOLS],
}

/// Bytes a pool gave out, from its cursors.
pub fn used(cursors: u64, size: u32) -> u32 {
    let (bottom, top) = (cursors as u32, (cursors >> 32) as u32);
    bottom.saturating_add(size.saturating_sub(top)).min(size)
}

impl Pools {
    /// Where `address` lies: a frame pool, or the rest of its region.
    pub fn place(&self, address: u64, region: Option<Region>) -> &'static str {
        const NAMES: [&str; POOLS] = ["pool0", "pool1", "pool2", "pool3", "pool4", "pool5"];
        for (pool, starts) in self.starts.iter().enumerate() {
            let size = u64::from(self.sizes[pool]);
            if starts.iter().any(|&start| start != 0 && address.wrapping_sub(start) < size) {
                return NAMES[pool];
            }
        }
        match region {
            Some(Region::R3) => "r3",
            Some(Region::R4) => "r4-rest",
            Some(Region::R5) => "r5-rest",
            Some(Region::Card) => "constants-pool",
            None => "unknown",
        }
    }
}

/// Bytes covered by at least one of `ranges` (offset, bytes).
pub fn covered(mut ranges: Vec<(u32, u32)>) -> u64 {
    ranges.sort_unstable();
    let (mut total, mut end) = (0u64, 0u64);
    for (offset, bytes) in ranges {
        let (from, to) = (u64::from(offset).max(end), u64::from(offset) + u64::from(bytes));
        total += to.saturating_sub(from);
        end = end.max(to);
    }
    total
}

/// The blocks of one frame, each once: what it is, where, its bytes' hash.
pub type Blocks = HashMap<(Kind, u32, u32), u64>;

/// One row before it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub row: String,
    pub place: &'static str,
    pub views: u64,
    pub bytes: u64,
    pub distinct: u64,
}

/// The views of one frame, by kind and place.
pub fn view_rows(frame: &[Note], place: impl Fn(u32) -> &'static str) -> Vec<Row> {
    let mut groups: HashMap<(&'static str, &'static str), Vec<(u32, u32)>> = HashMap::new();
    for note in frame {
        let name = if note.bytes >= WIDE { "wide" } else { note.kind.name() };
        groups.entry((name, place(note.offset))).or_default().push((note.offset, note.bytes));
    }
    let mut rows: Vec<Row> = groups
        .into_iter()
        .map(|((name, place), ranges)| Row {
            row: name.to_owned(),
            place,
            views: ranges.len() as u64,
            bytes: ranges.iter().map(|&(_, bytes)| u64::from(bytes)).sum(),
            distinct: covered(ranges),
        })
        .collect();
    rows.sort_by(|a, b| (&a.row, a.place).cmp(&(&b.row, b.place)));
    rows
}

/// How the blocks of `now` compare with those of the frame before.
pub fn repeat_rows(before: &Blocks, now: &Blocks, place: impl Fn(u32) -> &'static str) -> Vec<Row> {
    let earlier: HashSet<(Kind, u32, u64)> = before.iter().map(|(&(kind, _, bytes), &hash)| (kind, bytes, hash)).collect();
    let mut seen = HashSet::new();
    let mut sums: HashMap<(Kind, &'static str, &'static str), (u64, u64)> = HashMap::new();
    let mut add = |kind, state, offset, bytes: u32| {
        let sum = sums.entry((kind, state, place(offset))).or_default();
        sum.0 += 1;
        sum.1 += u64::from(bytes);
    };
    for (&(kind, offset, bytes), &hash) in now {
        let state = if before.get(&(kind, offset, bytes)) == Some(&hash) {
            "kept"
        } else if earlier.contains(&(kind, bytes, hash)) {
            "again"
        } else {
            "new"
        };
        add(kind, state, offset, bytes);
        if !seen.insert((kind, bytes, hash)) {
            add(kind, "twin", offset, bytes);
        }
    }
    let mut rows: Vec<Row> = sums
        .into_iter()
        .map(|((kind, state, place), (blocks, bytes))| Row {
            row: format!("{}-{state}", kind.name()),
            place,
            views: blocks,
            bytes,
            distinct: bytes,
        })
        .collect();
    rows.sort_by(|a, b| (&a.row, a.place).cmp(&(&b.row, b.place)));
    rows
}

pub fn render(second: u64, frame: usize, rows: &[Row]) -> String {
    let mut out = String::new();
    for Row { row, place, views, bytes, distinct } in rows {
        let _ = writeln!(out, "{second}\t{frame}\t{row}\t{place}\t{views}\t{bytes}\t{distinct}");
    }
    out
}

/// The hash of `words`.
pub fn hash(words: impl Iterator<Item = u64>) -> u64 {
    words.fold(0x9E37_79B9_7F4A_7C15, |state, word| (state ^ word).wrapping_mul(0xD6E8_FEB8_6659_FD93).rotate_left(27))
}

/// Reads the title's pool layout; `None` before it is made.
fn pools(facts: &Tables) -> Option<Pools> {
    let mut pools = Pools::default();
    for pool in 0..POOLS {
        // SAFETY: the title's `.data` tables (verified rows), read only.
        unsafe {
            pools.sizes[pool] = (facts.sizes as *const u32).add(pool).read_volatile();
            for turn in 0..TURNS {
                pools.starts[pool][turn] = (facts.starts as *const u64).add(pool * TURNS + turn).read_volatile();
            }
        }
    }
    (pools.starts[1][0] != 0).then_some(pools)
}

fn cursors(facts: &Tables) -> [u64; POOLS] {
    // SAFETY: the title's `.data` cursors (verified row); it moves them with
    // one 8-byte exchange while we read.
    std::array::from_fn(|pool| unsafe { (facts.cursors as *const u64).add(pool).read_volatile() })
}

/// The blocks of a closed frame the CPU writes and may read: those in the
/// first `ram` bytes. The card memory after them is never read.
fn blocks(frame: &[Note], base: usize, ram: u64) -> Blocks {
    let mut out = Blocks::new();
    for note in frame {
        if note.kind == Kind::Output || note.bytes >= WIDE || u64::from(note.offset) + u64::from(note.bytes) > ram {
            continue;
        }
        out.entry((note.kind, note.offset, note.bytes)).or_insert_with(|| {
            let from = (base + note.offset as usize) as *const u32;
            let words = (note.bytes as usize).min(HASHED) / 4;
            // SAFETY: the view lies in the arena's RAM, mapped for
            // the process; a node starts at a multiple of 4. The title may
            // write while we read (a sample).
            hash((0..words).map(|word| u64::from(unsafe { from.add(word).read_volatile() })))
        });
    }
    out
}

/// One sample: `None` when the arena or its pools do not exist yet, or no
/// frame came within ten seconds.
fn sample(second: impl Fn() -> u64) -> Option<String> {
    let facts = regions::FACTS.get()?.frame_pools;
    let plan = arena::plan()?;
    let layout = pools(&facts)?;
    let place = |offset: u32| layout.place(plan.cpu_of(u64::from(offset)), arena::region(u64::from(offset)));
    if !notes::request() {
        notes::release();
        return None;
    }
    let started = Instant::now();
    let mut most = [0u32; POOLS];
    let mut looks = 0u64;
    let mut read: Vec<(Vec<Note>, usize, Blocks)> = Vec::with_capacity(FRAMES);
    let mut closed_at = None;
    while read.len() < FRAMES {
        if started.elapsed() > Duration::from_secs(10) {
            return None;
        }
        std::thread::sleep(LOOK);
        looks += 1;
        for (pool, &value) in cursors(&facts).iter().enumerate() {
            most[pool] = most[pool].max(used(value, layout.sizes[pool]));
        }
        if notes::closed() > read.len() && closed_at.get_or_insert_with(Instant::now).elapsed() >= SETTLE {
            let (frame, lost) = notes::notes(read.len());
            let blocks = blocks(&frame, plan.cpu_base, plan.native_bytes);
            read.push((frame, lost, blocks));
            closed_at = None;
        }
    }
    notes::release();
    let second = second();
    let mut out = String::new();
    for (index, (frame, lost, _)) in read.iter().enumerate() {
        let mut rows = view_rows(frame, place);
        if *lost != 0 {
            rows.push(Row { row: "lost".to_owned(), place: "all", views: *lost as u64, bytes: 0, distinct: 0 });
        }
        out.push_str(&render(second, index, &rows));
    }
    out.push_str(&render(second, 1, &repeat_rows(&read[0].2, &read[1].2, place)));
    const NAMES: [&str; POOLS] = ["pool0", "pool1", "pool2", "pool3", "pool4", "pool5"];
    let pools: Vec<Row> = (0..POOLS)
        .map(|pool| Row {
            row: "pool-used".to_owned(),
            place: NAMES[pool],
            views: looks,
            bytes: u64::from(most[pool]),
            distinct: u64::from(layout.sizes[pool]),
        })
        .collect();
    out.push_str(&render(second, 1, &pools));
    Some(out)
}

fn append(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    std::fs::OpenOptions::new().append(true).open(path)?.write_all(text.as_bytes())
}

/// Starts the sampler into the run's `path`, emptied first (measuring build;
/// once). It waits by itself until the title has made its arena.
pub fn start(path: PathBuf) {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        if let Err(error) = std::fs::write(&path, HEADER) {
            enginehook_contract::elog!(perf, warn, "arena-census.tsv not started: {error}");
            return;
        }
        let run = move || {
            let from = Instant::now();
            loop {
                std::thread::sleep(EVERY);
                if let Some(text) = sample(|| from.elapsed().as_secs()) {
                    // A full disk loses rows, never the run.
                    let _ = append(&path, &text);
                }
            }
        };
        if let Err(error) = std::thread::Builder::new().name("arena-census".into()).spawn(run) {
            enginehook_contract::elog!(perf, warn, "arena census not started: {error}");
        }
    });
}
