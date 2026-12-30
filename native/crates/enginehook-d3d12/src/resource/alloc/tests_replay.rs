//! Replays a recorded play ([`super::trace`]) over the real range allocator
//! with other block sizes, pool splits and choices of block: what heap memory
//! each would hold, how many heaps it makes and how much it would move.
//!
//! Copy the run's `alloc-trace.bin` to `target/` in the checkout, then
//! `cargo test -p enginehook-d3d12 --lib replay_a_recorded_play -- --ignored
//! --nocapture`. No device, no GPU.
//! The heap reserve is left out: every pool keeps one spare block, so the
//! figures are what fragmentation alone holds.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::heaps::{HeapCategory, SizeClass, min_align, pool_block_bytes, pool_index, pool_key, size_class};
use super::range::{RangeAllocator, RangeHandle};
use super::trace::{DEDICATED, Event, RECORD};
use crate::heap::HeapKind;

const MIB: u64 = 1 << 20;
/// How often the held bytes are sampled and survivors are moved.
const SAMPLE_MS: u32 = 5_000;

type Kind = (HeapKind, HeapCategory);

/// How the pools are cut: a pool of the layout's own and its block size, or
/// `None` for a heap of its own.
#[derive(Clone, Copy)]
enum Split {
    /// The shipped pools, medium blocks of at most this many MiB.
    Shipped(u64),
    /// Pools by size: blocks of 8, 16, 32 and 64 MiB for requests up to 1/4,
    /// 1, 4 and 32 MiB, so like sizes fill each other's holes.
    BySize,
}

impl Split {
    fn of(self, (class, category): Kind, size: u64, align: u64) -> Option<(u8, u64)> {
        // What gets a heap of its own today keeps it.
        let sc = size_class(64 * MIB, category, size, align)?;
        Some(match self {
            Split::Shipped(most) => {
                let block = pool_block_bytes(64 * MIB, (class, category, sc));
                (sc as u8, block.min((most * MIB).max(2 * size.next_power_of_two())))
            }
            Split::BySize if size <= MIB / 4 => (0, 8 * MIB),
            Split::BySize if size <= MIB => (1, 16 * MIB),
            Split::BySize if size <= 4 * MIB => (2, 32 * MIB),
            Split::BySize => (3, 64 * MIB),
        })
    }
}

/// Which block with room takes a request.
#[derive(Clone, Copy, PartialEq)]
enum Order {
    /// The smallest free range that fits (the shipped pool's).
    BestFit,
    /// The block with the most bytes used.
    Fullest,
}

struct Layout {
    name: &'static str,
    split: Split,
    order: Order,
    /// Every sample, blocks under a quarter used are emptied into others.
    moves: bool,
}

const fn layout(name: &'static str, split: Split, order: Order, moves: bool) -> Layout {
    Layout { name, split, order, moves }
}

const LAYOUTS: [Layout; 8] = [
    layout("shipped, 64 MiB blocks", Split::Shipped(64), Order::BestFit, false),
    layout("32 MiB blocks", Split::Shipped(32), Order::BestFit, false),
    layout("16 MiB blocks", Split::Shipped(16), Order::BestFit, false),
    layout("fullest block first", Split::Shipped(64), Order::Fullest, false),
    layout("16 MiB, fullest first", Split::Shipped(16), Order::Fullest, false),
    layout("by size", Split::BySize, Order::BestFit, false),
    layout("by size, fullest first", Split::BySize, Order::Fullest, false),
    layout("shipped, survivors moved", Split::Shipped(64), Order::BestFit, true),
];

type Name = (u8, u64);
type PoolKey = (u8, u8, u8, u64);

struct Block {
    range: RangeAllocator,
    live: HashSet<Name>,
}

struct Pool {
    block_bytes: u64,
    granule: u64,
    blocks: Vec<Option<Block>>,
    made: u64,
}

impl Pool {
    fn held(&self) -> (u64, u64) {
        self.blocks.iter().flatten().fold((0, 0), |(held, used), b| (held + self.block_bytes, used + b.range.used()))
    }

