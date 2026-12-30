//! The resolves of the traced reflections hold the texels of a group at both
//! sizes the title traces them in.
//!
//! A group of 8 by 8 pixels first fills group memory with the reflections'
//! texels under it and two more on each side; then each pixel reads its own and
//! those up to two away. Where the reflections have half the picture's width and
//! height a group is 4 by 4 texels, 8 by 8 with the border, and so many it
//! holds. At the finest level of the indirect light they have the picture's
//! size: 12 by 12, of which 8 by 8 are filled, and the pixels right and below
//! read the texel of another place or what nothing wrote. That is a line every
//! 8 pixels.
//!
//! Now it holds 12 by 12: a column has 12 texels and not 8, and at the picture's
//! size the fill takes three turns of 64 threads and not one. The two last of
//! them write a column's last texel again, five threads the same words. At half
//! the size the same texels are read once and found at the same place as before.

use enginehook_decompiler::clean::{AccessId, Address, Clean, Compare, Op, Scalar, Stage, Stmt, Ty, Value, What};
use enginehook_decompiler::edit;

/// The texels of a column, and of a row, that the title holds.
const HELD: u32 = 8;
/// Those a group reads at the picture's size.
const SIDE: u32 = 12;
/// The bytes of the word with a texel's place, and of its colour.
const PLACE: u32 = 4;
const COLOUR: u32 = 12;

struct Tile {
    /// The byte of the first word with a place; the colours are behind the places.
    base: u32,
    /// The accesses to a colour.
    colours: Vec<AccessId>,
    /// The values that say where a column starts: its number times 8.
    columns: Vec<Value>,
    /// Of the fill: the texel's number, its column and its row.
    index: Value,
    column: Value,
    row: Value,
    /// Whether the fill is at its end.
    ends: Value,
    /// The picture's width over the reflections', and how often a group reads
    /// one texel of several: 1 where every texel is a pixel.
    ratio: Value,
}

/// `v` is `op` of something and the constant `k`: the something.
fn by(p: &Clean, v: Value, op: Op, k: u32) -> Option<Value> {
    let d = p.def(v);
    if d.op != op {
        return None;
    }
    let [a, b] = [d.args[0], d.args[1]];
    let either = matches!(op, Op::And);
    if p.constant(b) == Some(k) { Some(a) } else { (either && p.constant(a) == Some(k)).then_some(b) }
}

/// The number of the texel whose place is at byte `v`, or whose colour is; and
/// which.
fn texel(p: &Clean, v: Value) -> Option<(Value, u32)> {
    if let Some(n) = by(p, v, Op::ShiftLeft, 2) {
        return Some((n, PLACE));
    }
    let d = p.def(v);
    let [a, b] = [d.args[0], d.args[1]];
    let twelve = |a, b| by(p, a, Op::ShiftLeft, 3).filter(|n| by(p, b, Op::ShiftLeft, 2) == Some(*n));
    (d.op == Op::IntAdd).then(|| twelve(a, b).or_else(|| twelve(b, a))).flatten().map(|n| (n, COLOUR))
}

/// The one value among the sums `v` is made of that is 8 times another.
fn column(p: &Clean, v: Value) -> Option<Value> {
    if by(p, v, Op::ShiftLeft, HELD.ilog2()).is_some() {
        return Some(v);
    }
    let d = p.def(v);
    if d.op != Op::IntAdd {
        return None;
    }
    match [column(p, d.args[0]), column(p, d.args[1])] {
        [Some(c), None] | [None, Some(c)] => Some(c),
        _ => None,
    }
}

