//! The last passes over the traced reflections write each pixel once where the
//! reflections have the picture's size.
//!
//! Two filters and the resolve on water take a texel of the reflections and
//! write the pixels of the picture under it. Where the reflections have half
//! the picture's width and height that is a square of two by two: the texel's
//! place times two, and one more to the right and down. At the finest level of
//! the indirect light a texel is a pixel. The programs know that size, for they
//! ask for it where they take their groups; the places they write are doubled
//! all the same. The title also gave them the tiles of the half size there,
//! which its fix `fix_full_reflections` corrects: neither helps alone.
//!
//! Now the place is that of the texel at the picture's size and the three other
//! pixels are left to their own threads. Two reads go with it:
//! - The filters ask four pixels at once what they are, by a gather in the
//!   middle of the texel. Where a texel is a pixel that is on the edge of the
//!   gather's square, and which pixels it takes is up to the rounding. A quarter
//!   further it is the pixel itself and its neighbours to the right and below.
//! - The resolve on water looks up what it kept at half a pixel's place.

use enginehook_decompiler::clean::{Address, Clean, Compare, Op, Scalar, Stage, Stmt, Ty, Value, What};
use enginehook_decompiler::edit;

struct Pass {
    /// Whether the reflections are smaller than the picture.
    half: Value,
    /// The line that makes 1 of that, or 2: the groups of a tile.
    groups: Value,
    /// Places in the reflections times two.
    doubled: Vec<Value>,
    /// The writes to the pixels that are not at such a place itself.
    others: Vec<Value>,
    /// Places in the picture times a half.
    halved: Vec<Value>,
    /// The middles of texels that the gather is at.
    middles: Vec<Value>,
}

fn lines(p: &Clean) -> impl Iterator<Item = (Value, bool)> {
    p.bodies.iter().flatten().filter_map(|s| match *s {
        Stmt::Let(v) => Some((v, false)),
        Stmt::Do(v) => Some((v, true)),
        _ => None,
    })
}

/// `v` is `op` of the constant `k` and something: the number of the constant and
/// the something.
fn with(p: &Clean, v: Value, op: Op, k: u32) -> Option<(usize, Value)> {
    let d = p.def(v);
    let is = |n: usize| d.op == op && p.constant(d.args[n]) == Some(k);
    if is(0) { Some((0, d.args[1])) } else { is(1).then(|| (1, d.args[0])) }
}

/// The doubled place that `v` is, or one more than: it, and whether it is more.
fn doubled(p: &Clean, v: Value) -> Option<(Value, bool)> {
    let is = |v| with(p, v, Op::ShiftLeft, 1).is_some_and(|(n, _)| n == 1);
    let one = |v| {
        let more = || with(p, v, Op::Or, 1).or_else(|| with(p, v, Op::IntAdd, 1)).filter(|&(_, v)| is(v));
        if is(v) { Some((v, false)) } else { more().map(|(_, v)| (v, true)) }
    };
    let Op::Join(j) = p.def(v).op else { return one(v) };
    // The same from every way that leads there.
    let mut all = p.bodies.iter().flatten().filter_map(|s| if let Stmt::Set(k, v) = *s { (k == j).then_some(v) } else { None });
    let first = one(all.next()?)?;
    all.all(|v| one(v) == Some(first)).then_some(first)
}

/// The two parts of the place of an access to a picture.
fn place(p: &Clean, v: Value) -> Option<[Value; 2]> {
    let Op::Access(a) = p.def(v).op else { return None };
    let Address::Texel([Some(x), Some(y), None, None]) = p.access(a).at else { return None };
    Some([x, y])
}

