//! A point of a hair leaves out the collision shapes it cannot touch.
//!
//! The solves of the hair try each point against every shape of its piece, some
//! 50 to 60, up to 120 times a frame. They leave a shape out by its mask, never
//! by its distance: a capsule or a box costs the same whether the point is near
//! or not, and one that is not touched changes nothing. Now the point first asks
//! whether the shape is out of reach: a capsule by a sphere around all of it, a
//! box by its faces, where the point is and where it was. The tests are wide:
//! what is near enough to matter always gets the work the title wrote, whose
//! arithmetic is untouched. So does everything unusual: other kinds, soft shapes
//! and marked ones, a rotation that is none, numbers that are not finite, a point
//! on an axis.
//!
//! The form: one loop reads a record of 80 bytes and does nothing for a shape
//! whose mask the piece has not. Behind that it asks for a capsule, then a ball,
//! then a box, in one place alone that shapes without a mark get to; takes the
//! centre of now from the point in front of them and the centre of before in the
//! box's arm; and adds one number to each size.
//!
//! Why a shape out of reach changes nothing: such a capsule or box gives a depth
//! below 0 and a weight of 0, or, where it does not rub, one that only soft and
//! marked shapes use. Behind the shapes the point moves by depth times direction,
//! and every sum and maximum takes the weight. The form alone does not say so:
//! it hangs on all the lines behind the shapes. They were read and run for the
//! programs in the list, so no other gets this.
//!
//! The record of a shape, by its words: 0 to 2 the sizes, 3 the kind and bytes,
//! 4 to 6 the centre, 7 the mask, 8 to 11 the rotation, 12 to 15 and 16 to 18
//! the rotation and the centre one step ago, 19 marks.

use enginehook_decompiler::clean::{
    Access, AccessId, Address, Body, Class, Clean, Compare, Def, Join, Offset, Op, Scalar, Stmt, Ty, Value, What,
};
use std::collections::BTreeSet;

const CAPSULE: u32 = 2;
const BALL: u32 = 4;
const BOX: u32 = 6;
/// The kind, and the bit of a soft shape.
const KIND: u32 = 0x3F;
const KIND_AND_SOFT: u32 = 0xBF;
/// What a shape does beside pushing: marks of the mask's word and of the last.
const MARKED: [(u32, u32); 2] = [(7, 0x8_0100), (19, 7)];
const CENTRE: u32 = 4;
const ROTATION: u32 = 8;
const OLD_ROTATION: u32 = 12;
const OLD_CENTRE: u32 = 16;

/// The question's own width: the sphere is that much larger, and the faces that
/// much further out.
const WIDER: f32 = 1.031_25;
const SPHERE: f32 = 0.001;
const FACE: f32 = 2e-4;
/// Offsets and sizes below 4 metres.
const FAR: f32 = 4.0;
/// How far the square of a rotation's length may be from 1.
const TURN: f32 = 1.0 / 128.0;
/// 2^-38: a component below it may lose its bits even to a shape that misses.
const TINY: u32 = 0x2C80_0000;
const BYTE: f32 = 1.0 / 255.0;

/// A word of a record in memory: the access it is read by, the record's address
/// and the bytes added.
#[derive(Clone, Copy)]
struct Word {
    by: AccessId,
    record: Value,
    byte: u32,
}

fn word(p: &Clean, v: Value) -> Option<Word> {
    let d = p.def(v);
    match d.op {
        Op::Bits => word(p, d.args[0]),
        Op::Part(n) => word(p, d.args[0]).map(|w| Word { byte: w.byte + 4 * u32::from(n), ..w }),
        Op::Access(by) => {
            let a = p.access(by);
            let (Some(on), Address::Bytes(at), What::Load { .. }) = (a.on, a.at, a.what) else { return None };
            let read = p.resources[on.resource.0 as usize].class == Class::Read && d.ty.scalar.bits() == 32;
            read.then_some(Word { by, record: at.value?, byte: at.fixed })
        }
        _ => None,
    }
}

