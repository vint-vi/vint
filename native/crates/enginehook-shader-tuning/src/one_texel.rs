//! A texel that was read already is not read again.
//!
//! The last step of the indirect light reads the depth of its own pixel, to
//! leave out the sky, and then the depth at the pixel's place in the picture of
//! full size. Where the step runs at full size that is the same texel. The
//! program has no switch for it, so each lane compares the two places: the same
//! place in the same view gives the same number, and only a lane with another
//! one reads. Which sizes the engine gives is nowhere taken for granted.

use enginehook_decompiler::clean::{
    Access, Address, Body, Class, Clean, Compare, Def, Join, Op, Shape, Stmt, Ty, Value, What,
};

struct Again {
    body: Body,
    /// The line that reads, and behind it the one that sets the join.
    line: usize,
    join: Join,
    before: Value,
    /// The two places of each.
    places: [[Value; 2]; 2],
}

fn depth(p: &Clean, v: Value) -> Option<(&Access, [Value; 2])> {
    let Op::Access(id) = p.def(v).op else { return None };
    let (a, r) = (p.access(id), p.access(id).on?);
    let (Address::Texel([Some(x), Some(y), None, None]), What::Load { mask: 1, .. }) = (a.at, a.what) else { return None };
    let view = &p.resources[r.resource.0 as usize];
    let plain = view.class == Class::Read && view.shape == Shape::Texture2D { array: false, samples: false };
    (plain && r.index.is_none()).then_some((a, [x, y]))
}

/// Whether `v` is the middle of texel `from` times a scale, held in 0 to 1, times
/// a size: `from` itself where the two undo each other.
fn scaled(p: &Clean, v: Value, from: Value) -> bool {
    let inner = |v: Value, op: Op| p.def(v).op == op;
    let either = |v: Value, op: Op, f: &dyn Fn(Value) -> bool| inner(v, op) && p.def(v).args[..2].iter().any(|&v| f(v));
    let middle = |v: Value| either(v, Op::FloatAdd, &|v| inner(v, Op::UnsignedToFloat) && p.def(v).args[0] == from);
    let held = |v: Value| inner(v, Op::Saturate) && either(p.def(v).args[0], Op::FloatMul, &middle);
    inner(v, Op::FloatToUnsigned) && either(p.def(v).args[0], Op::FloatMul, &held)
}

/// Looks through `body`, in front of which the lines `seen` ran for its lanes.
fn find(p: &Clean, body: Body, seen: &mut Vec<Value>, found: &mut Vec<Again>) {
    let first = seen.len();
    for (line, s) in p.body(body).iter().enumerate() {
        match *s {
            Stmt::Let(v) => {
                let Some((a, own)) = depth(p, v) else { continue };
                let before = seen.iter().copied().find_map(|before| {
                    let (b, other) = depth(p, before)?;
                    let same = (a.on, a.what, a.coherent) == (b.on, b.what, b.coherent);
                    let near = own.iter().zip(other).all(|(&v, from)| scaled(p, v, from));
                    (same && near).then_some((before, other))
                });
                if let (Some((before, other)), Some(&Stmt::Set(join, to))) = (before, p.body(body).get(line + 1))
                    && to == v
                {
                    found.push(Again { body, line, join, before, places: [own, other] });
                }
                seen.push(v);
            }
            Stmt::If { then, other, .. } => {
                find(p, then, seen, found);
                find(p, other, seen, found);
            }
            Stmt::Loop { body, .. } => find(p, body, seen, found),
            _ => {}
        }
    }
    seen.truncate(first);
}

pub(crate) fn once(p: &mut Clean) -> bool {
    let mut found = Vec::new();
    find(p, p.main, &mut Vec::new(), &mut found);
    let [Again { body, line, join, before, places: [own, other] }] = found[..] else { return false };
    let place = p.def(before).place;
    let mut make = |op: Op, a: Value, b: Value| {
        let args = [a, b, Value::NONE, Value::NONE];
        p.add(Def { op, ty: Ty::BOOL, args, uniform: false, precise: false, place })
    };
    let apart = [0, 1].map(|n| make(Op::Compare(Compare::IntNe), own[n], other[n]));
    let when = make(Op::BoolOr, apart[0], apart[1]);
    let lines = p.bodies[body.0 as usize].clone();
    p.bodies.push(lines[line..line + 2].to_vec());
    let then = Body(p.bodies.len() as u32 - 1);
    p.bodies.push(vec![]);
    let nothing = Body(p.bodies.len() as u32 - 1);
    let new = [
        Stmt::Let(apart[0]),
        Stmt::Let(apart[1]),
        Stmt::Let(when),
        Stmt::Set(join, before),
        Stmt::If { when, then, other: nothing },
    ];
    p.bodies[body.0 as usize].splice(line..line + 2, new);
    true
}
