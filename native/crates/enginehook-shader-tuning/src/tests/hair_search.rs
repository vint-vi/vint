//! Records whose ranges ascend, asked one after the other by each lane. With the
//! row every lane finds the same one, or none, in fewer turns.

use crate::build::{Build, bytes, whole};
use crate::hair_search::by_halves;
use crate::run::{Memory, run};
use enginehook_decompiler::clean::*;

const WORDS: usize = 6;
const START: u32 = 0x0FFF_FFFF;
const NONE: u32 = u32::MAX;

/// What of the form is another one.
#[derive(Clone, Copy, PartialEq)]
enum Other {
    Nothing,
    /// The group is 32 lanes.
    Group,
    /// The first record is not asked.
    Second,
    /// The end of a range is in it.
    End,
    /// Something is stored on the way.
    Store,
    /// Two records a turn.
    Step,
}

/// Each lane writes the number of its index's record and that one's last word.
fn program(other: Other) -> Clean {
    let mut b = Build::new([if other == Other::Group { 32 } else { 64 }, 1, 1]);
    let records = whole(b.resource(Class::Read, Shape::Structured { stride: 4 * WORDS as u32 }, Bound::Root { slot: 1 }));
    let out = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 2 }));
    let id = b.input(Input::DispatchThread(0), Ty::U32);
    let [first, count] = [0, 1].map(|word| b.input(Input::RootConstant { slot: 0, word }, Ty::U32));
    let [zero, one, two, three, bits, length, none] = [0, 1, 2, 3, START, 0x01FF_FFFF, NONE].map(|k| b.u32(k));
    let word = |b: &mut Build, index: Value, n: u32| {
        b.load(records, Address::Element { index, byte: Offset { value: None, fixed: 4 * n } }, Ty::U32)
    };
    let found = b.join(none);
    let some = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[count, zero]);
    b.choose(some, |b| {
        let counter = b.join(if other == Other::Second { one } else { zero });
        b.turns(|b, name| {
            let n = b.read(counter);
            let record = b.make(Op::IntAdd, Ty::U32, &[first, n]);
            let start = word(b, record, 2);
            let start = b.make(Op::And, Ty::U32, &[start, bits]);
            let size = word(b, record, 3);
            let size = b.make(Op::And, Ty::U32, &[size, length]);
            let end = b.make(Op::IntAdd, Ty::U32, &[start, size]);
            if other == Other::Store {
                b.store(out, bytes(None, 0), n);
            }
            let low = b.make(Op::Compare(Compare::UnsignedLe), Ty::BOOL, &[start, id]);
            let how = if other == Other::End { Compare::UnsignedLe } else { Compare::UnsignedLt };
            let high = b.make(Op::Compare(how), Ty::BOOL, &[id, end]);
            let held = b.make(Op::BoolAnd, Ty::BOOL, &[low, high]);
            b.choose(held, |b| {
                b.line(Stmt::Set(found, record));
                b.line(Stmt::Break(name));
            }, |b| {
                let next = b.make(Op::IntAdd, Ty::U32, &[n, if other == Other::Step { two } else { one }]);
                let done = b.make(Op::Compare(Compare::UnsignedLe), Ty::BOOL, &[count, next]);
                b.line(Stmt::Set(counter, next));
                b.choose(done, |b| {
                    b.line(Stmt::Set(found, none));
                    b.line(Stmt::Break(name));
                }, |_| {});
            });
        });
    }, |_| {});
    let record = b.read(found);
    let some = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[record, none]);
    b.choose(some, |b| {
        let last = word(b, record, 5);
        let at = b.make(Op::ShiftLeft, Ty::U32, &[id, three]);
        b.store(out, bytes(at, 0), record);
        b.store(out, bytes(at, 4), last);
    }, |_| {});
    b.finish()
}

/// Records of these sizes, one range behind the other.
fn records(sizes: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let mut start = 0;
    let all = sizes.into_iter().enumerate().flat_map(|(n, size)| {
        let record = [NONE, NONE, start, size, NONE, 1000 + n as u32];
        start += size;
        record
    });
    all.collect()
}

/// The turns of the program and of the one with the row, which stores the same.
fn turns(records: &[u32], first: u32, count: u32) -> [u32; 2] {
    let all = records.chunks(WORDS).last().map_or(0, |r| r[2] + r[3]);
    // One group past the last index.
    let groups = all.div_ceil(64) + 1;
    let p = program(Other::Nothing);
    let mut after = p.clone();
    assert!(by_halves(&mut after));
    check::check(&after).unwrap();
    let mut lets: Vec<_> = after.bodies.iter().flatten().filter_map(|s| if let Stmt::Let(v) = s { Some(v.0) } else { None }).collect();
    let lines = lets.len();
    lets.sort_unstable();
    lets.dedup();
    assert_eq!(lets.len(), lines, "a line stands twice");
    let mut left = vec![];
    let turns = [&p, &after].map(|p| {
        let buffers = vec![records.to_vec(), vec![7; 128 * groups as usize]];
        let mut memory = Memory { buffers, root: vec![vec![first, count]], ..Memory::default() };
        let turns = run(p, [groups, 1, 1], &mut memory).unwrap();
        left.push(memory.buffers.remove(1));
        turns
    });
    assert!(left[0] == left[1], "{count} records from {first}");
    // Each index of the records asked has its own.
    let own = records.chunks(WORDS).enumerate().skip(first as usize).take(count as usize);
    for (n, r) in own {
        assert!((r[2]..r[2] + r[3]).all(|id| left[1][2 * id as usize] == n as u32));
    }
    turns
}

/// Sizes that hang on the number alone, up to `most`.
fn size(n: u32, most: u32) -> u32 {
    (n.wrapping_mul(0x9E37_79B9) >> 7) % most + 1
}

#[test]
fn every_index_has_the_record_it_had() {
    let list = records((0..90).map(|n| 6 * size(n, 12)));
    for count in [0, 1, 2, 3, 63, 64, 65, 90] {
        turns(&list, 0, count);
    }
    // A part of the list: indices in front of it and behind it have none.
    for (first, count) in [(5, 22), (20, 1), (89, 1), (1, 64), (3, 65)] {
        turns(&list, first, count);
    }
}

#[test]
fn many_records_start_in_one_wave() {
    turns(&records((0..200).map(|n| size(n, 3))), 0, 200);
    turns(&records([1; 200]), 0, 200);
    // Empty ones share their start with the next, more of them than lanes.
    for empty in [1, 62, 63, 64, 110] {
        let sizes = |n: u32| if n % (empty + 2) < 2 { 6 * size(n, 9) } else { 0 };
        turns(&records((0..230).map(sizes)), 0, 230);
        turns(&records((0..empty).map(|_| 0).chain([90])), 0, empty + 1);
        turns(&records([90].into_iter().chain((0..empty).map(|_| 0))), 0, empty + 1);
    }
}

#[test]
fn a_thousand_records_take_few_turns() {
    let [before, after] = turns(&records((0..1024).map(|n| size(n, 4))), 0, 1024);
    assert!(after * 20 < before, "{after} of {before}");
    // Past the 1024 the engine has room for, too.
    turns(&records((0..4200).map(|n| n % 7 / 6)), 0, 4200);
}

#[test]
fn another_form_is_left_alone() {
    for other in [Other::Group, Other::Second, Other::End, Other::Store, Other::Step] {
        let mut p = program(other);
        let before = p.clone();
        assert!(!by_halves(&mut p));
        assert_eq!(p, before);
    }
}
