//! A point against a list of shapes, as small as the form allows: a capsule
//! pushes it out sideways, a box lifts it above 9. Each shape whose work is
//! done says so in the output, so what was stepped over is seen.

use crate::build::{Build, bytes, whole};
use crate::hair_shapes::step_over;
use crate::run::{Memory, run};
use enginehook_decompiler::{clean::*, improve::improve};

/// The words of a shape's record.
type Record = [u32; 20];

const CAPSULE: u32 = 2;
const BALL: u32 = 4;
const BOX: u32 = 6;
/// A turn of a quarter round z.
const QUARTER: [f32; 4] = [0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2, std::f32::consts::FRAC_1_SQRT_2];
/// What the program's sizes grow by.
const MORE: f32 = 0.01;

/// A shape at the origin, unturned, now and before, with mask 1.
fn shape(kind: u32, sizes: [f32; 3]) -> Record {
    let mut r = [0; 20];
    (0..3).for_each(|n| r[n] = sizes[n].to_bits());
    (r[3], r[7]) = (kind, 1);
    (r[11], r[15]) = (1f32.to_bits(), 1f32.to_bits());
    r
}

fn with(mut r: Record, first: usize, words: &[f32]) -> Record {
    words.iter().zip(&mut r[first..]).for_each(|(x, w)| *w = x.to_bits());
    r
}

/// How the program is made: whether it rubs, whether it has the ball's arm.
#[derive(Clone, Copy, PartialEq)]
enum Made {
    Plain,
    Rubbing,
    WithoutBall,
}

fn program(made: Made) -> Clean {
    let mut b = Build::new([1; 3]);
    let root = |b: &mut Build, class, slot| whole(b.resource(class, Shape::Bytes, Bound::Root { slot }));
    let [given, shapes, out] = [(Class::Read, 0), (Class::Read, 1), (Class::Write, 2)].map(|(c, s)| root(&mut b, c, s));
    let [zero, one, size] = [0, 1, 80].map(|k| b.u32(k));
    let none = b.f32(0.0);
    let given = [0, 1, 2, 3, 4, 5, 6].map(|n| b.load(given, bytes(None, 4 * n), Ty::F32));
    let more = given[6];
    let end = b.load(shapes, bytes(None, 0), Ty::U32);
    let at = [0, 1, 2].map(|n| b.join(given[n]));
    let turn = b.join(zero);
    let sizes = [0; 3].map(|_| b.join(none));
    b.turns(|b, name| {
        let n = b.read(turn);
        let point = at.map(|j| b.read(j));
        let first = b.make(Op::IntMul, Ty::U32, &[n, size]);
        let next = b.make(Op::IntAdd, Ty::U32, &[n, one]);
        b.line(Stmt::Set(turn, next));
        let word = |b: &mut Build, n: u32, ty| b.load(shapes, bytes(first, 16 + 4 * n), ty);
        for n in 0..3 {
            let x = word(b, n, Ty::F32);
            b.line(Stmt::Set(sizes[n as usize], x));
        }
        let [kind, mask, marks] = [3, 7, 19].map(|n| word(b, n, Ty::U32));
        let six = b.u32(0x3F);
        let which = b.make(Op::And, Ty::U32, &[kind, six]);
        let is = |b: &mut Build, k: u32| {
            let k = b.u32(k);
            b.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[which, k])
        };
        let done = |b: &mut Build| {
            let place = b.u32(4);
            let place = b.make(Op::IntMul, Ty::U32, &[n, place]);
            b.store(out, bytes(place, 12), one);
        };
        if made == Made::Rubbing {
            let rubs = b.make(Op::ByteToFloat(1), Ty::F32, &[marks]);
            b.store(out, bytes(None, 252), rubs);
        }
        let less = |b: &mut Build, x: Value, y: Value| {
            let y = b.make(Op::FloatNeg, Ty::F32, &[y]);
            b.make(Op::FloatAdd, Ty::F32, &[x, y])
        };
        let from = |b: &mut Build, at: [Value; 3], word_of: u32| {
            [0, 1, 2].map(|n| {
                let c = word(b, word_of + n, Ty::F32);
                less(b, at[n as usize], c)
            })
        };
        let has = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[mask, zero]);
        let work = |b: &mut Build| {
            let offset = from(b, point, 4);
            let turned = word(b, 8, Ty::of(Scalar::F32, 4));
            let w = b.make(Op::Part(3), Ty::F32, &[turned]);
            b.store(out, bytes(None, 248), w);
            let capsule = |b: &mut Build| {
                done(b);
                let radius = b.read(sizes[0]);
                let radius = b.make(Op::FloatAdd, Ty::F32, &[radius, more]);
                let square = b.make(Op::FloatMul, Ty::F32, &[offset[2], offset[2]]);
                let square = b.make(Op::Fused, Ty::F32, &[offset[0], offset[0], square]);
                let far = b.make(Op::Root, Ty::F32, &[square]);
                let deep = less(b, radius, far);
                let deep = b.make(Op::FloatMax, Ty::F32, &[deep, none]);
                let x = b.make(Op::FloatAdd, Ty::F32, &[point[0], deep]);
                b.line(Stmt::Set(at[0], x));
            };
            let cube = |b: &mut Build| {
                done(b);
                let before = from(b, [given[3], given[4], given[5]], 16);
                let edge = b.read(sizes[0]);
                let edge = b.make(Op::FloatAdd, Ty::F32, &[edge, more]);
                let now = b.make(Op::FloatAbs, Ty::F32, &[offset[0]]);
                let inside = b.make(Op::Compare(Compare::FloatLt), Ty::BOOL, &[now, edge]);
                let nine = b.f32(9.0);
                let up = b.make(Op::FloatAdd, Ty::F32, &[before[1], nine]);
                b.choose(inside, |b| b.line(Stmt::Set(at[1], up)), |_| {});
            };
            let when = is(b, CAPSULE);
            b.choose(when, capsule, |b| {
                if made == Made::WithoutBall {
                    let when = is(b, BOX);
                    return b.choose(when, cube, |_| {});
                }
                let when = is(b, BALL);
                b.choose(when, done, |b| {
                    let when = is(b, BOX);
                    b.choose(when, cube, |_| {});
                });
            });
        };
        b.choose(has, work, |_| {});
        let more = b.less(next, end);
        b.choose(more, |_| {}, |b| b.line(Stmt::Break(name)));
    });
    for (n, j) in at.into_iter().enumerate() {
        let x = b.read(j);
        b.store(out, bytes(None, 4 * n as u32), x);
    }
    b.finish()
}