/// The number of the word `v` is in the records that hold `kind` as word 3.
fn number(p: &Clean, kind: Word, v: Value) -> Option<u32> {
    let w = word(p, v)?;
    let same = w.record == kind.record && p.access(w.by).on == p.access(kind.by).on;
    let bytes = (w.byte + 12).checked_sub(kind.byte).filter(|b| same && b % 4 == 0 && *b < 80)?;
    Some(bytes / 4)
}

/// The other operand where one is the constant `k`.
fn beside(p: &Clean, d: &Def, k: u32) -> Option<Value> {
    let [a, b, ..] = d.args;
    if p.constant(b) == Some(k) { Some(a) } else { (p.constant(a) == Some(k)).then_some(b) }
}

/// The word whose bits `mask` the line `s` asks to be `n`; the arm of yes, that
/// of no.
fn asks(p: &Clean, s: &Stmt, mask: u32, n: u32) -> Option<(Value, Body, Body)> {
    let Stmt::If { when, mut then, mut other } = *s else { return None };
    let mut d = p.def(when);
    while d.op == Op::BoolNot {
        (then, other) = (other, then);
        d = p.def(d.args[0]);
    }
    match d.op {
        Op::Compare(Compare::IntEq) => {}
        Op::Compare(Compare::IntNe) => (then, other) = (other, then),
        _ => return None,
    }
    let bits = p.def(beside(p, d, n)?);
    (bits.op == Op::And).then(|| beside(p, bits, mask)).flatten().map(|word| (word, then, other))
}

/// The work for the kind `n` of `kind` in this body, and the other arm.
fn arm(p: &Clean, b: Body, kind: Value, n: u32) -> Option<(Body, Body)> {
    let mut all = p.body(b).iter().filter_map(|s| asks(p, s, KIND, n));
    all.find(|a| a.0 == kind).map(|(_, then, other)| (then, other))
}

/// Whether only shapes with a mark get to the body `b`.
fn marked(p: &Clean, parents: &[Option<Parent>], kind: Word, mut b: Body) -> bool {
    while let Some((up, line, _)) = parents[b.0 as usize] {
        let s = &p.body(up)[line];
        let by = |bit: u32| asks(p, s, bit, 0).is_some_and(|(v, _, no)| no == b && number(p, kind, v) == Some(19));
        if [1, 2, 4].into_iter().any(by) {
            return true;
        }
        b = up;
    }
    false
}

/// What the question needs to know of the program.
struct Found {
    kind: Value,
    word: Word,
    /// What a turn of the loop does for a shape whose mask the piece has.
    all: Body,
    /// The bodies from there to the one that holds the shapes' work, each with
    /// how many lines stand in front of the next.
    way: Vec<(Body, usize)>,
    /// The values that are there in front of `all`.
    seen: BTreeSet<Value>,
    /// The point, now and one step ago.
    points: [[Value; 3]; 2],
    /// What the sizes grow by for points further down the hair.
    more: Value,
}

/// The point in `point - centre`, from the lines `of`.
fn point(p: &Clean, of: &[Stmt], kind: Word, centre: u32) -> Option<[Value; 3]> {
    let mut found = [None; 3];
    for s in of {
        let Stmt::Let(v) = *s else { continue };
        let d = p.def(v);
        if d.op != Op::FloatAdd {
            continue;
        }
        for [at, less] in [[d.args[0], d.args[1]], [d.args[1], d.args[0]]] {
            let axis = (p.def(less).op == Op::FloatNeg).then(|| number(p, kind, p.def(less).args[0])).flatten();
            if let Some(axis) = axis.and_then(|n| n.checked_sub(centre)).filter(|&n| n < 3) {
                let there = found[axis as usize].get_or_insert(at);
                if *there != at {
                    return None;
                }
            }
        }
    }
    let [Some(x), Some(y), Some(z)] = found else { return None };
    Some([x, y, z])
}

/// The body a body stands in, at which line of it, and whether as a loop.
type Parent = (Body, usize, bool);

