//! The tile of a water volume gives its group memory start values whichever
//! threads come.
//!
//! A pass over water works in groups of 8 by 8. The threads that see water go
//! on together: thread 0 writes what a smallest and a largest value start from,
//! all of them wait and put their own values to those two words, wait again and
//! read them. Where the first pixel of the tile is dry, thread 0 is not among
//! them, and the words start from what the last group left there: the depths of
//! another tile. Now the first of the threads that are there writes them. In a
//! tile where thread 0 is there it is that first one, so nothing changes.

use enginehook_decompiler::clean::{Body, Clean, Compare, Def, Input, Op, Stage, Stmt, Ty, Value, What};
use enginehook_decompiler::edit;

/// Whether `v` asks for thread 0 of a group that is one tile: both places in it
/// are 0.
fn asks_for_thread_0(p: &Clean, v: Value) -> bool {
    let &Def { op: Op::Compare(Compare::IntEq), args: [a, b, ..], .. } = p.def(v) else { return false };
    let both = match [p.constant(a), p.constant(b)] {
        [Some(0), None] => p.def(b),
        [None, Some(0)] => p.def(a),
        _ => return false,
    };
    let place = |n: usize| p.def(both.args[n]).op;
    let [x, y] = [0, 1].map(|n| Op::Input(Input::ThreadInGroup(n)));
    both.op == Op::Or && ([place(0), place(1)] == [x, y] || [place(0), place(1)] == [y, x])
}

/// Whether `b` does nothing but write constants to group memory.
fn starts(p: &Clean, b: Body) -> bool {
    let constant = |s: &Stmt| {
        let Stmt::Do(v) = *s else { return false };
        let Op::Access(a) = p.def(v).op else { return false };
        let a = p.access(a);
        a.on.is_none() && matches!(a.what, What::Store { data, .. } if p.constant(data).is_some())
    };
    !p.body(b).is_empty() && p.body(b).iter().all(constant)
}

pub(super) fn repair(p: &mut Clean) -> bool {
    // A group that is one wave: the first lane is the first of all its threads.
    let Stage::Compute { threads: [x, y, 1] } = p.stage else { return false };
    if x * y > p.wave.into() {
        return false;
    }
    edit::each_line(p, |e, line| {
        let Stmt::If { when, then, other } = line else { return false };
        // Every thread comes to a line of the main body.
        let known = e.body != e.p.main.0 as usize && e.p.body(*other).is_empty();
        if !known || !asks_for_thread_0(e.p, *when) || !starts(e.p, *then) {
            return false;
        }
        let place = e.p.def(*when).place;
        let args = [Value::NONE; 4];
        *when = e.effect(Def { op: Op::IsFirstLane, ty: Ty::BOOL, args, uniform: false, precise: false, place });
        true
    })
}
