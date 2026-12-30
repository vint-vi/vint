//! A program by hand: values worked out in front of a condition or a loop, and used
//! behind it.

use crate::build::{Build, bytes, whole};
use crate::late_lines::behind;
use crate::run::{Memory, run};
use enginehook_decompiler::clean::check::check;
use enginehook_decompiler::clean::*;

const LANES: usize = 64;

fn stored(p: &Clean) -> Vec<u32> {
    let mut memory = Memory { buffers: vec![vec![0; LANES]], ..Memory::default() };
    run(p, [1, 1, 1], &mut memory).unwrap();
    memory.buffers.remove(0)
}

/// What stands between a line and its use.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Between {
    Condition,
    /// A loop that leaves itself.
    Turns,
    /// A condition where some lanes are done.
    Done,
    /// Lines like it, and no more.
    Lines,
}

/// Two lines, one made of the other, in a loop, and used behind what is `between`.
fn waiting(between: Between) -> Clean {
    let mut b = Build::new([64, 1, 1]);
    let out = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 1 }));
    let lane = b.input(Input::GroupIndex, Ty::U32);
    let [zero, one, two, three, nine] = [0, 1, 2, 3, 9].map(|k| b.u32(k));
    let few = b.less(lane, nine);
    let (sum, turn, inner) = (b.join(lane), b.join(zero), b.join(zero));
    b.turns(|b, name| {
        let (so_far, n) = (b.read(sum), b.read(turn));
        let first = b.make(Op::IntMul, Ty::U32, &[so_far, nine]);
        let second = b.make(Op::Xor, Ty::U32, &[first, three]);
        let next = b.make(Op::IntAdd, Ty::U32, &[n, one]);
        b.line(Stmt::Set(turn, next));
        match between {
            // What the lines are made from is written there, and has to be as it was.
            Between::Condition => b.choose(few, |b| b.line(Stmt::Set(sum, zero)), |_| {}),
            Between::Turns => b.turns(|b, name| {
                let n = b.read(inner);
                let next = b.make(Op::IntAdd, Ty::U32, &[n, one]);
                b.line(Stmt::Set(inner, next));
                let on = b.less(next, three);
                b.choose(on, |_| {}, |b| b.line(Stmt::Break(name)));
            }),
            Between::Done => b.choose(few, |b| b.line(Stmt::Return), |_| {}),
            Between::Lines => {}
        }
        let now = b.read(sum);
        let more = b.make(Op::IntAdd, Ty::U32, &[now, second]);
        b.line(Stmt::Set(sum, more));
        let on = b.less(next, three);
        b.choose(on, |_| {}, |b| b.line(Stmt::Break(name)));
    });
    let all = b.read(sum);
    let own = b.make(Op::ShiftLeft, Ty::U32, &[lane, two]);
    b.store(out, bytes(own, 0), all);
    b.finish()
}

#[test]
fn a_line_stands_behind_what_does_not_need_it() {
    for between in [Between::Condition, Between::Turns] {
        let title = waiting(between);
        check(&title).unwrap();
        let mut p = title.clone();
        assert!(behind(&mut p));
        check(&p).unwrap();
        assert_eq!(stored(&p), stored(&title), "{between:?}");

        let turns = |p: &Clean| p.body(p.main).iter().find_map(|s| if let Stmt::Loop { body, .. } = *s { Some(body) } else { None }).unwrap();
        let place = |p: &Clean, op: Op| p.body(turns(p)).iter().position(|s| matches!(*s, Stmt::Let(v) if p.def(v).op == op)).unwrap();
        let block = |p: &Clean| p.body(turns(p)).iter().position(|s| matches!(s, Stmt::If { .. } | Stmt::Loop { .. })).unwrap();
        for op in [Op::IntMul, Op::Xor] {
            assert!(place(&title, op) < block(&title) && place(&p, op) > block(&p), "{between:?} {op:?}");
        }
    }
}

#[test]
fn a_line_passes_none_where_a_lane_may_leave_and_none_like_it() {
    for between in [Between::Done, Between::Lines] {
        let title = waiting(between);
        check(&title).unwrap();
        let mut p = title.clone();
        assert!(!behind(&mut p), "{between:?}");
        assert_eq!(p, title);
    }
}
