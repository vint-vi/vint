//! The pool's block choice: the bitmaps of [`Rooms`] give the blocks in the
//! order of the ordered set of `(bound, block)` they replace, on bounds made
//! by real range allocators. CPU-only. A bench (ignored) compares the two.

use std::collections::BTreeSet;

use super::range::{RangeAllocator, RangeHandle};
use super::rooms::Rooms;

const G: u64 = 256;
const MIB: u64 = 1 << 20;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// The old lookup: `range((need, 0)..).take(n)` over the ordered set.
fn ordered(set: &BTreeSet<(u64, u32)>, need: u64, n: usize) -> Vec<u32> {
    set.range((need, 0)..).take(n).map(|&(_, i)| i).collect()
}

struct Model {
    blocks: Vec<(RangeAllocator, Vec<RangeHandle>, u64)>,
    set: BTreeSet<(u64, u32)>,
    rooms: Rooms,
}

impl Model {
    fn new(rng: &mut Rng, count: usize, block: u64, granule: u64) -> Self {
        let mut m = Self { blocks: Vec::new(), set: BTreeSet::new(), rooms: Rooms::new(granule) };
        for i in 0..count {
            m.blocks.push((RangeAllocator::new(block, granule).expect("range"), Vec::new(), 0));
            m.refile(i);
            // Start the blocks at different fills.
            for _ in 0..rng.below(8) {
                m.step(rng, i, block / 8);
            }
        }
        m
    }

    /// The pool's refile: the old set and the bitmaps get the same changes.
    fn refile(&mut self, i: usize) {
        let (range, _, filed) = &mut self.blocks[i];
        self.set.remove(&(*filed, i as u32));
        self.rooms.unfile(*filed, i as u32);
        *filed = range.largest_free_bound();
        if *filed > 0 {
            self.set.insert((*filed, i as u32));
        }
        self.rooms.file(*filed, i as u32);
    }

    /// One alloc or free in block `i`, then its refile.
    fn step(&mut self, rng: &mut Rng, i: usize, largest: u64) {
        let (range, live, _) = &mut self.blocks[i];
        if live.is_empty() || rng.below(2) == 0 {
            let align = G << rng.below(4);
            if let Ok(r) = range.alloc(1 + rng.below(largest), align) {
                live.push(r.handle);
            }
        } else {
            let h = live.swap_remove(rng.below(live.len() as u64) as usize);
            range.free(h).expect("free");
        }
        self.refile(i);
    }
}

#[test]
fn the_bitmaps_choose_the_blocks_the_ordered_set_chose() {
    for (seed, granule, block) in [(1u64, G, 4 * MIB), (7, 64 << 10, 64 * MIB), (99, 4096, MIB)] {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ seed);
        let mut m = Model::new(&mut rng, 300, block, granule);
        for _ in 0..30_000 {
            let i = rng.below(m.blocks.len() as u64) as usize;
            m.step(&mut rng, i, block / 4);
            let need = 1 + rng.below(block + block / 4);
            for n in [4, 1] {
                let mut out = [0u32; 4];
                let got = m.rooms.first_at_least(need, &mut out[..n]);
                assert_eq!(out[..got], ordered(&m.set, need, n)[..], "need {need} n {n}");
            }
        }
        m.rooms.clear();
        assert_eq!(m.rooms.first_at_least(1, &mut [0u32; 4]), 0);
    }
}

#[test]
fn a_bound_of_zero_is_never_filed_and_a_missing_block_unfiles_nothing() {
    let mut rooms = Rooms::new(G);
    rooms.file(0, 3);
    rooms.unfile(4096, 200);
    assert_eq!(rooms.first_at_least(1, &mut [0u32; 4]), 0);
    rooms.file(4096, 70);
    rooms.file(4096, 2);
    let mut out = [0u32; 4];
    assert_eq!(rooms.first_at_least(4096, &mut out), 2);
    assert_eq!(out[..2], [2, 70]);
    assert_eq!(rooms.first_at_least(4097, &mut out), 0);
    assert_eq!(rooms.first_at_least(u64::MAX, &mut out), 0);
}

/// `cargo test -p enginehook-d3d12 --release --lib -- --ignored pool_block_choice_bench --nocapture`
#[test]
#[ignore = "bench"]
fn pool_block_choice_bench() {
    const BLOCKS: usize = 300;
    const OPS: usize = 2_000_000;
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let m = Model::new(&mut rng, BLOCKS, 64 * MIB, 64 << 10);
    // One allocation's work: four candidates, the sure block, a refile.
    let plan: Vec<(u64, u32, u64)> = (0..OPS)
        .map(|_| {
            let i = rng.below(BLOCKS as u64) as usize;
            (1 + rng.below(16 * MIB), i as u32, m.blocks[i].2)
        })
        .collect();
    let mut set = m.set.clone();
    let start = std::time::Instant::now();
    let mut sum = 0u64;
    for &(need, i, bound) in &plan {
        sum += set.range((need, 0)..).take(4).map(|&(_, b)| u64::from(b)).sum::<u64>();
        sum += set.range((need + MIB, 0)..).next().map_or(0, |&(_, b)| u64::from(b));
        set.remove(&(bound, i));
        set.insert((bound, i));
    }
    let old = start.elapsed().as_nanos() as f64 / OPS as f64;
    let mut rooms = m.rooms;
    let start = std::time::Instant::now();
    let mut sum2 = 0u64;
    for &(need, i, bound) in &plan {
        let mut out = [0u32; 4];
        let n = rooms.first_at_least(std::hint::black_box(need), &mut out);
        sum2 += out[..n].iter().map(|&b| u64::from(b)).sum::<u64>();
        let mut first = [0u32; 1];
        if rooms.first_at_least(need + MIB, &mut first) == 1 {
            sum2 += u64::from(first[0]);
        }
        rooms.unfile(bound, i);
        rooms.file(bound, i);
    }
    let new = start.elapsed().as_nanos() as f64 / OPS as f64;
    assert_eq!(sum, sum2, "same choices");
    println!("pool block choice, {BLOCKS} blocks: BTreeSet {old:.1} ns, bitmaps {new:.1} ns per allocation");
}