    /// Takes a range in a block other than those `not` names, by `order`.
    fn take(&mut self, name: Name, size: u64, align: u64, order: Order, not: &dyn Fn(&Block) -> bool) -> Option<(usize, RangeHandle)> {
        let key = |b: &Block| if order == Order::BestFit { b.range.largest_free_bound() } else { u64::MAX - b.range.used() };
        let mut fit: Vec<_> = self.blocks.iter().enumerate().filter_map(|(i, b)| Some((i, b.as_ref()?)))
            .filter(|(_, b)| b.range.largest_free_bound() >= size && !not(b)).map(|(i, b)| (key(b), i)).collect();
        fit.sort_unstable();
        for (_, i) in fit {
            let block = self.blocks[i].as_mut().unwrap();
            if let Ok(r) = block.range.alloc(size, align) {
                block.live.insert(name);
                return Some((i, r.handle));
            }
        }
        None
    }

    fn give(&mut self, name: Name, at: usize, range: RangeHandle) {
        let block = self.blocks[at].as_mut().unwrap();
        block.range.free(range).unwrap();
        block.live.remove(&name);
        let spare = self.blocks.iter().enumerate().any(|(i, b)| i != at && b.as_ref().is_some_and(|b| b.range.is_empty()));
        if spare && self.blocks[at].as_ref().unwrap().range.is_empty() {
            self.blocks[at] = None;
        }
    }

    fn add(&mut self) {
        let block = Block { range: RangeAllocator::new(self.block_bytes, self.granule).unwrap(), live: HashSet::new() };
        self.made += 1;
        match self.blocks.iter_mut().find(|b| b.is_none()) {
            Some(slot) => *slot = Some(block),
            None => self.blocks.push(Some(block)),
        }
    }
}

struct Placed {
    pool: PoolKey,
    block: usize,
    range: RangeHandle,
    size: u64,
    align: u64,
}

/// What one layout did over the play.
#[derive(Default)]
struct Outcome {
    /// Per (class, category): held and used bytes at each sample.
    samples: BTreeMap<(u8, u8), Vec<(u64, u64)>>,
    blocks_made: u64,
    moved: (u64, u64),
}

fn replay(events: &[Event], layout: &Layout) -> Outcome {
    let mut pools: HashMap<PoolKey, Pool> = HashMap::new();
    let mut live: HashMap<Name, Placed> = HashMap::new();
    let mut out = Outcome::default();
    let mut next = SAMPLE_MS;
    for e in events {
        while e.ms >= next {
            next += SAMPLE_MS;
            if layout.moves {
                evacuate(&mut pools, &mut live, layout.order, &mut out.moved);
            }
            let mut now: BTreeMap<(u8, u8), (u64, u64)> = BTreeMap::new();
            for ((class, category, ..), pool) in &pools {
                let (held, used) = pool.held();
                let at = now.entry((*class, *category)).or_default();
                *at = (at.0 + held, at.1 + used);
            }
            now.into_iter().for_each(|(k, v)| out.samples.entry(k).or_default().push(v));
        }
        let name = (e.pool, e.place);
        if e.pool & DEDICATED != 0 {
            continue;
        }
        if !e.taken {
            if let Some(p) = live.remove(&name) {
                pools.get_mut(&p.pool).unwrap().give(name, p.block, p.range);
            }
            continue;
        }
        let (class, category, _) = pool_key(usize::from(e.pool));
        let (size, align) = (u64::from(e.units) * 256, 1u64 << e.align_log2);
        let Some((part, block_bytes)) = layout.split.of((class, category), size, align) else { continue };
        let key = (class as u8, category as u8, part, block_bytes);
        let granule = min_align(class, category, true);
        let pool = pools.entry(key).or_insert_with(|| Pool { block_bytes, granule, blocks: Vec::new(), made: 0 });
        let mut taken = pool.take(name, size, align, layout.order, &|_| false);
        if taken.is_none() {
            pool.add();
            taken = pool.take(name, size, align, layout.order, &|_| false);
        }
        let (block, range) = taken.expect("an empty block takes it");
        assert!(live.insert(name, Placed { pool: key, block, range, size, align }).is_none(), "a place taken twice");
    }
    out.blocks_made = pools.values().map(|p| p.made).sum();
    out
}

