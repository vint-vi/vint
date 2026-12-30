//! The fog's tile lists take no tile outside the grid.
//!
//! A group sorts 2 by 2 tiles of 8 by 8 pixels into two lists and never asks
//! whether a tile is in the grid. With an odd number of tiles on an axis (135
//! of them at 1080 lines) the last groups reach one past it, and the pass that
//! rebuilds the fog gets a tile that is not there. The place in the second list
//! is counted from the width times the height of the grid, so the program has
//! both: a tile past either takes no place.

use enginehook_decompiler::clean::{Atomic, Body, Clean, Compare, Def, Op, Stmt, Ty, Value, What};
use enginehook_decompiler::constants::word;

/// The line that takes a place in a list, and what it is about.
struct Taken {
    body: Body,
    line: usize,
    /// Column and row of the tile, width and height of the grid.
    tile: [Value; 2],
    grid: [Value; 2],
}

fn atomic(p: &Clean, s: &Stmt) -> Option<Value> {
    let &Stmt::Let(v) = s else { return None };
    let Op::Access(a) = p.def(v).op else { return None };
    let What::Atomic { op: Atomic::Add, data, .. } = p.access(a).what else { return None };
    (p.access(a).on.is_some() && p.constant(data) == Some(1)).then_some(v)
}

/// Whether `v` is made from `from`, or is it.
fn made_from(p: &Clean, v: Value, from: Value) -> bool {
    let mut found = v == from;
    p.each_arg(v, |a| found = found || made_from(p, a, from));
    found
}

/// Width and height: the two words of a constant buffer that are multiplied for
/// `v`, the width in front.
fn grid(p: &Clean, v: Value) -> Option<[Value; 2]> {
    let d = p.def(v);
    let [a, b] = [d.args[0], d.args[1]];
    if d.op == Op::IntMul
        && let (Some((on, x)), Some((same, y))) = (word(p, a), word(p, b))
    {
        return (on == same && x.abs_diff(y) == 1).then_some(if x < y { [a, b] } else { [b, a] });
    }
    let mut found = None;
    p.each_arg(v, |a| found = found.or_else(|| grid(p, a)));
    found
}

/// Column and row in `column << 16 | row`.
fn tile(p: &Clean, v: Value) -> Option<[Value; 2]> {
    let d = p.def(v);
    if d.op == Op::Vector {
        return tile(p, d.args[0]);
    }
    let column = |v: Value| {
        let d = p.def(v);
        (d.op == Op::ShiftLeft && p.constant(d.args[1]) == Some(16)).then_some(d.args[0])
    };
    let [a, b] = [d.args[0], d.args[1]];
    if d.op != Op::Or {
        return None;
    }
    column(a).map(|x| [x, b]).or_else(|| column(b).map(|x| [x, a]))
}

fn taken(p: &Clean) -> Option<Taken> {
    let mut found = p.bodies.iter().enumerate().flat_map(|(b, lines)| {
        lines.iter().enumerate().filter_map(move |(n, s)| Some((b, n, atomic(p, s)?)))
    });
    let (b, line, place) = found.next()?;
    let mut stores = p.bodies[b][line..].iter().filter_map(|s| {
        let &Stmt::Do(v) = s else { return None };
        let Op::Access(a) = p.def(v).op else { return None };
        let What::Store { data, .. } = p.access(a).what else { return None };
        made_from(p, v, place).then_some((v, data))
    });
    let ((store, data), None, None) = (stores.next()?, stores.next(), found.next()) else { return None };
    Some(Taken { body: Body(b as u32), line, tile: tile(p, data)?, grid: grid(p, store)? })
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let Some(t) = taken(p) else { return false };
    // Asked before a line moves: a program that is left is left whole.
    let Some(place) = atomic(p, &p.bodies[t.body.0 as usize][t.line]) else { return false };
    // What does not hang on the place is computed in front of the question.
    let mut lines = p.bodies[t.body.0 as usize].split_off(t.line);
    let hangs = |s: &Stmt| !matches!(*s, Stmt::Let(v) if !made_from(p, v, place) && (p.def(v).op.pure() || word(p, v).is_some()));
    let first: Vec<Stmt> = lines.extract_if(.., |s| !hangs(s)).collect();
    let mut inside = Vec::new();
    let mut make = |p: &mut Clean, op, args: [Value; 2]| {
        let uniform = args.iter().all(|&a| p.def(a).uniform);
        let args = [args[0], args[1], Value::NONE, Value::NONE];
        let v = p.add(Def { op, ty: Ty::BOOL, args, uniform, precise: false, place: p.def(place).place });
        inside.push(Stmt::Let(v));
        v
    };
    let [column, row] = [0, 1].map(|n| make(p, Op::Compare(Compare::UnsignedLt), [t.tile[n], t.grid[n]]));
    let when = make(p, Op::BoolAnd, [column, row]);
    let [then, other] = [lines, vec![]].map(|lines| {
        p.bodies.push(lines);
        Body(p.bodies.len() as u32 - 1)
    });
    let body = &mut p.bodies[t.body.0 as usize];
    body.extend(first);
    body.extend(inside);
    body.push(Stmt::If { when, then, other });
    true
}