/// Where each body stands.
fn parents(p: &Clean) -> Vec<Option<Parent>> {
    let mut all = vec![None; p.bodies.len()];
    for (b, lines) in p.bodies.iter().enumerate() {
        for (i, s) in lines.iter().enumerate() {
            let at = |looped| Some((Body(b as u32), i, looped));
            match *s {
                Stmt::If { then, other, .. } => (all[then.0 as usize], all[other.0 as usize]) = (at(false), at(false)),
                Stmt::Loop { body, .. } => all[body.0 as usize] = at(true),
                _ => {}
            }
        }
    }
    all
}

fn find(p: &Clean) -> Option<Found> {
    let parents = parents(p);
    // The one place that asks for a capsule, then a ball, then a box, of shapes
    // without a mark.
    let mut places = (0..p.bodies.len() as u32).map(Body).filter_map(|b| {
        let mut lines = p.body(b).iter().enumerate();
        let (at, (kind, capsule, other)) = lines.find_map(|(i, s)| asks(p, s, KIND, CAPSULE).map(|a| (i, a)))?;
        let (_, other) = arm(p, other, kind, BALL)?;
        let (cube, _) = arm(p, other, kind, BOX)?;
        let shape = word(p, kind)?;
        (!marked(p, &parents, shape, b)).then_some((b, at, capsule, cube, kind, shape))
    });
    let (Some((work, line, capsule, cube, kind, shape)), None) = (places.next(), places.next()) else { return None };
    let mut way = vec![(work, line)];
    let (all, seen) = loop {
        let last = way[way.len() - 1].0;
        let (up, line, looped) = parents[last.0 as usize]?;
        if looped {
            return None;
        }
        if parents[up.0 as usize]?.2 {
            // The lines of the turn in front of the shape's own.
            let mut seen = BTreeSet::new();
            let mut at = Some((up, line, false));
            while let Some((b, line, _)) = at {
                seen.extend(p.body(b)[..line].iter().filter_map(|s| if let Stmt::Let(v) = *s { Some(v) } else { None }));
                at = parents[b.0 as usize];
            }
            break (last, seen);
        }
        way.push((up, line));
    };
    let there = |v: Value| seen.contains(&v) || matches!(p.def(v).op, Op::Constant(_) | Op::Input(_));
    let now = point(p, &p.body(work)[..line], shape, CENTRE)?;
    let before = point(p, p.body(cube), shape, OLD_CENTRE)?;
    // A size waits in a join, for some kinds pack it otherwise.
    let is_size = |v: Value| {
        let Op::Join(j) = p.def(v).op else { return false };
        let sizes = |s: &Stmt| matches!(*s, Stmt::Set(to, v) if to == j && number(p, shape, v).is_some_and(|n| n < 3));
        p.bodies.iter().flatten().any(sizes)
    };
    let mut more = p.body(capsule).iter().filter_map(|s| {
        let Stmt::Let(v) = *s else { return None };
        let Def { op: Op::FloatAdd, args: [a, b, ..], .. } = *p.def(v) else { return None };
        [(a, b), (b, a)].into_iter().find(|&(size, by)| is_size(size) && !is_size(by)).map(|(_, by)| by)
    });
    let first = more.next()?;
    let ours = more.all(|v| v == first) && there(first) && there(kind) && now.iter().chain(&before).all(|&v| there(v));
    ours.then_some(Found { kind, word: shape, all, way, seen, points: [now, before], more: first })
}

/// Lines being written.
struct Lines<'a> {
    p: &'a mut Clean,
    lines: Vec<Stmt>,
    place: u32,
}

