//! Two loops that fill group memory one behind the other are one.
//!
//! The pass that finds what the picture of before did not show copies a square
//! of ten by ten texels into group memory twice: the depth, and behind a wait
//! and the work on it the marks of another picture. Both loops hand the same
//! lanes the same texels, so one can bring both, and the second wait goes.
//!
//! What has to be so, and is read off the lines: the second loop writes behind
//! the first one's part of the memory, nobody asks for that part before the
//! second wait, and what it reads is a view nobody writes. That a store past the
//! first part cannot come round into it hangs on the counts of the loops: they
//! were read for the program in the list.

use enginehook_decompiler::clean::{Address, Body, Class, Clean, Join, Loop, Op, Stmt, Value, What, each_line};

/// Where the second part of the memory begins.
pub(crate) const SECOND: u32 = 400;

/// A loop that fills group memory and does nothing else.
#[derive(Clone, Copy)]
struct Fill {
    when: Value,
    counter: Join,
    first: Value,
    name: Loop,
    body: Body,
    /// The counter's value in a turn, and the one for the next.
    now: Value,
    next: Value,
}

/// The fixed part of the address, where `v` reads or writes group memory.
fn place(p: &Clean, v: Value) -> Option<u32> {
    let Op::Access(id) = p.def(v).op else { return None };
    match (p.access(id).on, p.access(id).at) {
        (None, Address::Bytes(at)) => Some(at.fixed),
        _ => None,
    }
}

fn fill(p: &Clean, s: &Stmt) -> Option<Fill> {
    let Stmt::If { when, then, other } = *s else { return None };
    let ([Stmt::Set(counter, first), Stmt::Loop { name, body }], []) = (p.body(then), p.body(other)) else { return None };
    let [Stmt::Let(now), .., Stmt::Set(again, next), Stmt::If { .. }] = p.body(*body) else { return None };
    let fill = Fill { when, counter: *counter, first: *first, name: *name, body: *body, now: *now, next: *next };
    let mut only = p.def(*now).op == Op::Join(*counter) && again == counter;
    for s in &p.body(*body)[..p.body(*body).len() - 2] {
        only &= match *s {
            Stmt::Let(v) => match p.def(v).op {
                Op::Access(id) => {
                    let a = p.access(id);
                    let read = a.on.is_some_and(|on| p.resources[on.resource.0 as usize].class == Class::Read);
                    read && matches!(a.what, What::Load { .. })
                }
                op => op.pure() || v == *now,
            },
            Stmt::Do(v) => place(p, v).is_some() && matches!(p.def(v).op, Op::Access(id) if matches!(p.access(id).what, What::Store { .. })),
            _ => false,
        };
    }
    only.then_some(fill)
}

pub(crate) fn at_once(p: &mut Clean) -> bool {
    let main = p.body(p.main).to_vec();
    let fills: Vec<(usize, Fill)> = main.iter().enumerate().filter_map(|(n, s)| Some((n, fill(p, s)?))).collect();
    let [(n, a), (m, b)] = fills[..] else { return false };
    let waits = |s: &Stmt| matches!(*s, Stmt::Do(v) if matches!(p.def(v).op, Op::GroupBarrier { .. }));
    let counted = (a.when, a.counter) == (b.when, b.counter) && same(p, a.first, b.first, a, b) && alike(p, a.next, b.next, a, b);
    // Behind both comes a wait, with nothing but numbers in between.
    let quiet = |s: &Stmt| matches!(*s, Stmt::Let(v) if p.def(v).op.pure());
    let wait = |n: usize| (n + 1..main.len()).find(|&n| !quiet(&main[n])).filter(|&n| waits(&main[n]));
    let (Some(first), Some(second)) = (wait(n), wait(m)) else { return false };
    if !counted || first > m {
        return false;
    }
    // Who writes and reads which part, up to the second wait.
    let mut apart = true;
    let part = |v: Value, second: bool| place(p, v).is_none_or(|at| (at >= SECOND) == second);
    for s in &main[..m] {
        lines(p, s, &mut |s| apart &= !matches!(*s, Stmt::Let(v) | Stmt::Do(v) if !part(v, false)));
    }
    lines(p, &main[m], &mut |s| apart &= !matches!(*s, Stmt::Let(v) | Stmt::Do(v) if !part(v, true)));
    // What the second loop takes is there before the first one.
    let between = |v: Value| main[n + 1..m].iter().any(|s| *s == Stmt::Let(v));
    lines(p, &main[m], &mut |s| {
        if let Stmt::Let(v) | Stmt::Do(v) = *s {
            p.each_arg(v, |v| apart &= !between(v));
        }
    });
    if !apart {
        return false;
    }
    let turn = p.body(b.body);
    // Its counter is the same place, not yet moved on.
    let more = turn[..turn.len() - 2].to_vec();
    let own = &mut p.bodies[a.body.0 as usize];
    let at = own.len() - 2;
    own.splice(at..at, more);
    let main = &mut p.bodies[p.main.0 as usize];
    main.remove(second);
    main.remove(m);
    true
}

fn lines(p: &Clean, s: &Stmt, f: &mut impl FnMut(&Stmt)) {
    f(s);
    match *s {
        Stmt::If { then, other, .. } => {
            each_line(p, then, &mut |s| f(&s));
            each_line(p, other, &mut |s| f(&s));
        }
        Stmt::Loop { body, .. } => each_line(p, body, &mut |s| f(&s)),
        _ => {}
    }
}

/// Whether both loops go on in the same way: the next number, and the end.
fn alike(p: &Clean, v: Value, w: Value, a: Fill, b: Fill) -> bool {
    let same = |v: Value, w: Value| same(p, v, w, a, b);
    let end = |f: Fill| match p.body(f.body).last() {
        Some(&Stmt::If { when, then, other }) => Some((when, p.body(then), p.body(other), f.name)),
        _ => None,
    };
    let (Some(x), Some(y)) = (end(a), end(b)) else { return false };
    let leaves = |arm: &[Stmt], name: Loop| arm == [Stmt::Break(name)];
    same(v, w) && same(x.0, y.0) && x.1.is_empty() && y.1.is_empty() && leaves(x.2, x.3) && leaves(y.2, y.3)
}

fn same(p: &Clean, v: Value, w: Value, a: Fill, b: Fill) -> bool {
    if v == w || (v, w) == (a.now, b.now) {
        return true;
    }
    let (x, y) = (p.def(v), p.def(w));
    let pure = x.op.pure() && (x.op, x.ty) == (y.op, y.ty);
    pure && x.args.iter().zip(y.args).all(|(&v, w)| v == w || v != Value::NONE && w != Value::NONE && same(p, v, w, a, b))
}
