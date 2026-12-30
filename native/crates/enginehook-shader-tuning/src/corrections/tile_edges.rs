//! The fill of the half-traced shadows finds no neighbour outside its tile.
//!
//! The program traces every other pixel of a tile of 8 by 8 and fills the rest
//! from the four neighbours whose distance is within 2.5 % of their own. The
//! distances are halves in group memory. It holds the neighbours to the right
//! and below inside the tile, and forgets the other two: 1 back from the first
//! and 8 back from the first eight is memory in front of the tile that no line
//! writes. There a neighbour is now infinitely far, which matches nothing.
//! 1 back from another row's first is the row before, inside the tile, and stays.

use enginehook_decompiler::clean::{Access, Address, Clean, Compare, Def, Op, Scalar, Stmt, Ty, Value, What};
use enginehook_decompiler::edit;

/// Infinity, as a half.
const FAR: u32 = 0x7C00;
/// The bytes from a texel back to the one in front of it and to the one above.
const BACK: [u32; 2] = [2, 16];

/// The bytes in group memory of the half `v`: what is computed, and what is added.
fn half(p: &Clean, a: &Access, v: Value) -> Option<(Value, u32)> {
    let Address::Bytes(at) = a.at else { return None };
    (a.on.is_none() && p.ty(v).scalar.bits() == 16 && p.ty(v).width == 1).then_some((at.value?, at.fixed))
}

/// The halves that are read and those that are written, each with its line's
/// value.
fn halves(p: &Clean) -> [Vec<(Value, (Value, u32))>; 2] {
    let mut all = [vec![], vec![]];
    for s in p.bodies.iter().flatten() {
        let (Stmt::Let(v) | Stmt::Do(v)) = *s else { continue };
        let Op::Access(a) = p.def(v).op else { continue };
        let a = p.access(a);
        let (which, held) = match a.what {
            What::Load { .. } => (0, v),
            What::Store { data, .. } => (1, data),
            _ => continue,
        };
        all[which].extend(half(p, a, held).map(|at| (v, at)));
    }
    all
}

/// The two reads, each with the byte of the texel in the tile and the bytes
/// back from it.
fn reads(p: &Clean) -> Option<[(Value, Value, u32); 2]> {
    let [read, written] = halves(p);
    let tile = written.iter().map(|w| w.1.1).min()?;
    let mut found = BACK.map(|back| read.iter().filter(move |r| r.1.1 + back == tile).map(move |r| (r.0, r.1.0, back)));
    let [one, above] = [found[0].next()?, found[1].next()?];
    let known = found.iter_mut().all(|f| f.next().is_none()) && one.1 == above.1;
    // The place itself is written: the byte in the tile is what is computed.
    (known && written.iter().any(|w| w.1 == (one.1, tile))).then_some([one, above])
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let Some(reads) = reads(p) else { return false };
    edit::each_line(p, |e, line| {
        let Stmt::Let(v) = *line else { return false };
        let Some(&(_, byte, back)) = reads.iter().find(|r| r.0 == v) else { return false };
        let read: Def = *e.p.def(v);
        let there = e.effect(read);
        let first = e.constant(Scalar::U32, back);
        let outside = e.make(Op::Compare(Compare::UnsignedLt), Ty::BOOL, &[byte, first], v);
        let far = e.constant(read.ty.scalar, FAR);
        e.p.values[v.0 as usize] = e.def(Op::Select, read.ty, &[outside, far, there], v);
        true
    })
}