/// The finished program and the same with the pass.
fn both(made: Made) -> [Clean; 2] {
    let mut p = program(made);
    check::check(&p).unwrap();
    improve(&mut p).unwrap();
    let mut q = p.clone();
    assert!(step_over(&mut q), "the form is not found behind `improve`");
    check::check(&q).unwrap();
    [p, q]
}

/// The point behind `shapes`, and which of them were worked on.
fn result(p: &Clean, now: [f32; 3], before: [f32; 3], shapes: &[Record]) -> ([u32; 3], Vec<bool>) {
    let given = now.iter().chain(&before).chain(&[MORE]).map(|x| x.to_bits()).collect();
    let mut list = vec![shapes.len() as u32, 0, 0, 0];
    list.extend(shapes.iter().flatten());
    let mut memory = Memory { buffers: vec![given, list, vec![0; 64]], ..Default::default() };
    run(p, [1; 3], &mut memory).unwrap();
    let out = &memory.buffers[2];
    ([out[0], out[1], out[2]], shapes.iter().enumerate().map(|(n, _)| out[3 + n] == 1).collect())
}

/// Runs both programs: they give the same point. Whether the second worked on
/// the shape.
fn worked([p, q]: &[Clean; 2], now: [f32; 3], before: [f32; 3], shape: Record) -> bool {
    let (without, with) = (result(p, now, before, &[shape]), result(q, now, before, &[shape]));
    assert_eq!(without.0, with.0, "{now:?} {before:?} {shape:x?}");
    assert_eq!(without.1, [true]);
    with.1[0]
}

const HERE: [f32; 3] = [0.5, 0.1, 0.1];

#[test]
fn a_capsule_out_of_reach_is_stepped_over() {
    let all = both(Made::Plain);
    let capsule = shape(CAPSULE, [0.1, 0.05, 0.2]);
    assert!(!worked(&all, [0.5, 0.3, 0.1], HERE, capsule));
    // Touched, and near an end of it.
    assert!(worked(&all, [0.05, 0.1, 0.02], HERE, capsule));
    assert!(worked(&all, [0.01, 0.3, 0.01], HERE, capsule));
    // The next shape has its turn, whatever the first did.
    let near = with(capsule, 4, &[0.5, 0.3, 0.1]);
    let (point, done) = result(&all[1], [0.45, 0.3, 0.1], HERE, &[capsule, near, capsule]);
    assert_eq!((point, done), (result(&all[0], [0.45, 0.3, 0.1], HERE, &[capsule, near, capsule]).0, vec![false, true, false]));
}

#[test]
fn the_edge_of_the_sphere() {
    let all = both(Made::Plain);
    let capsule = shape(CAPSULE, [0.1, 0.05, 0.2]);
    let reach = (0.1 + 0.2 + MORE) * 1.031_25 + 0.001;
    // y and z take little of the distance.
    let at = |x: f32| [x, 0.001, 0.001];
    assert!(worked(&all, at(reach - 1e-4), HERE, capsule));
    assert!(!worked(&all, at(reach + 1e-4), HERE, capsule));
}

