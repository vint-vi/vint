//! The widest blur of the lamps' shadows is a mean.
//!
//! Where a texel has no light gathered from older frames and its blur is wide,
//! the filter takes 8 more lanes of its tile, 2 pixels away each way, and adds
//! them to its own. It never divides by the 9. What it stores is the square root
//! in 6 bits with a count in the 2 above, so a sum over 1 runs into the count:
//! the next frame takes the texel for one with a history, and the light that is
//! left in the 6 bits is any. Now it is the sum's ninth.

use enginehook_decompiler::clean::{Clean, Join, Op, Scalar, Stmt, Ty, Value};
use enginehook_decompiler::edit;

/// The operands of the sum `v`, taken apart to the last.
fn terms(p: &Clean, v: Value, all: &mut Vec<Value>) {
    let d = p.def(v);
    if d.op == Op::FloatAdd {
        d.args[..2].iter().for_each(|&a| terms(p, a, all));
    } else {
        all.push(v);
    }
}

/// Whether `sum` is one value of the lane and the same of 8 others.
fn nine(p: &Clean, sum: Value) -> bool {
    let mut all = Vec::new();
    terms(p, sum, &mut all);
    let (others, own): (Vec<_>, Vec<_>) = all.into_iter().partition(|&v| p.def(v).op == Op::LaneAt);
    let [own] = own[..] else { return false };
    others.len() == 8 && others.iter().all(|&v| p.def(v).args[0] == own)
}

/// Whether the root of what `j` holds is taken.
fn root_of(p: &Clean, j: Join) -> bool {
    p.bodies.iter().flatten().any(|s| match *s {
        Stmt::Let(v) => p.def(v).op == Op::Root && p.def(p.def(v).args[0]).op == Op::Join(j),
        _ => false,
    })
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let mut found = p.bodies.iter().flatten().filter_map(|s| match *s {
        Stmt::Set(j, v) if nine(p, v) && root_of(p, j) => Some(v),
        _ => None,
    });
    let (Some(sum), None) = (found.next(), found.next()) else { return false };
    drop(found);
    edit::each_line(p, |e, line| {
        let Stmt::Set(_, v) = line else { return false };
        if *v != sum {
            return false;
        }
        let ninth = e.constant(Scalar::F32, (1.0f32 / 9.0).to_bits());
        *v = e.make(Op::FloatMul, Ty::F32, &[ninth, sum], sum);
        true
    })
}
