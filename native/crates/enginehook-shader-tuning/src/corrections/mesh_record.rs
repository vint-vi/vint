//! The record of a mesh dispatch, as a PC reads it.
//!
//! The title's tessellation of terrain counts the groups of each draw and
//! stores `(count, 0, 0, 0)`. The console reads the first number alone. A PC
//! multiplies the three it has, so nothing would be drawn: the record becomes
//! `(count, 1, 1, 0)`. The fourth word is no part of it.

use enginehook_decompiler::clean::{Access, Clean, Op, Scalar, Stmt, Value, What, each_line};
use enginehook_decompiler::edit;

/// The number stored as `(number, 0, 0, 0)` by `a`.
fn record(p: &Clean, a: &Access) -> Option<Value> {
    let What::Store { mask: 0b1111, data } = a.what else { return None };
    let d = p.def(data);
    let zero = |&v: &Value| p.constant(v) == Some(0);
    let whole = matches!(d.ty.scalar, Scalar::U32 | Scalar::I32);
    (whole && d.op == Op::Vector && p.constant(d.args[0]).is_none() && d.args[1..].iter().all(zero)).then_some(d.args[0])
}

fn stored(p: &Clean, s: Stmt) -> Option<(Value, Value)> {
    let Stmt::Do(v) = s else { return None };
    let Op::Access(a) = p.def(v).op else { return None };
    record(p, p.access(a)).map(|count| (v, count))
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let mut found = 0;
    each_line(p, p.main, &mut |s| found += usize::from(stored(p, s).is_some()));
    found == 1
        && edit::each_line(p, |e, line| {
            let Some((store, count)) = stored(e.p, *line) else { return false };
            let Op::Access(a) = e.p.def(store).op else { return false };
            let What::Store { data: old, .. } = e.p.access(a).what else { return false };
            let ty = e.p.ty(old);
            let [one, zero] = [1, 0].map(|n| e.constant(ty.scalar, n));
            let new = e.make(Op::Vector, ty, &[count, one, one, zero], old);
            if let What::Store { data, .. } = &mut e.p.accesses[a.0 as usize].what {
                *data = new;
            }
            true
        })
}