fn find(p: &Clean) -> Option<Pass> {
    let Stage::Compute { threads: [8, 8, 1] } = p.stage else { return None };
    let choice = |v: &Value| {
        let d = p.def(*v);
        d.op == Op::Select && [d.args[1], d.args[2]].map(|a| p.constant(a)) == [Some(1), Some(2)]
    };
    let mut choices = p.body(p.main).iter().filter_map(|s| if let Stmt::Let(v) = *s { Some(v) } else { None }).filter(choice);
    let (groups, None) = (choices.next()?, choices.next()) else { return None };
    let half = p.def(groups).args[0];
    if p.def(half).op != Op::Compare(Compare::FloatLt) || !p.def(half).uniform {
        return None;
    }
    let mut pass = Pass { half, groups, doubled: vec![], others: vec![], halved: vec![], middles: vec![] };
    let mut own = 0;
    for (v, writes) in lines(p) {
        if writes && let Some([x, y]) = place(p, v) {
            let (x, y) = match [x, y].map(|n| doubled(p, n)) {
                [None, None] => continue,
                [Some(x), Some(y)] => (x, y),
                _ => return None,
            };
            if x.1 || y.1 { pass.others.push(v) } else { own += 1 }
            pass.doubled.extend([x.0, y.0]);
        }
        if p.def(v).op == Op::FloatToUnsigned
            && let Some((_, n)) = with(p, p.def(v).args[0], Op::FloatMulZero, 0.5f32.to_bits())
            && p.def(n).op == Op::SignedToFloat
        {
            pass.halved.push(p.def(v).args[0]);
        }
        if let Op::Access(a) = p.def(v).op
            && let What::Gather { channel: 1, .. } = p.access(a).what
        {
            for n in place(p, v)? {
                let middle = |n: Value| with(p, n, Op::FloatAdd, 0.5f32.to_bits()).is_some();
                let d = p.def(n);
                let middle = d.args[..2].iter().copied().find(|&n| middle(n)).filter(|_| d.op == Op::FloatMul)?;
                pass.middles.push(middle);
            }
        }
    }
    pass.doubled.sort_unstable();
    pass.doubled.dedup();
    let reads = [pass.halved.len(), pass.middles.len()];
    (own > 0 && pass.others.len() == 3 * own && (reads == [2, 0] || reads == [0, 2])).then_some(pass)
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let Some(pass) = find(p) else { return false };
    let mut chosen = None;
    edit::each_line(p, |e, line| {
        if !matches!(*line, Stmt::Let(v) if v == pass.groups) {
            return false;
        }
        let one = |k: f32| (Scalar::F32, k.to_bits());
        let all = [[(Scalar::U32, 1), (Scalar::U32, 0)], [one(0.5), one(1.0)], [one(0.5), one(0.75)]];
        chosen = Some(all.map(|k| {
            let [half, whole] = k.map(|(scalar, k)| e.constant(scalar, k));
            e.make(Op::Select, Ty::one(k[0].0), &[pass.half, half, whole], pass.groups)
        }));
        true
    });
    let Some([shift, scale, middle]) = chosen else { return false };
    for &v in &pass.doubled {
        p.values[v.0 as usize].args[1] = shift;
    }
    for &v in &pass.halved {
        let (n, _) = with(p, v, Op::FloatMulZero, 0.5f32.to_bits()).expect("as it was found");
        p.values[v.0 as usize].args[n] = scale;
    }
    edit::each_line(p, |e, line| {
        let Stmt::Let(v) = *line else { return false };
        let Op::Access(a) = e.p.def(v).op else { return false };
        let What::Gather { channel: 1, .. } = e.p.access(a).what else { return false };
        let Some(at) = place(e.p, v) else { return false };
        // The middles have other readers.
        let new = at.map(|n| {
            let mut d = *e.p.def(n);
            for a in &mut d.args[..2] {
                if pass.middles.contains(a) {
                    let (_, texel) = with(e.p, *a, Op::FloatAdd, 0.5f32.to_bits()).expect("as it was found");
                    *a = e.make(Op::FloatAdd, Ty::F32, &[middle, texel], *a);
                }
            }
            e.make(d.op, d.ty, &d.args[..2], n)
        });
        e.p.accesses[a.0 as usize].at = Address::Texel([Some(new[0]), Some(new[1]), None, None]);
        true
    });
    for b in 0..p.bodies.len() {
        for at in 0..p.bodies[b].len() {
            if let line @ Stmt::Do(v) = p.bodies[b][at]
                && pass.others.contains(&v)
            {
                let [then, other] = [vec![line], vec![]].map(|lines| {
                    p.bodies.push(lines);
                    enginehook_decompiler::clean::Body(p.bodies.len() as u32 - 1)
                });
                p.bodies[b][at] = Stmt::If { when: pass.half, then, other };
            }
        }
    }
    true
}
