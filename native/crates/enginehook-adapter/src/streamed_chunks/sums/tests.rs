use std::collections::BTreeMap;

use super::super::tests::book_alone;
use super::super::{Home, Kind, SLAB_BLOCK, alloc, release, with_book};
use super::*;

/// A small generator with a fixed seed: the series is the same every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }
}

fn block(random: &mut Random) -> Block {
    let committed = 1 + random.below(32) as usize;
    Block {
        size: committed * 0x1000 - random.below(0x1000) as usize,
        class: if random.below(2) == 0 { Class::Objects } else { Class::Staging },
        kind: if random.below(8) == 0 { Kind::SlabBlock } else { Kind::Chunk },
        generation: 1,
        committed,
        whole: true,
        released: false,
        dropped: 0,
        textures: false,
        home: if random.below(6) == 0 { Home::Nowhere } else { Home::Ram },
        fill: Default::default(),
        #[cfg(feature = "telemetry")]
        store: random.below(5) as usize,
    }
}

/// Every kind of write the seam makes to a live block, and some it never
/// makes (a move to the other class, to another store): the sums follow
/// whatever is written between `sub` and `add`.
fn write(block: &mut Block, random: &mut Random) {
    match random.below(8) {
        0 => {
            block.size = 1 + random.below(block.size as u64) as usize;
            block.whole = false;
        }
        1 => {
            block.released = true;
            block.whole = false;
        }
        2 => {
            block.whole = false;
            block.dropped += random.below((block.committed - block.dropped) as u64 + 1) as usize;
        }
        3 => block.class = if block.class == Class::Objects { Class::Staging } else { Class::Objects },
        4 => block.home = if block.home == Home::Ram { Home::Nowhere } else { Home::Ram },
        5 => block.kind = if block.kind == Kind::Chunk { Kind::SlabBlock } else { Kind::Chunk },
        6 => block.released = !block.released,
        _ => {
            #[cfg(feature = "telemetry")]
            {
                block.store = random.below(5) as usize;
            }
        }
    }
}

#[test]
fn the_kept_sums_equal_a_full_count_after_a_random_series() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut live: BTreeMap<usize, Block> = BTreeMap::new();
    let mut sums = Sums::default();
    let (mut adds, mut removes, mut writes) = (0, 0, 0);
    for step in 0..200_000 {
        let base = random.below(600) as usize;
        match (live.get_mut(&base), random.below(3)) {
            (None, _) => {
                let new = block(&mut random);
                sums.add(&new);
                live.insert(base, new);
                adds += 1;
            }
            (Some(old), 0) => {
                sums.sub(old);
                live.remove(&base);
                removes += 1;
            }
            (Some(old), _) => {
                sums.sub(old);
                write(old, &mut random);
                sums.add(old);
                writes += 1;
            }
        }
        if step % 64 == 0 {
            assert_eq!(sums, Sums::of(live.values()), "step {step}");
        }
    }
    assert!(adds > 10_000 && removes > 10_000 && writes > 10_000, "{adds} {removes} {writes}");
    assert_eq!(sums, Sums::of(live.values()));
    // Emptied, nothing is left over in any sum.
    for old in live.values() {
        sums.sub(old);
    }
    assert_eq!(sums, Sums::default());
}

/// The same through the seam itself: asks, give-backs and tail give-backs of
/// real chunks, the book's own sums against a count of its blocks each step.
#[test]
fn the_books_sums_equal_a_count_of_its_blocks_through_asks_and_give_backs() {
    let _alone = book_alone();
    let counted = || with_book(|book| assert_eq!(book.sums, Sums::of(book.live.values())));
    let mut random = Random(0xD1B5_4A32_D192_ED03);
    // base, size as booked now, class, kind.
    let mut mine: Vec<(usize, usize, u32, Kind)> = Vec::new();
    counted();
    for _ in 0..600 {
        match random.below(4) {
            0 | 1 => {
                let (size, class, kind) = if random.below(5) == 0 {
                    (SLAB_BLOCK, 1, Kind::SlabBlock)
                } else {
                    (0x1000 + random.below(0x20_000) as usize, random.below(2) as u32, Kind::Chunk)
                };
                let base = alloc(size, class, kind).expect("a block") as usize;
                mine.push((base, size, class, kind));
            }
            2 if !mine.is_empty() => {
                let (base, size, class, kind) = mine.swap_remove(random.below(mine.len() as u64) as usize);
                release(base, size, class, kind).expect("given back");
            }
            3 if !mine.is_empty() => {
                // The tail of a chunk of three pages or more, from a page of its middle.
                let at = random.below(mine.len() as u64) as usize;
                let (base, size, class, kind) = mine[at];
                let end = size.next_multiple_of(0x1000);
                if kind == Kind::Chunk && end >= 0x3000 {
                    let keep = 0x1000 * (1 + random.below((end / 0x1000 - 1) as u64) as usize);
                    release(base + keep, end - keep, class, kind).expect("the tail given back");
                    mine[at].1 = keep;
                }
            }
            _ => {}
        }
        counted();
    }
    for (base, size, class, kind) in mine {
        release(base, size, class, kind).expect("given back");
    }
    counted();
}
