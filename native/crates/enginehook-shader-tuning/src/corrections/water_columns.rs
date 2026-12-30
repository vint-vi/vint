//! Every column of the light under water is written, at every size of the
//! picture.
//!
//! The volume has a column of 68 cells for each 16 by 16 pixels of the picture,
//! and one for the rest where the sizes do not divide: 120 by 68 at 1920 by
//! 1080. A group of 8 by 8 threads chooses the thread that sees farthest and
//! writes one column, at the thread's place in the picture times the number of
//! columns. Where the sizes divide, every thread of a group has the same column.
//! Where they do not, 68 columns lie over 67.5 groups, the threads of one group
//! fall into two, and a column that no chosen thread falls into keeps the light
//! of an older frame. Now it is the column of the group's first thread, whichever
//! is chosen. All the way across, the first threads move against the columns by
//! less than one column, so each group has its own and none is left out.

use enginehook_decompiler::clean::{Address, Class, Clean, Def, Input, Op, Resource, Scalar, Shape, Stage, Stmt, Ty, Value, What};
use enginehook_decompiler::edit;

/// The column's number along axis `n`, taken apart.
struct Column {
    /// What the line makes a whole number of.
    line: Value,
    /// The thread's place: the middle of its pixel times the size of one.
    place: Value,
    pixel: Value,
    /// How many columns there are.
    count: Value,
    axis: u8,
}

/// `v` is the product of two: both ways round.
fn factors(p: &Clean, v: Value, op: Op) -> Option<[[Value; 2]; 2]> {
    let d = p.def(v);
    let [a, b] = [d.args[0], d.args[1]];
    (d.op == op).then_some([[a, b], [b, a]])
}

/// Whether `v` is the middle of the thread's pixel, counted from the picture's edge.
fn middle(p: &Clean, v: Value, axis: u8) -> bool {
    factors(p, v, Op::FloatAdd).into_iter().flatten().any(|[half, n]| {
        let thread = p.def(n);
        p.constant(half) == Some(0.5f32.to_bits())
            && thread.op == Op::UnsignedToFloat
            && p.def(thread.args[0]).op == Op::Input(Input::DispatchThread(axis))
    })
}

fn column(p: &Clean, line: Value, axis: u8) -> Option<Column> {
    if p.def(line).op != Op::FloatToUnsigned {
        return None;
    }
    let product = factors(p, p.def(line).args[0], Op::FloatMulZero)?;
    product.into_iter().find_map(|[count, place]| {
        let [_, pixel] = factors(p, place, Op::FloatMul)?.into_iter().find(|&[n, _]| middle(p, n, axis))?;
        (p.def(count).uniform && p.def(pixel).uniform).then_some(Column { line, place, pixel, count, axis })
    })
}

pub(super) fn repair(p: &mut Clean) -> bool {
    let Stage::Compute { threads: [8, 8, 1] } = p.stage else { return false };
    let mut columns: Vec<Column> = Vec::new();
    for s in p.bodies.iter().flatten() {
        let Stmt::Do(v) = *s else { continue };
        let Op::Access(a) = p.def(v).op else { continue };
        let a = p.access(a);
        let volume = |r: &Resource| r.class == Class::Write && r.shape == Shape::Texture3D;
        if !matches!(a.what, What::Store { .. }) || !a.on.is_some_and(|on| volume(&p.resources[on.resource.0 as usize])) {
            continue;
        }
        let Address::Texel([Some(x), Some(y), ..]) = a.at else { return false };
        for (axis, line) in [(0, x), (1, y)] {
            if columns.iter().any(|c| c.line == line) {
                continue;
            }
            let Some(c) = column(p, line, axis) else { return false };
            columns.push(c);
        }
    }
    edit::each_line(p, |e, line| {
        let Stmt::Let(v) = *line else { return false };
        let Some(c) = columns.iter().find(|c| c.line == v) else { return false };
        let input = Op::Input(Input::GroupId(c.axis));
        let group = e.p.add(Def { op: input, ty: Ty::U32, args: [Value::NONE; 4], uniform: true, precise: false, place: u32::MAX });
        let [three, half] = [(Scalar::U32, 3), (Scalar::F32, 0.5f32.to_bits())].map(|(of, bits)| e.constant(of, bits));
        let first = e.make(Op::ShiftLeft, Ty::U32, &[group, three], c.place);
        let first = e.make(Op::UnsignedToFloat, Ty::F32, &[first], c.place);
        let first = e.make(Op::FloatAdd, Ty::F32, &[half, first], c.place);
        let place = e.make(Op::FloatMul, Ty::F32, &[c.pixel, first], c.place);
        let at = e.make(Op::FloatMulZero, Ty::F32, &[c.count, place], c.place);
        e.p.values[v.0 as usize].args[0] = at;
        true
    })
}
