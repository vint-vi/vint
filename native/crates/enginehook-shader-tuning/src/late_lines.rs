//! A line stands where its value is used.
//!
//! The driver's compiler moves a line about only among those next to it, not past a
//! condition or a loop: what is worked out in front of one and used behind it holds
//! its register across all that lies between, in every wave. Where the program has
//! most registers alive, such values can cost it a wave.
//!
//! Only arithmetic is moved: no read, no write, nothing that looks at other lanes. So
//! the values are the same wherever the line stands. The one exception is a slope:
//! it needs the value of every lane of its quad, also of one that has left. So no
//! line passes one where a lane may leave.
//!
//! It is no rule: each program in the list was compiled and flown with it and gains by it.

use std::collections::BTreeSet;

use enginehook_decompiler::clean::{Body, Clean, Loop, Stmt, Value, each_line};

/// What the line `s` itself is made from.
fn made_from(p: &Clean, s: Stmt, f: &mut impl FnMut(Value)) {
    match s {
        Stmt::Let(v) | Stmt::Do(v) => p.each_arg(v, f),
        Stmt::Set(_, v) | Stmt::If { when: v, .. } => f(v),
        _ => {}
    }
}

/// The bodies in `s`: the two arms, or what a loop runs.
fn inner(s: Stmt) -> Vec<Body> {
    match s {
        Stmt::If { then, other, .. } => vec![then, other],
        Stmt::Loop { body, .. } => vec![body],
        _ => vec![],
    }
}

/// All that the lines of `b` need, and those in them.
fn needs(p: &Clean, b: Body) -> BTreeSet<Value> {
    let mut all = BTreeSet::new();
    each_line(p, b, &mut |s| made_from(p, s, &mut |v| all.extend([v])));
    all
}

/// The same for one line.
fn needs_of(p: &Clean, s: Stmt) -> BTreeSet<Value> {
    let mut all: BTreeSet<Value> = inner(s).into_iter().flat_map(|b| needs(p, b)).collect();
    made_from(p, s, &mut |v| all.extend([v]));
    all
}

/// Whether a lane may leave the program or a loop round `s` in it (`own`: the loops
/// that it is in from there).
fn leaves(p: &Clean, s: Stmt, own: &mut Vec<Loop>) -> bool {
    match s {
        Stmt::Return => return true,
        Stmt::Break(name) | Stmt::Continue(name) => return !own.contains(&name),
        Stmt::Loop { name, .. } => own.push(name),
        _ => {}
    }
    inner(s).into_iter().any(|b| p.body(b).iter().any(|s| leaves(p, *s, own)))
}

/// Moves the arithmetic of `b` that stands in front of a condition or a loop and is
/// used behind it to its first user, and goes on within. No line passes one where a
/// lane may leave.
fn late(p: &mut Clean, b: Body, moved: &mut usize) {
    let mut lines = p.body(b).to_vec();
    let mut all: Vec<BTreeSet<Value>> = lines.iter().map(|s| needs_of(p, *s)).collect();
    for at in (0..lines.len()).rev() {
        let Stmt::Let(v) = lines[at] else { continue };
        let Some(user) = (at + 1..lines.len()).find(|&n| all[n].contains(&v)) else { continue };
        let between = &lines[at + 1..user];
        if !p.def(v).op.pure() || between.iter().all(|s| inner(*s).is_empty()) || between.iter().any(|s| leaves(p, *s, &mut vec![])) {
            continue;
        }
        lines[at..user].rotate_left(1);
        all[at..user].rotate_left(1);
        *moved += 1;
    }
    let within: Vec<Body> = lines.iter().flat_map(|s| inner(*s)).collect();
    p.bodies[b.0 as usize] = lines;
    within.into_iter().for_each(|b| late(p, b, moved));
}

/// Each line behind a condition or a loop that does not need it.
pub(crate) fn behind(p: &mut Clean) -> bool {
    let mut moved = 0;
    late(p, p.main, &mut moved);
    moved > 0
}