impl Lines<'_> {
    fn line(&mut self, op: Op, ty: Ty, args: &[Value], uniform: bool) -> Value {
        let mut all = [Value::NONE; 4];
        all[..args.len()].copy_from_slice(args);
        let v = self.p.add(Def { op, ty, args: all, uniform, precise: false, place: self.place });
        self.lines.push(Stmt::Let(v));
        v
    }

    fn make(&mut self, op: Op, ty: Ty, args: &[Value]) -> Value {
        let uniform = args.iter().all(|&a| self.p.def(a).uniform);
        self.line(op, ty, args, uniform)
    }

    fn constant(&mut self, of: Scalar, bits: u32) -> Value {
        let none = [Value::NONE; 4];
        self.p.add(Def { op: Op::Constant(bits), ty: Ty::one(of), args: none, uniform: true, precise: false, place: u32::MAX })
    }

    fn number(&mut self, x: f32) -> Value {
        self.constant(Scalar::F32, x.to_bits())
    }

    fn float(&mut self, op: Op, args: &[Value]) -> Value {
        self.make(op, Ty::F32, args)
    }

    fn sum(&mut self, all: &[Value]) -> Value {
        let (&first, more) = all.split_first().expect("a sum of something");
        more.iter().fold(first, |a, &b| self.float(Op::FloatAdd, &[a, b]))
    }

    fn less(&mut self, a: Value, b: Value) -> Value {
        self.make(Op::Compare(Compare::FloatLt), Ty::BOOL, &[a, b])
    }

    fn below(&mut self, a: Value, k: f32) -> Value {
        let k = self.number(k);
        self.less(a, k)
    }

    fn both(&mut self, all: &[Value]) -> Value {
        all[1..].iter().fold(all[0], |a, &b| self.make(Op::BoolAnd, Ty::BOOL, &[a, b]))
    }

    /// The bits `mask` of the word `v`.
    fn bits(&mut self, v: Value, mask: u32) -> Value {
        let ty = self.p.ty(v);
        let mask = self.constant(ty.scalar, mask);
        self.make(Op::And, ty, &[v, mask])
    }

    fn equals(&mut self, v: Value, n: u32) -> Value {
        let n = self.constant(self.p.ty(v).scalar, n);
        self.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[v, n])
    }

    fn square(&mut self, v: &[Value]) -> Value {
        let first = self.float(Op::FloatMul, &[v[0], v[0]]);
        v[1..].iter().fold(first, |sum, &x| self.float(Op::Fused, &[x, x, sum]))
    }

    fn from(&mut self, at: [Value; 3], centre: [Value; 3]) -> [Value; 3] {
        [0, 1, 2].map(|n| {
            let less = self.float(Op::FloatNeg, &[centre[n]]);
            self.float(Op::FloatAdd, &[at[n], less])
        })
    }

    /// The rotation is one; false for a NaN.
    fn turns(&mut self, turn: [Value; 4]) -> Value {
        let length = self.square(&turn);
        let one = self.number(-1.0);
        let off = self.float(Op::FloatAdd, &[length, one]);
        let off = self.float(Op::FloatAbs, &[off]);
        self.below(off, TURN)
    }

    /// The point from the shape's centre, the square of the distance, and
    /// whether that is below [`FAR`] and the point off the axes: false for a NaN.
    fn offset(&mut self, now: [Value; 3], centre: [Value; 3]) -> ([Value; 3], Value, Value) {
        let offset = self.from(now, centre);
        let square = self.square(&offset);
        let near = self.below(square, FAR * FAR);
        let sides = now.map(|x| self.float(Op::FloatAbs, &[x]));
        let least = sides[1..].iter().fold(sides[0], |a, &b| self.float(Op::FloatMin, &[a, b]));
        let tiny = self.constant(Scalar::F32, TINY);
        let whole = self.less(tiny, least);
        (offset, square, self.both(&[near, whole]))
    }

    /// `v` seen from the shape: `t = cross(v, q) + q.w * v`, then
    /// `v + 2 * cross(t, q)`, as the title does it.
    fn turned(&mut self, v: [Value; 3], q: [Value; 4]) -> [Value; 3] {
        let cross = |l: &mut Self, a: [Value; 3], n: usize| {
            let (next, last) = ((n + 1) % 3, (n + 2) % 3);
            let less = l.float(Op::FloatMul, &[a[last], q[next]]);
            let less = l.float(Op::FloatNeg, &[less]);
            l.float(Op::Fused, &[a[next], q[last], less])
        };
        let t = [0, 1, 2].map(|n| {
            let c = cross(self, v, n);
            self.float(Op::Fused, &[q[3], v[n], c])
        });
        let two = self.number(2.0);
        [0, 1, 2].map(|n| {
            let c = cross(self, t, n);
            self.float(Op::Fused, &[two, c, v[n]])
        })
    }

    /// The words of a record from `first` on, as `of`, out of the reads
    /// `there`; all of them in one new read where one is missing.
    fn words<const N: usize>(&mut self, kind: Word, there: &[Value], first: u32, of: Scalar) -> [Value; N] {
        let mut all: [_; N] = std::array::from_fn(|n| covering(self.p, kind, there, first + n as u32));
        if all.contains(&None) {
            let at = Address::Bytes(Offset { value: Some(kind.record), fixed: kind.byte - 12 + 4 * first });
            let what = What::Load { mask: (1 << N) - 1, level: None };
            self.p.accesses.push(Access { at, what, field: None, ..*self.p.access(kind.by) });
            let access = Op::Access(AccessId(self.p.accesses.len() as u32 - 1));
            let read = self.line(access, Ty::of(of, N as u8), &[], self.p.def(kind.record).uniform);
            all = std::array::from_fn(|n| Some((read, n as u8)));
        }
        all.map(|known| {
            let (read, n) = known.expect("a word that was read");
            let Ty { scalar, width } = self.p.ty(read);
            let v = if width == 1 { read } else { self.make(Op::Part(n), Ty::one(scalar), &[read]) };
            if scalar == of { v } else { self.make(Op::Bits, Ty::one(of), &[v]) }
        })
    }

    /// Whether the shape is out of the point's reach, into `out`.
    fn ask(&mut self, f: &Found, there: &[Value], out: Join) {
        let Found { kind, word, more, points: [now, before], .. } = *f;
        let [no, zero] = [Scalar::Bool, Scalar::U32].map(|of| self.constant(of, 0));
        self.lines.push(Stmt::Set(out, no));
        let marks = MARKED.map(|(n, mask)| {
            let [v] = self.words(word, there, n, Scalar::U32);
            self.bits(v, mask)
        });
        let marks = self.make(Op::Or, Ty::U32, &marks);
        let plain = self.make(Op::Compare(Compare::IntEq), Ty::BOOL, &[marks, zero]);
        let centre = self.words(word, there, CENTRE, Scalar::F32);
        let turn = self.words(word, there, ROTATION, Scalar::F32);
        let turns = self.turns(turn);
        let sizes: [_; 3] = self.words(word, there, 0, Scalar::F32);
        let sizes = sizes.map(|x| self.float(Op::FloatAbs, &[x]));
        let size = self.sum(&sizes);
        let small = self.below(size, FAR);
        let ours = self.both(&[plain, turns, small]);
        let which = self.bits(kind, KIND_AND_SOFT);
        // All of that is one for the wave; what hangs on the point is asked in
        // the arms. Where a shape rubs, it does so from its band on.
        let more = if rubs(self.p, word) {
            let band = self.float(Op::ByteToFloat(1), &[kind]);
            let byte = self.number(BYTE);
            self.float(Op::Fused, &[band, byte, more])
        } else {
            more
        };

        let capsule = self.arm(|l| {
            // Two radii and half the length between them.
            let radius = l.float(Op::FloatMax, &[sizes[0], sizes[1]]);
            let reach = l.sum(&[radius, sizes[2], more]);
            let [wider, sphere] = [WIDER, SPHERE].map(|k| l.number(k));
            let reach = l.float(Op::Fused, &[reach, wider, sphere]);
            let reach = l.float(Op::FloatMul, &[reach, reach]);
            let (_, square, sound) = l.offset(now, centre);
            let far = l.less(reach, square);
            let far = l.both(&[sound, far]);
            l.lines.push(Stmt::Set(out, far));
        });
        let cube = self.arm(|l| {
            let old_turn = l.words(word, there, OLD_ROTATION, Scalar::F32);
            let old_centre = l.words(word, there, OLD_CENTRE, Scalar::F32);
            let old_offset = l.from(before, old_centre);
            let old_square = l.square(&old_offset);
            let old_near = l.below(old_square, FAR * FAR);
            let old_turns = l.turns(old_turn);
            let (offset, _, sound) = l.offset(now, centre);
            let [a, b] = [l.turned(offset, turn), l.turned(old_offset, old_turn)];
            let face = l.number(FACE);
            let more = l.float(Op::FloatAdd, &[more, face]);
            // Beyond the same face now and before, so on the way as well.
            let beyond = [0, 1, 2].map(|n| {
                let low = l.float(Op::FloatMin, &[a[n], b[n]]);
                let high = l.float(Op::FloatMax, &[a[n], b[n]]);
                let high = l.float(Op::FloatNeg, &[high]);
                let out = l.float(Op::FloatMax, &[low, high]);
                let edge = l.float(Op::FloatAdd, &[sizes[n], more]);
                l.less(edge, out)
            });
            let beyond = beyond[1..].iter().fold(beyond[0], |a, &b| l.make(Op::BoolOr, Ty::BOOL, &[a, b]));
            let far = l.both(&[old_near, old_turns, sound, beyond]);
            l.lines.push(Stmt::Set(out, far));
        });
        let none = self.arm(|_| {});
        let other = self.arm(|l| {
            let when = l.equals(which, BOX);
            l.lines.push(Stmt::If { when, then: cube, other: none });
        });
        let asked = self.arm(|l| {
            let when = l.equals(which, CAPSULE);
            l.lines.push(Stmt::If { when, then: capsule, other });
        });
        let none = self.arm(|_| {});
        self.lines.push(Stmt::If { when: ours, then: asked, other: none });
    }

    /// A body of its own with the lines of `f`.
    fn arm(&mut self, f: impl FnOnce(&mut Self)) -> Body {
        let before = std::mem::take(&mut self.lines);
        f(self);
        self.p.bodies.push(std::mem::replace(&mut self.lines, before));
        Body(self.p.bodies.len() as u32 - 1)
    }
}

