//! The title's pass by hand: a lane for a tile, a turn for a bin, a turn for a
//! job. Rewritten it leaves every word where it was, in fewer turns.

use crate::build::{Build, bytes, whole};
use crate::ray_jobs::share;
use crate::run::{Memory, run};
use enginehook_decompiler::clean::*;

const BINS: u32 = 8;
const ROOM: usize = 4096;
const TEXEL: fn(Value) -> Address = |v| Address::Texel([Some(v), None, None, None]);

/// `count`: the bit a job's number of rays starts at.
fn program(count: u32) -> Clean {
    let mut b = Build::new([64, 1, 1]);
    let [counts, starts, jobs] = [(Class::Read, 1), (Class::Write, 4), (Class::Write, 4)].map(|(class, channels)| {
        let r = b.resource(class, Shape::Texels, Bound::Heap);
        b.p.resources[r.0 as usize].channels = channels;
        whole(r)
    });
    let counter = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 4 }));
    let id = b.input(Input::DispatchThread(0), Ty::U32);
    let [tiles, pages] = [0, 1].map(|word| b.input(Input::RootConstant { slot: 0, word }, Ty::U32));
    let k = |b: &mut Build, ks: [u32; 8]| ks.map(|k| b.u32(k));
    let [zero, one, three, five, up, bins, last, all] = k(&mut b, [0, 1, 3, 5, 31, BINS, count, u32::MAX]);
    let mask = b.u32((1 << count) - 1);
    let fifteen = b.u32(15);
    let four = Ty::of(Scalar::U32, 4);
    let inside = b.less(id, tiles);
    b.choose(inside, |b| {
        let page = b.make(Op::IntMul, Ty::U32, &[id, pages]);
        let own = b.make(Op::ShiftLeft, Ty::U32, &[id, three]);
        let page = b.make(Op::ShiftLeft, Ty::U32, &[page, fifteen]);
        let (bin, sum) = (b.join(zero), b.join(zero));
        b.turns(|b, name| {
            let (n, start) = (b.read(bin), b.read(sum));
            let at = b.make(Op::IntAdd, Ty::U32, &[n, own]);
            let rays = b.load(counts, TEXEL(at), Ty::U32);
            let word = b.make(Op::Vector, four, &[start; 4]);
            b.store(starts, TEXEL(at), word);
            let some = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[zero, rays]);
            b.choose(some, |b| {
                let n = b.make(Op::IntAdd, Ty::U32, &[up, rays]);
                let n = b.make(Op::ShiftRight, Ty::U32, &[n, five]);
                let total = b.make(Op::Reduce(Scan::IntAdd), Ty::U32, &[n]);
                let first = b.make(Op::IsFirstLane, Ty::BOOL, &[]);
                let taken = b.join(zero);
                b.choose(first, |b| {
                    let v = b.atomic(counter, bytes(None, 0), Atomic::Add, total, None);
                    b.line(Stmt::Set(taken, v));
                }, |_| {});
                let taken = b.read(taken);
                let taken = b.make(Op::FirstLane, Ty::U32, &[taken]);
                let below = b.make(Op::ScanBelow(Scan::IntAdd), Ty::U32, &[n]);
                let place = b.make(Op::IntAdd, Ty::U32, &[taken, below]);
                let end = b.make(Op::IntAdd, Ty::U32, &[all, n]);
                let rest = b.make(Op::ShiftLeft, Ty::U32, &[rays, last]);
                let job = b.join(zero);
                b.turns(|b, name| {
                    let j = b.read(job);
                    let full = b.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[j, end]);
                    let ray = b.make(Op::ShiftLeft, Ty::U32, &[j, five]);
                    let at = b.make(Op::IntAdd, Ty::U32, &[j, place]);
                    let ray = b.make(Op::IntAdd, Ty::U32, &[ray, start]);
                    let ray = b.make(Op::IntAdd, Ty::U32, &[ray, page]);
                    let next = b.make(Op::IntAdd, Ty::U32, &[j, one]);
                    let rest = b.make(Op::Select, Ty::U32, &[full, rest, zero]);
                    let ray = b.make(Op::And, Ty::U32, &[ray, mask]);
                    let word = b.make(Op::Or, Ty::U32, &[ray, rest]);
                    let word = b.make(Op::Vector, four, &[word; 4]);
                    b.store(jobs, TEXEL(at), word);
                    b.line(Stmt::Set(job, next));
                    let done = b.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[next, n]);
                    b.choose(done, |b| b.line(Stmt::Break(name)), |_| {});
                });
                let end = b.make(Op::IntAdd, Ty::U32, &[rays, start]);
                b.line(Stmt::Set(sum, end));
            }, |_| {});
            let next = b.make(Op::IntAdd, Ty::U32, &[n, one]);
            b.line(Stmt::Set(bin, next));
            let done = b.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[next, bins]);
            b.choose(done, |b| b.line(Stmt::Break(name)), |_| {});
        });
    }, |_| {});
    b.finish()
}

/// Two groups of tiles, of which `tiles` are in the grid.
fn memory(tiles: u32, rays: impl Fn(u32) -> u32) -> Memory {
    let texels = 128 * BINS;
    let buffers = vec![(0..texels).map(rays).collect(), vec![7; 4 * texels as usize], vec![7; 4 * ROOM], vec![5]];
    Memory { buffers, whole: vec![0, 1, 2], root: vec![vec![tiles, 3]], ..Memory::default() }
}

/// The turns of the program and of the one with the row, which stores the same.
fn turns(memory: &Memory) -> [u32; 2] {
    let p = program(27);
    let mut after = p.clone();
    assert!(share(&mut after));
    check::check(&after).unwrap();
    let mut left = vec![];
    let turns = [&p, &after].map(|p| {
        let mut memory = memory.clone();
        let turns = run(p, [2, 1, 1], &mut memory).unwrap();
        left.push(memory);
        turns
    });
    assert!(left[0] != *memory && left[0] == left[1]);
    turns
}

#[test]
fn every_job_is_where_it_was() {
    // Sizes around those of a job and of a wave, and tiles past the grid.
    let sizes = [0, 0, 1, 31, 32, 33, 0, 64, 2047, 2048, 2049, 100];
    turns(&memory(100, |n| sizes[(n * n + n / 7) as usize % sizes.len()] / (1 + n / 400)));
    // The upper half of the wave alone, the last lane, no tile with rays.
    turns(&memory(128, |n| if n / BINS % 64 > 40 { n % 70 } else { 0 }));
    turns(&memory(64, |n| if n / BINS == 63 { 900 } else { 0 }));
    turns(&memory(9, |_| 0));
}

#[test]
fn a_dozen_tiles_with_many_rays_take_fewer_turns() {
    let [before, after] = turns(&memory(12, |n| 300 * (n % 13)));
    assert!(after * 2 < before, "{after} of {before}");
}

#[test]
fn another_program_is_left_alone() {
    let mut p = program(26);
    let before = p.clone();
    assert!(!share(&mut p));
    assert_eq!(p, before);
}