#[test]
fn a_shape_that_rubs_has_its_band() {
    let far = [0.1 + 0.2 + MORE + 0.1, 0.001, 0.001];
    let capsule = shape(CAPSULE | 128 << 8, [0.1, 0.05, 0.2]);
    assert!(!worked(&both(Made::Plain), far, HERE, capsule));
    let all = both(Made::Rubbing);
    assert!(worked(&all, far, HERE, capsule));
    assert!(!worked(&all, [1.0, 0.001, 0.001], HERE, capsule));
    let cube = shape(BOX | 128 << 8, [0.1; 3]);
    assert!(worked(&all, [0.5, 0.01, 0.01], [0.5, 0.01, 0.01], cube));
    assert!(!worked(&all, [0.7, 0.01, 0.01], [0.7, 0.01, 0.01], cube));
}

#[test]
fn a_box_beyond_one_face_now_and_before_is_stepped_over() {
    let all = both(Made::Plain);
    let cube = shape(BOX, [0.1, 0.2, 0.3]);
    let at = |x: f32| [x, 0.01, 0.01];
    assert!(!worked(&all, at(0.2), at(0.3), cube));
    assert!(!worked(&all, at(-0.2), at(-0.3), cube));
    // It went through, or was inside.
    assert!(worked(&all, at(0.2), at(-0.2), cube));
    assert!(worked(&all, at(0.05), at(0.3), cube));
    assert!(worked(&all, at(0.2), at(0.05), cube));
    // The width of the question's own edge.
    assert!(worked(&all, at(0.1 + MORE + 1e-4), at(0.3), cube));
    assert!(!worked(&all, at(0.1 + MORE + 3e-4), at(0.3), cube));
    // Turned a quarter, the box is 0.2 wide on x, 0.1 on y. The program itself
    // looks at no rotation.
    let turned = with(with(cube, 8, &QUARTER), 12, &QUARTER);
    let asked = |at: [f32; 3]| result(&all[1], at, at, &[turned]).1[0];
    assert!(asked(at(0.2)) && !asked(at(0.22)));
    assert!(asked([0.01, 0.1, 0.01]) && !asked([0.01, 0.15, 0.01]));
    // It moved: before, it was where the point is.
    assert!(worked(&all, at(0.4), at(0.4), with(cube, 16, &[0.4, 0.0, 0.0])));
}

#[test]
fn whatever_is_unusual_gets_the_titles_work() {
    let all = both(Made::Plain);
    let far = [0.9, 0.8, 0.7];
    for kind in [CAPSULE, BOX] {
        let r = shape(kind, [0.1; 3]);
        assert!(!worked(&all, far, far, r));
        let mark = |n: usize, bits: u32| {
            let mut r = r;
            r[n] |= bits;
            r
        };
        for odd in [mark(3, 1 << 7), mark(7, 1 << 8), mark(7, 1 << 19), mark(19, 1), mark(19, 2), mark(19, 4)] {
            assert!(worked(&all, far, far, odd), "{odd:x?}");
        }
        // No number: in the centre, the rotation or the sizes.
        for n in [0, 1, 2, 4, 5, 6, 8, 9, 10, 11] {
            for x in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let [p, q] = &all;
                let odd = with(r, n, &[x]);
                assert_eq!(result(q, far, far, &[odd]).1, [true], "{n} {x}");
                assert_eq!(result(p, far, far, &[odd]).0.map(plain), result(q, far, far, &[odd]).0.map(plain));
            }
        }
        // A rotation that is none, and a point on an axis or not finite.
        assert!(worked(&all, far, far, with(r, 8, &[0.0; 4])));
        assert!(worked(&all, [0.9, 0.0, 0.7], far, r));
        assert!(worked(&all, [0.9, -1e-20, 0.7], far, r));
        assert_eq!(result(&all[1], [f32::NAN, 0.8, 0.7], far, &[r]).1, [true]);
    }
    let r = shape(BOX, [0.1; 3]);
    for n in [12, 15, 16, 18] {
        assert_eq!(result(&all[1], far, far, &[with(r, n, &[f32::NAN])]).1, [true], "{n}");
    }
    assert!(worked(&all, far, far, shape(BALL, [0.1; 3])));
}

/// All NaNs are one.
fn plain(bits: u32) -> u32 {
    if f32::from_bits(bits).is_nan() { f32::NAN.to_bits() } else { bits }
}

#[test]
fn another_form_is_left_alone() {
    let mut p = program(Made::WithoutBall);
    improve(&mut p).unwrap();
    let before = p.clone();
    assert!(!step_over(&mut p));
    assert_eq!(p, before);
}