/// The read among `there` that has word `n` of the record, and which part of it.
fn covering(p: &Clean, kind: Word, there: &[Value], n: u32) -> Option<(Value, u8)> {
    there.iter().find_map(|&v| {
        let part = n.checked_sub(number(p, kind, v)?)?;
        (part < u32::from(p.ty(v).width)).then_some((v, part as u8))
    })
}

fn is_read(p: &Clean, kind: Word, v: Value) -> bool {
    matches!(p.def(v).op, Op::Access(_)) && number(p, kind, v).is_some()
}

/// Whether the program asks how much a shape rubs, a byte of its last word.
fn rubs(p: &Clean, kind: Word) -> bool {
    let marks = |v: Value| number(p, kind, v) == Some(19);
    p.values.iter().any(|d| match d.op {
        Op::ByteToFloat(1) => marks(d.args[0]),
        Op::UnsignedField => marks(d.args[0]) && p.constant(d.args[1]) == Some(8),
        Op::ShiftRight => marks(d.args[0]) && p.constant(d.args[1]) == Some(8),
        _ => false,
    })
}

pub(crate) fn step_over(p: &mut Clean) -> bool {
    let Some(f) = find(p) else { return false };
    let mut there: Vec<Value> = f.seen.iter().copied().filter(|&v| is_read(p, f.word, v)).collect();
    // The centre and the rotation are read for every shape: at once, then.
    let mut lines = vec![];
    for &(b, line) in f.way.iter().rev() {
        let mut n = 0;
        let mut body = std::mem::take(&mut p.bodies[b.0 as usize]);
        body.retain(|s| {
            n += 1;
            let Stmt::Let(v) = *s else { return true };
            let first = is_read(p, f.word, v).then(|| number(p, f.word, v)).flatten();
            let ours = n <= line && first.is_some_and(|w| (CENTRE..OLD_ROTATION).contains(&w));
            if ours {
                there.push(v);
                lines.push(*s);
            }
            !ours
        });
        p.bodies[b.0 as usize] = body;
    }
    p.joins.push(Ty::BOOL);
    let out = Join(p.joins.len() as u32 - 1);
    let place = p.def(f.kind).place;
    let work = std::mem::take(&mut p.bodies[f.all.0 as usize]);
    let mut l = Lines { p, lines, place };
    l.ask(&f, &there, out);
    let when = l.line(Op::Join(out), Ty::BOOL, &[], false);
    let then = l.arm(|_| {});
    let other = l.arm(|l| l.lines = work);
    l.lines.push(Stmt::If { when, then, other });
    p.bodies[f.all.0 as usize] = l.lines;
    true
}
