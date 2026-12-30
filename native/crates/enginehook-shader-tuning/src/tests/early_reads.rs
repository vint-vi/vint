//! A pass by hand: lanes that read a texel, work with it, and read others at
//! places that were known before, one of them behind a condition.

use crate::build::{Build, bytes, whole};
use crate::early_reads::{Pick, hold, start};
use crate::run::{Memory, Texture, run};
use enginehook_decompiler::clean::check::check;
use enginehook_decompiler::clean::*;

/// What of the form is another one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Other {
    Nothing,
    /// The place of the third read hangs on the first.
    Late,
    /// The condition does.
    Asked,
    /// The third texture is written.
    Written,
    /// The place is the counter of a loop behind the first read.
    Counted,
    /// Some lanes are done before the last read.
    Done,
    /// Some lanes are done between the two reads behind the condition.
    DoneThere,
}

const LANES: usize = 64;
const FORM: &[Pick] = &[Pick { every: &[0, 1, 2, 4], behind: &[&[3, 0]] }];

fn program(other: Other) -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let shape = Shape::Texture2D { array: false, samples: false };
    let views = [1, 2, 3, 4, 5].map(|slot| {
        let class = if slot == 3 && other == Other::Written { Class::Write } else { Class::Read };
        let r = b.resource(class, shape, Bound::Root { slot });
        b.p.resources[r.0 as usize].channels = 1;
        whole(r)
    });
    let out = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 6 }));
    let at = [0, 1].map(|n| b.input(Input::DispatchThread(n), Ty::U32));
    let lane = b.input(Input::GroupIndex, Ty::U32);
    let [zero, one, two, three, seven] = [0, 1, 2, 3, 7].map(|k| b.u32(k));
    let own = b.make(Op::ShiftLeft, Ty::U32, &[lane, two]);
    let texel = |x: Value, y: Value| Address::Texel([Some(x), Some(y), None, None]);

    let first = b.load(views[0], texel(at[0], at[1]), Ty::U32);
    let sum = b.join(first);
    let turn = b.join(zero);
    b.turns(|b, name| {
        let (n, so_far) = (b.read(turn), b.read(sum));
        let more = b.make(Op::IntMul, Ty::U32, &[so_far, three]);
        b.line(Stmt::Set(sum, more));
        let next = b.make(Op::IntAdd, Ty::U32, &[n, one]);
        b.line(Stmt::Set(turn, next));
        let on = b.less(next, three);
        b.choose(on, |_| {}, |b| b.line(Stmt::Break(name)));
    });
    let mut all = b.read(sum);
    let turns = b.read(turn);
    let mixed = |b: &mut Build, all: Value, read: Value| {
        let all = b.make(Op::Xor, Ty::U32, &[all, read]);
        b.make(Op::IntAdd, Ty::U32, &[all, read])
    };
    b.store(out, bytes(own, 0), all);
    // Two at places of the lane's own, each used before the next.
    for (view, step) in [(views[1], one), (views[2], two)] {
        let x = b.make(Op::IntAdd, Ty::U32, &[at[0], step]);
        let x = match other {
            Other::Late if step == two => b.make(Op::Xor, Ty::U32, &[x, first]),
            Other::Counted if step == two => b.make(Op::IntAdd, Ty::U32, &[x, turns]),
            _ => x,
        };
        let x = b.make(Op::And, Ty::U32, &[x, seven]);
        let read = b.load(view, texel(at[1], x), Ty::U32);
        all = mixed(&mut b, all, read);
    }
    // Two behind a condition, at a place made there.
    let part = b.make(Op::And, Ty::U32, &[if other == Other::Asked { first } else { lane }, three]);
    let some = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[part, zero]);
    let more = b.join(one);
    b.choose(
        some,
        |b| {
            let x = b.make(Op::Xor, Ty::U32, &[at[0], seven]);
            let near = b.load(views[3], texel(x, at[1]), Ty::U32);
            if other == Other::DoneThere {
                let odd = b.less(near, three);
                b.choose(odd, |b| b.line(Stmt::Return), |_| {});
            }
            let far = b.load(views[0], texel(x, at[1]), Ty::U32);
            let both = b.make(Op::IntAdd, Ty::U32, &[near, far]);
            b.line(Stmt::Set(more, both));
        },
        |_| {},
    );
    let more = b.read(more);
    all = mixed(&mut b, all, more);
    if other == Other::Done {
        let few = b.less(lane, seven);
        b.choose(few, |b| b.line(Stmt::Return), |_| {});
    }
    // The same texel for all: no lane's own, and a texture all the same.
    let same = b.load(views[4], texel(zero, zero), Ty::U32);
    b.p.values[same.0 as usize].uniform = true;
    all = mixed(&mut b, all, same);
    b.store(out, bytes(own, 256), all);
    b.finish()
}

