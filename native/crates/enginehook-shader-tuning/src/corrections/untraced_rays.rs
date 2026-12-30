//! No colour is taken of a ray that was not traced.
//!
//! The passes behind the traced reflections read a texel's ray and then, at the
//! same texel, its colour. A ray of all ones is none. Bit 29 marks one that was
//! not traced in this frame: nobody wrote its colour, which is that of an
//! earlier frame. Wherever else these programs read a colour they ask for the
//! bit; in one place each they ask for all ones alone. There a ray that was not
//! traced now counts as none, and the program does what it does without a ray.

use enginehook_decompiler::clean::{Address, Clean, Compare, Op, Scalar, Stmt, Ty, Value, What};
use enginehook_decompiler::edit;

const NOT_TRACED: u32 = 1 << 29;

/// The texel that `v` was loaded from.
fn texel(p: &Clean, v: Value) -> Option<Address> {
    let Op::Access(a) = p.def(v).op else { return None };
    let a = p.access(a);
    (a.on.is_some() && matches!((a.at, a.what), (Address::Texel(_), What::Load { .. }))).then_some(a.at)
}

/// The ray that `s` asks to be one, of the lines that then read its colour, and
/// whether they are those of the answer yes.
fn unasked(p: &Clean, s: &Stmt) -> Option<(Value, bool)> {
    let Stmt::If { when, then, other } = *s else { return None };
    let d = p.def(when);
    let (yes, arm) = match d.op {
        Op::Compare(Compare::IntNe) => (true, then),
        Op::Compare(Compare::IntEq) => (false, other),
        _ => return None,
    };
    let [a, b] = [d.args[0], d.args[1]];
    let ray = [(a, b), (b, a)].into_iter().find(|&(_, ones)| p.constant(ones) == Some(u32::MAX))?.0;
    let at = texel(p, ray)?;
    let colour = |s: &Stmt| matches!(*s, Stmt::Let(v) if texel(p, v) == Some(at) && p.ty(v).scalar.is_float());
    (p.bodies[arm.0 as usize].iter().any(colour) && !asks(p, ray)).then_some((ray, yes))
}

/// Whether the program looks at the bit of `ray`.
fn asks(p: &Clean, ray: Value) -> bool {
    p.values.iter().any(|d| {
        let has = |k: u32| d.args.iter().any(|&a| a != Value::NONE && p.constant(a) == Some(k));
        d.args.contains(&ray) && (has(NOT_TRACED) || has(29))
    })
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let found = p.bodies.iter().flatten().filter(|s| unasked(p, s).is_some()).count();
    found == 1
        && edit::each_line(p, |e, line| {
            let Some((ray, yes)) = unasked(e.p, line) else { return false };
            let Stmt::If { when, .. } = line else { return false };
            let [bit, zero] = [NOT_TRACED, 0].map(|k| e.constant(Scalar::U32, k));
            let bit = e.make(Op::And, Ty::U32, &[ray, bit], *when);
            let (ask, both) = if yes { (Compare::IntEq, Op::BoolAnd) } else { (Compare::IntNe, Op::BoolOr) };
            let traced = e.make(Op::Compare(ask), Ty::BOOL, &[bit, zero], *when);
            *when = e.make(both, Ty::BOOL, &[*when, traced], *when);
            true
        })
}
