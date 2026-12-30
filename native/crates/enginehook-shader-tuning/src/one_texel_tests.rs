//! The depth of a texel and the one at its place in the full size, as the
//! title's step has them.

use crate::build::{Build, bytes, whole};
use crate::one_texel::once;
use crate::run::{Memory, Texture, run};
use enginehook_decompiler::clean::*;

#[derive(Clone, Copy, PartialEq)]
enum Other {
    Nothing,
    /// The second read is of another view.
    View,
    /// The first one is in an arm that not all lanes of the second took.
    Arm,
    /// The second place is moved by a texel.
    Moved,
    /// The view is written.
    Written,
}

fn program(other: Other) -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let shape = Shape::Texture2D { array: false, samples: false };
    let class = if other == Other::Written { Class::Write } else { Class::Read };
    let views = [(class, 1), (Class::Read, 2)].map(|(class, slot)| {
        let r = b.resource(class, shape, Bound::Root { slot });
        b.p.resources[r.0 as usize].channels = 1;
        whole(r)
    });
    let out = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 3 }));
    let at = [0, 1].map(|n| b.input(Input::DispatchThread(n), Ty::U32));
    let scale = [0, 1, 2, 3].map(|word| b.input(Input::RootConstant { slot: 0, word }, Ty::F32));
    let lane = b.input(Input::GroupIndex, Ty::U32);
    let (half, nothing, two, flag) = (b.f32(0.5), b.f32(0.0), b.u32(2), b.input(Input::RootConstant { slot: 0, word: 4 }, Ty::U32));
    let own = b.make(Op::ShiftLeft, Ty::U32, &[lane, two]);
    let texel = |[x, y]: [Value; 2]| Address::Texel([Some(x), Some(y), None, None]);
    let depth = b.join(nothing);
    let read = |b: &mut Build| {
        let v = b.load(views[0], texel(at), Ty::F32);
        b.line(Stmt::Set(depth, v));
    };
    let some = b.less(lane, flag);
    if other == Other::Arm { b.choose(some, read, |_| {}) } else { read(&mut b) }
    let first = b.read(depth);
    b.store(out, bytes(own, 0), first);
    let full = [0, 1].map(|n| {
        let x = b.make(Op::UnsignedToFloat, Ty::F32, &[at[n]]);
        let x = b.make(Op::FloatAdd, Ty::F32, &[half, x]);
        let x = b.make(Op::FloatMul, Ty::F32, &[x, scale[n]]);
        let x = b.make(Op::Saturate, Ty::F32, &[x]);
        let x = b.make(Op::FloatMul, Ty::F32, &[scale[2 + n], x]);
        let x = b.make(Op::FloatToUnsigned, Ty::U32, &[x]);
        if other == Other::Moved { b.make(Op::IntAdd, Ty::U32, &[x, two]) } else { x }
    });
    let far = b.join(nothing);
    let zero = b.u32(0);
    let which = b.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[flag, zero]);
    b.choose(which, |b| {
        let v = b.load(views[usize::from(other == Other::View)], texel(full), Ty::F32);
        b.line(Stmt::Set(far, v));
    }, |_| {});
    let second = b.read(far);
    b.store(out, bytes(own, 256), second);
    b.finish()
}

#[test]
fn only_a_lane_with_another_texel_reads_again() {
    let mut p = program(Other::Nothing);
    assert!(once(&mut p));
    check::check(&p).unwrap();
    // The arm of the second read: what was read stands in the join, and behind a
    // question the read as it was.
    let [first, second] = p.accesses.iter().enumerate().filter(|(_, a)| matches!(a.at, Address::Texel(_))).map(|(n, _)| n).collect::<Vec<_>>()[..]
    else { panic!("two reads") };
    let made_by = |v: Value, n: usize| p.def(v).op == Op::Access(AccessId(n as u32));
    let arm = p.bodies.iter().find(|b| matches!(b[..], [Stmt::Let(_), Stmt::Let(_), Stmt::Let(_), Stmt::Set(..), Stmt::If { .. }])).unwrap();
    let (Stmt::Set(join, before), Stmt::If { when, then, other }) = (arm[3], arm[4]) else { panic!("{arm:?}") };
    assert!(made_by(before, first) && p.def(when).op == Op::BoolOr && p.body(other).is_empty());
    assert!(matches!(*p.body(then), [Stmt::Let(v), Stmt::Set(to, w)] if v == w && to == join && made_by(v, second)));
}

#[test]
fn both_depths_are_what_they_were_at_any_size() {
    let p = program(Other::Nothing);
    let mut after = p.clone();
    assert!(once(&mut after));
    for full in [[8.0, 8.0], [16.0, 16.0], [5.0, 3.0], [8.0, 11.0]] {
        let mut n = 0;
        let depths = Texture::new(p.resources[0].shape, [16, 16, 1], 1, 1, false, || {
            n += 1;
            (n as f32).to_bits()
        });
        let left = [&p, &after].map(|p| {
            let root = [0.125, 0.125, full[0], full[1]].map(f32::to_bits).into_iter().chain([0]).collect();
            let buffers = vec![vec![], vec![], vec![7; 128]];
            let textures = vec![(0, depths.clone()), (1, depths.clone())];
            let mut memory = Memory { buffers, textures, root: vec![root], ..Memory::default() };
            run(p, [1, 1, 1], &mut memory).unwrap();
            memory.buffers.remove(2)
        });
        assert_eq!(left[0], left[1], "{full:?}");
        assert_eq!(left[0][..64] == left[0][64..], full == [8.0, 8.0]);
    }
}

#[test]
fn another_form_is_left_alone() {
    for other in [Other::View, Other::Arm, Other::Moved, Other::Written] {
        let mut p = program(other);
        let before = p.clone();
        assert!(!once(&mut p));
        assert_eq!(p, before);
    }
}