fn stored(p: &Clean) -> Vec<u32> {
    let mut n = 0u32;
    let mut texture = |k: usize| {
        Texture::new(p.resources[k].shape, [8, 8, 1], 1, 1, false, || {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            n >> 20
        })
    };
    let textures = (0..5).map(|k| (k, texture(k))).collect();
    let mut memory = Memory { buffers: vec![vec![], vec![], vec![], vec![], vec![], vec![0; 2 * LANES]], textures, ..Memory::default() };
    run(p, [1, 1, 1], &mut memory).unwrap();
    memory.buffers.remove(5)
}

fn loads(p: &Clean, b: Body) -> usize {
    p.body(b).iter().filter(|s| matches!(**s, Stmt::Let(v) if matches!(p.def(v).op, Op::Access(_)))).count()
}

#[test]
fn reads_that_start_together_store_what_they_stored() {
    let title = program(Other::Nothing);
    check(&title).unwrap();
    let mut p = title.clone();
    assert!(start(&mut p, FORM));
    check(&p).unwrap();
    assert_eq!(stored(&p), stored(&title));

    // One piece behind a question that is never true, those behind the condition
    // behind it there too, and no read left at its old place.
    let main = p.body(p.main);
    let &Stmt::If { when, then, other } = main.iter().find(|s| matches!(s, Stmt::If { .. })).unwrap() else { unreachable!() };
    assert!(p.body(then).is_empty() && p.def(when).uniform);
    assert_eq!((loads(&p, p.main), loads(&p, other)), (0, 4));
    let &Stmt::If { when, then, other } = p.body(other).last().unwrap() else { panic!("those behind the condition") };
    assert_eq!((loads(&p, then), p.body(other).len()), (2, 0));
    let asked = main.iter().filter(|s| matches!(**s, Stmt::If { when: w, .. } if w == when)).count();
    assert_eq!(asked, 1, "the title's own line has the same condition");
    let mut every = 0;
    each_line(&p, p.main, &mut |s| every += usize::from(matches!(s, Stmt::Let(v) if matches!(p.def(v).op, Op::Access(_)))));
    assert_eq!(every, 6, "as many reads as the title");
}

/// What the piece hangs on is wrong for every group's number, the last one too.
#[test]
fn one_of_two_numbers_in_a_row_is_even() {
    for n in [0, 1, 2, 65_534, 65_535, u32::MAX - 1, u32::MAX] {
        assert_eq!(n.wrapping_mul(n.wrapping_add(1)) & 1, 0u32);
    }
}

#[test]
fn a_read_that_needs_another_or_that_a_lane_may_not_reach_is_in_no_piece() {
    for other in [Other::Late, Other::Asked, Other::Written, Other::Counted, Other::Done, Other::DoneThere] {
        let title = program(other);
        check(&title).unwrap();
        let mut p = title.clone();
        assert!(!start(&mut p, FORM), "{other:?}");
        assert_eq!(p, title);
    }
}

#[test]
fn other_textures_are_another_form() {
    let title = program(Other::Nothing);
    let wrong: [&[Pick]; 4] = [
        &[Pick { every: &[0, 1, 2], behind: &[] }],
        &[Pick { every: &[0, 1, 2, 4], behind: &[&[3]] }],
        &[Pick { every: &[0, 1, 2, 4], behind: &[&[3, 0], &[3, 0]] }],
        &[Pick { every: &[0, 1, 2, 4], behind: &[] }, Pick { every: &[0, 1, 2, 4], behind: &[] }],
    ];
    for picks in wrong {
        let mut p = title.clone();
        assert!(!start(&mut p, picks));
        assert_eq!(p, title);
    }
}

/// Without what is behind the condition: that keeps its place.
#[test]
fn a_condition_is_taken_along_only_where_it_is_named() {
    let title = program(Other::Nothing);
    let mut p = title.clone();
    assert!(start(&mut p, &[Pick { every: &[0, 1, 2, 4], behind: &[] }]));
    check(&p).unwrap();
    assert_eq!(stored(&p), stored(&title));
    let arms: Vec<_> = p.body(p.main).iter().filter_map(|s| if let Stmt::If { then, .. } = *s { Some(loads(&p, then)) } else { None }).collect();
    assert_eq!(arms, [0, 2]);
}

/// What of a pass with waves is another one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Waves {
    Plain,
    /// The texture of the waves is written.
    Written,
    /// The place of the last read hangs on the third, the first of those held.
    Chained,
    /// It hangs on what was made of the third for another use too.
    Shared,
    /// Some lanes are done in their midst.
    Done,
    /// The last is read behind a condition.
    Behind,
}

