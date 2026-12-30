//! A store against a plain map: random fills, supersessions, removals,
//! passes and passes that end early; and the plan alone on random layouts.

use std::collections::BTreeMap;

use super::*;

/// A small generator of its own: the same run every time.
struct Rng(u64);

impl Rng {
    fn next(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }

    /// Mostly small lengths, a few large ones.
    fn len(&mut self) -> usize {
        let most = [40, 400, 4000, 60_000][self.next(4) as usize];
        1 + self.next(most) as usize
    }
}

fn check(root: &Path, map: &BTreeMap<u32, Vec<u8>>, what: &str) {
    let s = AssetStore::open_read(root, "assets", &ident()).unwrap();
    assert_eq!(s.len(), map.len(), "{what}");
    let mut out = Vec::new();
    for (&n, bytes) in map {
        s.read_stored(key(n), &mut out).unwrap().unwrap_or_else(|| panic!("{what}: key {n}"));
        assert!(&out == bytes, "{what}: key {n}");
    }
}

#[test]
fn a_store_answers_as_a_map_through_fills_and_passes() {
    let any = Compaction { min_permille: 0, min_bytes: 1 };
    for seed in 1..=12u64 {
        let dir = tempfile::tempdir().unwrap();
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut map: BTreeMap<u32, Vec<u8>> = BTreeMap::new();
        for step in 0..12 {
            let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
            let mut changed = std::collections::HashSet::new();
            for _ in 0..rng.next(120) {
                let n = rng.next(300) as u32;
                if !changed.insert(n) {
                    continue;
                }
                if rng.next(3) == 0 {
                    s.drop_wait(key(n)).unwrap();
                    map.remove(&n);
                } else {
                    let mut bytes = vec![0; rng.len()];
                    bytes.iter_mut().for_each(|b| *b = rng.next(256) as u8);
                    s.put_replace_wait(key(n), 1, 1, bytes.clone()).unwrap();
                    map.insert(n, bytes);
                }
            }
            s.finish().unwrap();
            drop(s);
            let fail = [Fail::None, Fail::None, Fail::Cut, STEPS[rng.next(6) as usize]][rng.next(4) as usize];
            let _ = compact_at(dir.path(), "assets", &ident(), &any, &never(), &|_, _| {}, fail);
            check(dir.path(), &map, &format!("seed {seed}, step {step}, {fail:?}"));
        }
        let r = AssetStore::compact(dir.path(), "assets", &ident(), &any, &never(), &|_, _| {}).unwrap();
        assert!(r.moved <= 2 * r.dead);
        check(dir.path(), &map, "at the end");
    }
}

/// Layouts of `count` payloads of mean length near `mean`, the first part of
/// them dead by runs of about `run`.
fn layout(rng: &mut Rng, count: usize, mean: u64, run: u64) -> Vec<Extent> {
    let mut out = Vec::new();
    let (mut at, mut left, mut dead) = (0, 0, false);
    for i in 0..count {
        if left == 0 {
            (left, dead) = (1 + rng.next(2 * run), rng.next(100) < 58);
        }
        left -= 1;
        let len = 1 + rng.next(mean) * (1 + rng.next(4));
        if !dead || i > count * 2 / 3 {
            out.push(Extent { offset: at, len });
        }
        at += len;
    }
    out
}

#[test]
fn a_plan_overwrites_no_live_byte_and_leaves_little() {
    let mut rng = Rng(77);
    for (mean, run) in [(100, 1), (30_000, 1), (30_000, 3), (30_000, 40)] {
        let before = layout(&mut rng, 30_000, mean, run);
        let plan = plan(&before);
        let after = plan.applied(&before);
        let live: u64 = before.iter().map(|e| e.len).sum();
        let end = before.last().unwrap().end();
        assert_eq!(after.last().unwrap().end(), plan.len);
        assert!(after.windows(2).all(|w| w[0].end() <= w[1].offset), "two payloads on one byte");
        let mut taken: Vec<Extent> = before.iter().zip(&plan.to).filter(|(e, to)| e.offset != **to).map(|(e, &offset)| Extent { offset, len: e.len }).collect();
        let moved: u64 = taken.iter().map(|e| e.len).sum();
        taken.extend(&before);
        taken.sort_unstable_by_key(|e| e.offset);
        assert!(taken.windows(2).all(|w| w[0].end() <= w[1].offset), "a target on a live byte");
        println!("mean {mean} run {run}: file {end} live {live} moved {moved} left {} ({:.3} %)", plan.len - live, (plan.len - live) as f64 * 100.0 / live as f64);
        assert!(moved <= end - live && plan.len - live < live / 50);
    }
}
