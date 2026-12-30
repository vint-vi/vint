//! The lock-free granule index against the ordered map it replaces for
//! pointer queries: same answers, refusals by name, and a bench (ignored).

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::Class;
use super::index::Index;

const GRANULE: usize = 0x1_0000;
const PAGE: usize = 0x1000;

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

/// `(base, page end, committed span, class)` of synthetic blocks laid out as
/// `VirtualAlloc` lays them: granule-aligned bases, whole-granule
/// reservations, never sharing a granule.
fn blocks(rng: &mut Rng, count: usize, start: usize) -> Vec<(usize, usize, usize, Class)> {
    let mut base = start;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let committed = (1 + rng.below(80) as usize) * PAGE;
        let end = base + (1 + rng.below((committed / PAGE) as u64) as usize) * PAGE;
        let class = if rng.below(2) == 0 { Class::Objects } else { Class::Staging };
        out.push((base, end, committed, class));
        base += committed.next_multiple_of(GRANULE) + rng.below(3) as usize * GRANULE;
    }
    out
}

/// The query the index replaces: the last block at or below, its page end.
fn ordered(map: &BTreeMap<usize, (usize, Class)>, address: usize) -> Option<(usize, usize, Class)> {
    map.range(..=address)
        .next_back()
        .filter(|(_, (end, _))| address < *end)
        .map(|(base, (end, class))| (*base, *end, *class))
}

#[test]
fn the_index_answers_as_the_ordered_book_under_random_booking_cuts_and_give_backs() {
    let index = Box::new(Index::new());
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let all = blocks(&mut rng, 3000, 0x2_0000_0000);
    let mut map = BTreeMap::new();
    let mut live = vec![false; all.len()];
    let mut ends: Vec<usize> = all.iter().map(|b| b.1).collect();
    for _ in 0..40_000 {
        let i = rng.below(all.len() as u64) as usize;
        let (base, _, span, class) = all[i];
        match rng.below(4) {
            0 | 1 if !live[i] => {
                index.publish(base, all[i].1, span, class).expect("indexed");
                ends[i] = all[i].1;
                map.insert(base, (ends[i], class));
                live[i] = true;
            }
            2 if live[i] && ends[i] > base + PAGE => {
                // A tail cut: the block now ends at an earlier page.
                ends[i] = base + (1 + rng.below(((ends[i] - base) / PAGE - 1) as u64) as usize) * PAGE;
                index.publish(base, ends[i], span, class).expect("reindexed");
                map.insert(base, (ends[i], class));
            }
            3 if live[i] => {
                index.clear(base, span);
                map.remove(&base);
                live[i] = false;
            }
            _ => {}
        }
        let (probe_base, _, probe_span, _) = all[rng.below(all.len() as u64) as usize];
        let probe = probe_base + rng.below((probe_span.next_multiple_of(GRANULE) + GRANULE) as u64) as usize;
        assert_eq!(index.find(probe), ordered(&map, probe), "at {probe:#x}");
    }
}

#[test]
fn the_index_refuses_what_it_cannot_hold_by_name_and_writes_nothing() {
    let index = Box::new(Index::new());
    let name = |r: Result<(), enginehook_contract::refusal::Refusal>| r.expect_err("a refusal").name();
    assert_eq!(name(index.publish(0x1_1000, 0x1_2000, PAGE, Class::Objects)), "streamed-chunks-out-of-index");
    assert_eq!(name(index.publish(1 << 47, (1 << 47) + PAGE, PAGE, Class::Objects)), "streamed-chunks-out-of-index");
    assert_eq!(name(index.publish(0x1_0000, 0x1_0000, PAGE, Class::Objects)), "streamed-chunks-out-of-index");
    assert_eq!(name(index.publish(0x1_0000, 0x1_3000, PAGE, Class::Objects)), "streamed-chunks-out-of-index");
    assert_eq!(index.find(0x1_0000), None);
    assert_eq!(index.find(usize::MAX), None);
    index.publish(0x7FFF_FFFF_0000, 0x7FFF_FFFF_1000, GRANULE, Class::Staging).expect("the last granule");
    assert_eq!(index.find(0x7FFF_FFFF_0FFF), Some((0x7FFF_FFFF_0000, 0x7FFF_FFFF_1000, Class::Staging)));
    assert_eq!(index.find(0x7FFF_FFFF_1000), None, "past the page end, same granule");
}

/// `cargo test -p enginehook-adapter --release -- --ignored heap_free_lookup_bench --nocapture`
#[test]
#[ignore = "bench"]
fn heap_free_lookup_bench() {
    const BLOCKS: usize = 20_000;
    const LOOKUPS: usize = 2_000_000;
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let all = blocks(&mut rng, BLOCKS, 0x1F0_0000_0000);
    let map: Mutex<BTreeMap<usize, (usize, Class)>> =
        Mutex::new(all.iter().map(|b| (b.0, (b.1, b.3))).collect());
    let index = Box::new(Index::new());
    for b in &all {
        index.publish(b.0, b.1, b.2, b.3).expect("indexed");
    }
    let probes: Vec<usize> = (0..LOOKUPS)
        .map(|_| {
            let b = all[rng.below(BLOCKS as u64) as usize];
            b.0 + rng.below((b.1 - b.0) as u64) as usize
        })
        .collect();
    let time = |f: &dyn Fn(usize) -> bool| {
        let start = std::time::Instant::now();
        let hits = probes.iter().filter(|&&p| f(p)).count();
        assert_eq!(hits, LOOKUPS);
        start.elapsed().as_nanos() as f64 / LOOKUPS as f64
    };
    let old = time(&|p| ordered(&map.lock().expect("lock"), p).is_some());
    let new = time(&|p| index.find(std::hint::black_box(p)).is_some());
    println!("heap-free lookup, {BLOCKS} blocks: mutex+BTreeMap {old:.1} ns, granule index {new:.1} ns");
}

#[test]
fn a_slab_block_is_told_apart_from_a_chunk() {
    let index = Index::new();
    index.publish_block(0x2_0000, 0x2_1000, GRANULE, Class::Objects, true).expect("slab");
    index.publish_block(0x3_0000, 0x3_2000, GRANULE, Class::Staging, false).expect("chunk");
    assert_eq!(index.find_block(0x2_0800), Some(((0x2_0000, 0x2_1000, Class::Objects), true)));
    assert_eq!(index.find_block(0x3_1FFF), Some(((0x3_0000, 0x3_2000, Class::Staging), false)));
    assert_eq!(index.find(0x2_0800), Some((0x2_0000, 0x2_1000, Class::Objects)));
}