fn find(p: &Clean) -> Option<Tile> {
    let Stage::Compute { threads: [8, 8, 1] } = p.stage else { return None };
    let lines = || p.bodies.iter().flatten().filter_map(|s| if let Stmt::Let(v) | Stmt::Do(v) = *s { Some(v) } else { None });
    let mut all = Vec::new();
    for v in lines() {
        let Op::Access(id) = p.def(v).op else { continue };
        let a = p.access(id);
        if a.on.is_some() {
            continue;
        }
        let Address::Bytes(at) = a.at else { return None };
        match at.value {
            Some(v) => all.push((id, texel(p, v)?, at.fixed, matches!(a.what, What::Store { .. }))),
            // The word that is no texel's.
            None if at.fixed == 0 => {}
            None => return None,
        }
    }
    let base = all.iter().map(|a| a.2).min()?;
    let first = base + HELD * HELD * PLACE;
    let known = |a: &(AccessId, (Value, u32), u32, bool)| if a.1.1 == PLACE { a.2 == base } else { (first..first + COLOUR).contains(&a.2) };
    if !all.iter().all(known) || p.group_bytes < first + HELD * HELD * COLOUR {
        return None;
    }
    let (mut columns, mut fill) = (Vec::new(), None);
    for &(_, (n, _), _, stores) in &all {
        let c = column(p, n)?;
        if !columns.contains(&c) {
            columns.push(c);
        }
        if stores {
            let d = p.def(n);
            let place = (by(p, c, Op::ShiftLeft, 3)?, if d.args[0] == c { d.args[1] } else { d.args[0] });
            if *fill.get_or_insert(place) != place {
                return None;
            }
        }
    }
    let (column, row) = fill?;
    let index = by(p, column, Op::And, HELD - 1)?;
    if by(p, row, Op::ShiftRight, 3) != Some(index) {
        return None;
    }
    let one = |mut found: Vec<Value>| {
        found.dedup();
        let [v] = found[..] else { return None };
        Some(v)
    };
    // Each turn is of 64 threads; the first one was the last.
    let last = 0u32.wrapping_sub(HELD * HELD);
    let ends = one(lines().filter(|&v| by(p, v, Op::Compare(Compare::UnsignedLt), last) == Some(index)).collect())?;
    let corner = |v: &Value| p.def(*v).op == Op::UnsignedDiv && by(p, p.def(*v).args[0], Op::And, !(HELD - 1)).is_some();
    let ratio = one(lines().filter(corner).map(|v| p.def(v).args[1]).collect())?;
    let colours = all.iter().filter(|a| a.1.1 == COLOUR).map(|a| a.0).collect();
    Some(Tile { base, colours, columns, index, column, row, ends, ratio })
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let Some(t) = find(p) else { return false };
    // Where the first texel of the group is made: in front of everything else.
    let mut size = None;
    edit::each_line(p, |e, line| {
        let Stmt::Let(v) = *line else { return false };
        let d = *e.p.def(v);
        if size.is_some() || d.op != Op::UnsignedDiv || d.args[1] != t.ratio {
            return false;
        }
        let one = e.constant(Scalar::U32, 1);
        let whole = e.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[t.ratio, one], v);
        size = Some([[4, 3], [15, HELD - 1], [2 * HELD * HELD, 0]].map(|k| {
            let [yes, no] = k.map(|k| e.constant(Scalar::U32, k));
            e.make(Op::Select, Ty::U32, &[whole, yes, no], v)
        }));
        true
    });
    let Some([shift, mask, last]) = size else { return false };
    let places = SIDE * SIDE * PLACE;
    for a in &t.colours {
        if let Address::Bytes(at) = &mut p.accesses[a.0 as usize].at {
            at.fixed += places - HELD * HELD * PLACE;
        }
    }
    p.group_bytes = t.base + places + SIDE * SIDE * COLOUR;
    edit::each_line(p, |e, line| {
        let Stmt::Let(v) = *line else { return false };
        let d = *e.p.def(v);
        let (op, args) = if t.columns.contains(&v) {
            (Op::IntMul, [d.args[0], e.constant(Scalar::U32, SIDE)])
        } else if v == t.column {
            (Op::ShiftRight, [t.index, shift])
        } else if v == t.row {
            let row = e.make(Op::And, d.ty, &[t.index, mask], v);
            (Op::UnsignedMin, [row, e.constant(Scalar::U32, SIDE - 1)])
        } else if v == t.ends {
            (Op::Compare(Compare::UnsignedLe), [last, t.index])
        } else {
            return false;
        };
        e.p.values[v.0 as usize] = e.def(op, d.ty, &args, v);
        true
    })
}
