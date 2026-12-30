//! A march by hand: steps that read a texel, walk a loop behind a condition, and
//! then read at places of their number, one of these behind a condition.

use crate::build::{Build, bytes, whole};
use crate::run::{Memory, Texture, run};
use crate::step_reads::{EVERY, together};
use enginehook_decompiler::clean::check::check;
use enginehook_decompiler::clean::*;

/// What of the form is another one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Other {
    Nothing,
    /// The place of one read hangs on the read before it.
    Late,
    /// A store stands between the shadows and the reads.
    Stored,
    /// The texture is written.
    Written,
    /// The march goes on past the most where another question says so.
    GoesOn,
    /// The number starts at one that nobody knows.
    Starts,
    /// The number grows by two.
    Strides,
    /// No read stands behind a condition.
    Bare,
}

const LANES: usize = 64;

/// Steps for each lane until their number is past `most`, or the sum past `end`.
fn program(other: Other, most: u32, end: u32) -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let shape = Shape::Texture2D { array: false, samples: false };
    let class = if other == Other::Written { Class::Write } else { Class::Read };
    let views = [1, 2].map(|slot| {
        let r = b.resource(class, shape, Bound::Root { slot });
        b.p.resources[r.0 as usize].channels = 1;
        whole(r)
    });
    let out = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 3 }));
    let at = [0, 1].map(|n| b.input(Input::DispatchThread(n), Ty::U32));
    let lane = b.input(Input::GroupIndex, Ty::U32);
    let [zero, one, two, three, seven, most, end] = [0, 1, 2, 3, 7, most, end].map(|k| b.u32(k));
    let own = b.make(Op::ShiftLeft, Ty::U32, &[lane, two]);
    let texel = |x: Value, y: Value| Address::Texel([Some(x), Some(y), None, None]);
    let turn = b.join(if other == Other::Starts { at[0] } else { zero });
    let sum = b.join(zero);
    b.turns(|b, name| {
        let n = b.read(turn);
        let so_far = b.read(sum);
        let place = |b: &mut Build, k: u32| {
            let k = b.u32(k);
            let x = b.make(Op::IntAdd, Ty::U32, &[at[0], n]);
            let x = b.make(Op::IntAdd, Ty::U32, &[x, k]);
            b.make(Op::And, Ty::U32, &[x, seven])
        };
        let x = place(b, 0);
        let mut all = b.load(views[0], texel(x, at[1]), Ty::U32);
        // The shadows: a small walk, in some lanes.
        let odd = b.make(Op::And, Ty::U32, &[all, one]);
        let odd = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[odd, zero]);
        let shade = b.join(zero);
        b.choose(
            odd,
            |b| {
                let k = b.join(zero);
                b.turns(|b, name| {
                    let now = b.read(k);
                    let dark = b.load(views[1], texel(now, at[1]), Ty::U32);
                    b.line(Stmt::Set(shade, dark));
                    let next = b.make(Op::IntAdd, Ty::U32, &[now, one]);
                    b.line(Stmt::Set(k, next));
                    let more = b.less(next, three);
                    b.choose(more, |_| {}, |b| b.line(Stmt::Break(name)));
                });
            },
            |_| {},
        );
        let shade = b.read(shade);
        all = b.make(Op::IntAdd, Ty::U32, &[all, shade]);
        if other == Other::Stored {
            b.store(out, bytes(own, 0), all);
        }
        for k in 0..EVERY as u32 {
            let x = place(b, k + 1);
            let x = if other == Other::Late && k == 2 { b.make(Op::And, Ty::U32, &[all, seven]) } else { x };
            let read = b.load(views[k as usize % 2], texel(at[1], x), Ty::U32);
            // Each is used before the next: the wait that the row spares.
            all = b.make(Op::Xor, Ty::U32, &[all, read]);
            all = b.make(Op::IntAdd, Ty::U32, &[all, read]);
            if k == 1 && other != Other::Bare {
                // Not every lane, and not in every step.
                let part = b.make(Op::IntAdd, Ty::U32, &[lane, n]);
                let part = b.make(Op::And, Ty::U32, &[part, three]);
                let near = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[part, zero]);
                let more = b.join(one);
                b.choose(
                    near,
                    |b| {
                        let x = place(b, 6);
                        let read = b.load(views[1], texel(x, x), Ty::U32);
                        let read = b.make(Op::ShiftLeft, Ty::U32, &[read, one]);
                        b.line(Stmt::Set(more, read));
                    },
                    |_| {},
                );
                let more = b.read(more);
                all = b.make(Op::IntAdd, Ty::U32, &[all, more]);
            }
        }
        let total = b.make(Op::IntAdd, Ty::U32, &[so_far, all]);
        let next = b.make(Op::IntAdd, Ty::U32, &[n, if other == Other::Strides { two } else { one }]);
        b.line(Stmt::Set(sum, total));
        b.line(Stmt::Set(turn, next));
        let past = b.make(Op::Compare(Compare::SignedLt), Ty::BOOL, &[most, next]);
        let bright = b.less(end, total);
        let ends = b.make(if other == Other::GoesOn { Op::BoolAnd } else { Op::BoolOr }, Ty::BOOL, &[bright, past]);
        // As the title has it: one of two forms of the same question, by a third.
        let on = b.make(Op::BoolNot, Ty::BOOL, &[ends]);
        let past = b.make(Op::BoolNot, Ty::BOOL, &[if other == Other::GoesOn { ends } else { past }]);
        let dim = b.make(Op::BoolNot, Ty::BOOL, &[bright]);
        let on = b.make(Op::Select, Ty::BOOL, &[bright, on, past]);
        let on = if other == Other::GoesOn { on } else { b.make(Op::BoolAnd, Ty::BOOL, &[on, dim]) };
        b.choose(on, |_| {}, |b| b.line(Stmt::Break(name)));
    });
    let total = b.read(sum);
    let steps = b.read(turn);
    b.store(out, bytes(own, 256), steps);
    b.store(out, bytes(own, 0), total);
    b.finish()
}

