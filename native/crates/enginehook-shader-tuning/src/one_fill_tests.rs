//! Two loops that bring words into group memory, a wait behind each and work on
//! the first part between them, as the title's pass has them.

use crate::build::{Build, bytes, whole};
use crate::one_fill::{SECOND, at_once};
use crate::run::{Memory, run};
use enginehook_decompiler::clean::*;

const LANES: u32 = 64;
const WORDS: u32 = 100;

/// What of the form is another one.
#[derive(Clone, Copy, PartialEq)]
enum Other {
    Nothing,
    /// The second loop begins one word further.
    Start,
    /// It writes into the first part.
    Part,
    /// It reads what the program writes.
    Source,
    /// The work between them reads the second part.
    Early,
    /// The second loop's place hangs on that work.
    Late,
}

fn program(other: Other) -> Clean {
    let mut b = Build::new([8, 8, 1]);
    b.p.group_bytes = 2 * SECOND;
    let [near, far] = [1, 2].map(|slot| whole(b.resource(Class::Read, Shape::Bytes, Bound::Root { slot })));
    let out = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 3 }));
    let lane = b.input(Input::GroupIndex, Ty::U32);
    let [zero, one, two, step, end, last] = [0, 1, 2, LANES, WORDS, WORDS - 1].map(|k| b.u32(k));
    let own = b.make(Op::ShiftLeft, Ty::U32, &[lane, two]);
    let counter = b.join(zero);
    let inside = b.less(lane, end);
    let fill = |b: &mut Build, first: Value, from: Binding, more: Value, fixed: u32| {
        b.choose(inside, |b| {
            b.line(Stmt::Set(counter, first));
            b.turns(|b, name| {
                let n = b.read(counter);
                let at = b.make(Op::ShiftLeft, Ty::U32, &[n, two]);
                let source = b.make(Op::IntAdd, Ty::U32, &[at, more]);
                let word = b.load(from, bytes(source, 0), Ty::U32);
                b.store(None, bytes(at, fixed), word);
                let next = b.make(Op::IntAdd, Ty::U32, &[n, step]);
                let again = b.less(next, end);
                b.line(Stmt::Set(counter, next));
                b.choose(again, |_| {}, |b| b.line(Stmt::Break(name)));
            });
        }, |_| {});
        b.make(Op::IntAdd, Ty::U32, &[lane, one]);
        b.effect(Op::GroupBarrier { meets: true });
    };
    fill(&mut b, lane, near, zero, 0);
    // A word of another lane, which only the wait makes ready.
    let turned = b.make(Op::IntSub, Ty::U32, &[last, lane]);
    let turned = b.make(Op::ShiftLeft, Ty::U32, &[turned, two]);
    let early = if other == Other::Early { SECOND } else { 0 };
    let x = b.load(None, bytes(turned, early), Ty::U32);
    b.store(out, bytes(own, 0), x);
    let first = if other == Other::Start { b.make(Op::IntAdd, Ty::U32, &[lane, one]) } else { lane };
    let late = b.make(Op::And, Ty::U32, &[x, two]);
    let late = b.make(Op::ShiftLeft, Ty::U32, &[late, two]);
    let from = if other == Other::Source { out } else { far };
    let more = if other == Other::Late { late } else { zero };
    fill(&mut b, first, from, more, if other == Other::Part { SECOND - 8 } else { SECOND });
    let y = b.load(None, bytes(turned, SECOND), Ty::U32);
    let z = b.load(None, bytes(turned, 0), Ty::U32);
    let sum = b.make(Op::IntAdd, Ty::U32, &[y, z]);
    b.store(out, bytes(own, 4 * LANES), sum);
    b.finish()
}

#[test]
fn both_parts_are_what_they_were_in_half_the_turns() {
    let p = program(Other::Nothing);
    let mut after = p.clone();
    assert!(at_once(&mut after));
    check::check(&after).unwrap();
    let words = |seed: u32| (0..WORDS).map(|n| (n + seed).wrapping_mul(0x9e37_79b9)).collect::<Vec<_>>();
    let mut left = vec![];
    let turns = [&p, &after].map(|p| {
        let buffers = vec![words(1), words(500), vec![7; 2 * LANES as usize]];
        let mut memory = Memory { buffers, group_is_held: true, ..Memory::default() };
        let turns = run(p, [1, 1, 1], &mut memory).unwrap();
        left.push(memory);
        turns
    });
    assert_eq!(left[0], left[1]);
    assert!(left[0].buffers[2].iter().all(|&word| word != 7));
    assert_eq!(turns[0], 2 * turns[1]);
}

#[test]
fn another_form_is_left_alone() {
    for other in [Other::Start, Other::Part, Other::Source, Other::Early, Other::Late] {
        let mut p = program(other);
        let before = p.clone();
        assert!(!at_once(&mut p));
        assert_eq!(p, before);
    }
}