/// Four reads of one texture, each at a place of its own, used two by two.
fn waves(form: Waves) -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let shape = Shape::Texture2D { array: false, samples: false };
    let class = if form == Waves::Written { Class::Write } else { Class::Read };
    let r = b.resource(class, shape, Bound::Root { slot: 1 });
    b.p.resources[r.0 as usize].channels = 1;
    let view = whole(r);
    let out = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 2 }));
    let at = [0, 1].map(|n| b.input(Input::DispatchThread(n), Ty::U32));
    let lane = b.input(Input::GroupIndex, Ty::U32);
    let [zero, two, three, seven] = [0, 2, 3, 7].map(|k| b.u32(k));
    let own = b.make(Op::ShiftLeft, Ty::U32, &[lane, two]);
    // Used by a read that waits and by one that does not.
    let both = b.make(Op::IntMul, Ty::U32, &[at[0], three]);
    let mut read = vec![];
    for n in 0..4 {
        let step = b.u32(n + 1);
        let x = b.make(Op::IntAdd, Ty::U32, &[if n % 2 == 0 { both } else { at[1] }, step]);
        let x = if n == 3 && form == Waves::Chained { b.make(Op::IntAdd, Ty::U32, &[x, read[2]]) } else { x };
        let x = if n == 3 && form == Waves::Shared {
            let made = b.make(Op::Xor, Ty::U32, &[read[2], three]);
            b.store(out, bytes(own, 0), made);
            b.make(Op::IntAdd, Ty::U32, &[x, made])
        } else {
            x
        };
        let x = b.make(Op::And, Ty::U32, &[x, seven]);
        let texel = Address::Texel([Some(x), Some(at[1]), None, None]);
        if n == 1 && form == Waves::Done {
            let few = b.less(lane, seven);
            b.choose(few, |b| b.line(Stmt::Return), |_| {});
        }
        read.push(if n == 3 && form == Waves::Behind {
            let join = b.join(zero);
            let few = b.less(lane, seven);
            b.choose(
                few,
                |b| {
                    let v = b.load(view, texel, Ty::U32);
                    b.line(Stmt::Set(join, v));
                },
                |_| {},
            );
            b.read(join)
        } else {
            b.load(view, texel, Ty::U32)
        });
    }
    for (n, pair) in read.chunks(2).enumerate() {
        let sum = b.make(Op::IntMul, Ty::U32, &[pair[0], three]);
        let sum = b.make(Op::Xor, Ty::U32, &[sum, pair[1]]);
        b.store(out, bytes(own, 256 * n as u32), sum);
    }
    b.finish()
}

fn waves_stored(p: &Clean) -> Vec<u32> {
    let mut n = 0u32;
    let texture = Texture::new(p.resources[0].shape, [8, 8, 1], 1, 1, false, || {
        n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        n >> 20
    });
    let mut memory = Memory { buffers: vec![vec![], vec![0; 2 * LANES]], textures: [(0, texture)].into(), ..Memory::default() };
    run(p, [1, 1, 1], &mut memory).unwrap();
    memory.buffers.remove(1)
}

#[test]
fn reads_that_start_later_store_what_they_stored() {
    let title = waves(Waves::Plain);
    check(&title).unwrap();
    let mut p = title.clone();
    assert!(hold(&mut p, 0, 4, 2));
    check(&p).unwrap();
    assert_eq!(waves_stored(&p), waves_stored(&title));

    // The last two behind the question with the lines of their places, in front of
    // the first line that needs one: the first two are used there already.
    let main = p.body(p.main);
    let at = main.iter().position(|s| matches!(s, Stmt::If { .. })).unwrap();
    let Stmt::If { then, other, .. } = main[at] else { unreachable!() };
    assert_eq!((loads(&p, p.main), loads(&p, then), loads(&p, other)), (2, 0, 2));
    assert!(p.body(other).len() > 4, "their places are worked out there");
    let stores = main[..at].iter().filter(|s| matches!(**s, Stmt::Do(_))).count();
    assert_eq!(stores, 1);
}

#[test]
fn another_form_of_the_waves_is_left_alone() {
    for form in [Waves::Written, Waves::Shared, Waves::Done, Waves::Behind] {
        let title = waves(form);
        check(&title).unwrap();
        let mut p = title.clone();
        assert!(!hold(&mut p, 0, 4, 2), "{form:?}");
        assert_eq!(p, title);
    }
    let title = waves(Waves::Plain);
    for (on, all) in [(0, 3), (0, 5), (1, 4)] {
        let mut p = title.clone();
        assert!(!hold(&mut p, on, all, 2), "{on} {all}");
        assert_eq!(p, title);
    }
}

/// A place that hangs on a read held with it is worked out behind that read.
#[test]
fn a_read_that_needs_one_held_with_it_follows_it() {
    let title = waves(Waves::Chained);
    check(&title).unwrap();
    let mut p = title.clone();
    assert!(hold(&mut p, 0, 4, 2));
    check(&p).unwrap();
    assert_eq!(waves_stored(&p), waves_stored(&title));
}