fn stored(p: &Clean) -> Vec<u32> {
    let mut n = 0u32;
    let mut texture = || {
        Texture::new(p.resources[0].shape, [8, 8, 1], 1, 1, false, || {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            n >> 20
        })
    };
    let textures = vec![(0, texture()), (1, texture())];
    let mut memory = Memory { buffers: vec![vec![], vec![], vec![0; 2 * LANES]], textures, ..Memory::default() };
    run(p, [1, 1, 1], &mut memory).unwrap();
    memory.buffers.remove(2)
}

fn count(p: &Clean) -> usize {
    let mut n = 0;
    each_line(p, p.main, &mut |s| n += usize::from(matches!(s, Stmt::Let(v) if matches!(p.def(v).op, Op::Access(_)))));
    n
}

#[test]
fn the_reads_that_start_together_store_what_the_march_stored() {
    // Ended by the most, by the sum in some lanes before others, at the first step.
    for (most, end) in [(9, u32::MAX), (9, 40_000), (30, 100_000), (0, u32::MAX), (9, 0)] {
        let title = program(Other::Nothing, most, end);
        let mut p = title.clone();
        assert!(together(&mut p));
        check(&p).unwrap();
        let left = stored(&title);
        assert_eq!(stored(&p), left, "{most} steps, {end}");
        let steps = &left[LANES..];
        let apart = steps.iter().any(|n| *n != steps[0]);
        assert_eq!(apart, [40_000, 100_000].contains(&end), "{steps:?}");
        assert_eq!(count(&p), count(&title), "as many reads");
    }
}

/// One piece of code behind the question of the title's own number, with every
/// read in it, and the one behind a condition behind the same there.
#[test]
fn the_reads_stand_in_one_piece() {
    let title = program(Other::Nothing, 9, 40_000);
    let mut p = title.clone();
    assert!(together(&mut p));
    let march = p.body(p.main).iter().find_map(|s| if let Stmt::Loop { body, .. } = *s { Some(body) } else { None }).unwrap();
    let pieces: Vec<_> = p.body(march).iter().filter_map(|s| if let Stmt::If { when, then, other } = *s { Some((when, then, other)) } else { None }).collect();
    let (when, then, other) = pieces[1];
    let question = p.def(when);
    assert_eq!((question.op, p.constant(question.args[0])), (Op::Compare(Compare::SignedLt), Some(9)));
    assert!(matches!(p.def(question.args[1]).op, Op::Join(_)));
    assert!(p.body(then).is_empty());
    let loads = |b: Body| p.body(b).iter().filter(|s| matches!(**s, Stmt::Let(v) if matches!(p.def(v).op, Op::Access(_)))).count();
    assert_eq!(loads(other), EVERY);
    let &Stmt::If { when, then, other } = p.body(other).last().unwrap() else { panic!("the one behind a condition") };
    assert_eq!((loads(then), p.body(other).len()), (1, 0));
    // The title's own question: its old line asks the same.
    assert_eq!(pieces[2].0, when);
    assert_eq!(loads(march), 1, "the first read of the step alone is left");
}

#[test]
fn another_form_is_left_alone() {
    use Other::*;
    for other in [Late, Stored, Written, GoesOn, Starts, Strides, Bare] {
        let title = program(other, 9, 40_000);
        check(&title).unwrap();
        let mut p = title.clone();
        assert!(!together(&mut p), "{other:?}");
        assert_eq!(p, title);
    }
}