/// Moves what lives in blocks under a quarter used into fuller ones.
fn evacuate(pools: &mut HashMap<PoolKey, Pool>, live: &mut HashMap<Name, Placed>, order: Order, moved: &mut (u64, u64)) {
    for pool in pools.values_mut() {
        let limit = pool.block_bytes / 4;
        let sparse = move |b: &Block| b.range.used() < limit;
        let names: Vec<Name> = pool.blocks.iter().flatten().filter(|b| sparse(b)).flat_map(|b| b.live.iter().copied()).collect();
        for name in names {
            let p = live.get_mut(&name).unwrap();
            let Some((block, range)) = pool.take(name, p.size, p.align, order, &sparse) else { continue };
            pool.give(name, p.block, p.range);
            (p.block, p.range) = (block, range);
            *moved = (moved.0 + 1, moved.1 + p.size);
        }
    }
}

fn event(ms: u32, taken: bool, size: u64, place: u64) -> Event {
    let pool = pool_index(HeapKind::Default, HeapCategory::Textures, SizeClass::Medium) as u8;
    Event { ms, pool, taken, align_log2: 16, units: (size / 256) as u32, place }
}

#[test]
fn a_record_reads_back() {
    let e = Event { place: 0x1234_5678_9abc_def0, ..event(77, true, 5 * MIB, 0) };
    assert_eq!(Event::decode(&e.encode()), e);
}

#[test]
fn a_replay_counts_what_survivors_keep() {
    // Two 64 MiB blocks of 1 MiB textures; one of the first and 40 of the
    // second stay.
    let mut events: Vec<_> = (0..128).map(|i| event(0, true, MIB, i)).collect();
    events.extend((1..88).map(|i| event(1, false, 0, i)));
    events.push(event(SAMPLE_MS, false, 0, 999));
    let end = |i: usize| {
        let out = replay(&events, &LAYOUTS[i]);
        (out.samples.into_values().next().unwrap()[0], out.moved)
    };
    assert_eq!(end(0), ((128 * MIB, 41 * MIB), (0, 0)));
    // One survivor in its 16 MiB block, 40 in three, and one spare.
    assert_eq!(end(2), ((80 * MIB, 41 * MIB), (0, 0)));
    // The survivor moves; its block is the spare.
    assert_eq!(end(7), ((128 * MIB, 41 * MIB), (1, MIB)));
}

/// The table the choice is read from.
#[test]
#[ignore = "needs a recorded play"]
fn replay_a_recorded_play() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/alloc-trace.bin");
    let bytes = std::fs::read(path).expect("the run's alloc-trace.bin copied to target/");
    let events: Vec<_> = bytes.chunks_exact(RECORD).map(|r| Event::decode(r.try_into().unwrap())).collect();
    println!("{} operations over {} s; MiB held/used: at the end, mean of the second half, worst", events.len(), events.last().unwrap().ms / 1000);
    for layout in &LAYOUTS {
        let out = replay(&events, layout);
        let count = out.samples.values().map(Vec::len).max().unwrap_or(0);
        let mut total = vec![(0, 0); count];
        for ((class, category), samples) in &out.samples {
            let last = samples.last().unwrap();
            println!("    {}: class {class} category {category}: {}/{}", layout.name, last.0 / MIB, last.1 / MIB);
            // A pool made later has fewer samples: they are the last ones.
            let from = count - samples.len();
            total[from..].iter_mut().zip(samples).for_each(|(t, s)| *t = (t.0 + s.0, t.1 + s.1));
        }
        let half = &total[count / 2..];
        let mean = |part: fn(&(u64, u64)) -> u64| half.iter().map(part).sum::<u64>() / half.len().max(1) as u64 / MIB;
        let worst = total.iter().map(|t| t.0 - t.1).max().unwrap_or(0) / MIB;
        let last = total.last().copied().unwrap_or_default();
        println!(
            "{}: {}/{}, mean {}/{}, most empty {worst}, blocks made {}, moved {} of {} MiB",
            layout.name, last.0 / MIB, last.1 / MIB, mean(|t| t.0), mean(|t| t.1), out.blocks_made, out.moved.0, out.moved.1 / MIB
        );
    }
}
