//! A march by hand: turns that read a density at a place of their number and,
//! where there is some, two more texels at that place.

use crate::build::{Build, bytes, whole};
use crate::run::{Memory, Texture, run};
use crate::sun_march::{AHEAD, together};
use enginehook_decompiler::clean::check::check;
use enginehook_decompiler::clean::*;

/// What of the form is another one.
#[derive(Clone, Copy, PartialEq)]
enum Other {
    Nothing,
    /// The place of the two hangs on the density read.
    Late,
    /// The place hangs on what the turns add up.
    Carried,
    /// The texture is written.
    Written,
}

/// `turns` turns for each lane, fewer where the sum passes `end`.
fn program(other: Other, turns: u32, end: u32) -> Clean {
    let mut b = Build::new([8, 8, 1]);
    let shape = Shape::Texture2D { array: false, samples: false };
    let views = [(if other == Other::Written { Class::Write } else { Class::Read }, 1), (Class::Read, 2)].map(|(class, slot)| {
        let r = b.resource(class, shape, Bound::Root { slot });
        b.p.resources[r.0 as usize].channels = 1;
        whole(r)
    });
    let out = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 3 }));
    let at = [0, 1].map(|n| b.input(Input::DispatchThread(n), Ty::U32));
    let lane = b.input(Input::GroupIndex, Ty::U32);
    let [zero, one, two, three, seven, most, end] = [0, 1, 2, 3, 7, turns, end].map(|k| b.u32(k));
    let own = b.make(Op::ShiftLeft, Ty::U32, &[lane, two]);
    let texel = |x: Value, y: Value| Address::Texel([Some(x), Some(y), None, None]);
    let turn = b.join(zero);
    let sum = b.join(zero);
    b.turns(|b, name| {
        let n = b.read(turn);
        let so_far = b.read(sum);
        let x = b.make(Op::IntAdd, Ty::U32, &[at[0], n]);
        let x = if other == Other::Carried { b.make(Op::IntAdd, Ty::U32, &[x, so_far]) } else { x };
        let x = b.make(Op::And, Ty::U32, &[x, seven]);
        // Not every lane reads in every turn.
        let part = b.make(Op::IntAdd, Ty::U32, &[lane, n]);
        let part = b.make(Op::And, Ty::U32, &[part, three]);
        let inside = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[part, zero]);
        let more = b.join(zero);
        b.choose(
            inside,
            |b| {
                let density = b.load(views[0], texel(x, at[1]), Ty::U32);
                let some = b.make(Op::And, Ty::U32, &[density, one]);
                let some = b.make(Op::Compare(Compare::IntNe), Ty::BOOL, &[some, zero]);
                let noise = b.join(zero);
                b.choose(
                    some,
                    |b| {
                        let y = if other == Other::Late { b.make(Op::And, Ty::U32, &[density, seven]) } else { at[1] };
                        let first = b.load(views[1], texel(x, y), Ty::U32);
                        let second = b.load(views[1], texel(y, x), Ty::U32);
                        let both = b.make(Op::Xor, Ty::U32, &[first, second]);
                        b.line(Stmt::Set(noise, both));
                    },
                    |_| {},
                );
                let noise = b.read(noise);
                let all = b.make(Op::IntAdd, Ty::U32, &[density, noise]);
                b.line(Stmt::Set(more, all));
            },
            |_| {},
        );
        let more = b.read(more);
        let total = b.make(Op::IntAdd, Ty::U32, &[so_far, more]);
        let next = b.make(Op::IntAdd, Ty::U32, &[n, one]);
        b.line(Stmt::Set(sum, total));
        b.line(Stmt::Set(turn, next));
        let again = b.less(next, most);
        let light = b.less(total, end);
        let again = b.make(Op::BoolAnd, Ty::BOOL, &[again, light]);
        b.choose(again, |_| {}, |b| b.line(Stmt::Break(name)));
    });
    let total = b.read(sum);
    b.store(out, bytes(own, 0), total);
    b.finish()
}

fn stored(p: &Clean) -> Vec<u32> {
    let mut n = 0u32;
    let mut texture = || {
        Texture::new(p.resources[0].shape, [8, 8, 1], 1, 1, false, || {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            n >> 20
        })
    };
    let textures = vec![(0, texture()), (1, texture())];
    let mut memory = Memory { buffers: vec![vec![], vec![], vec![7; 64]], textures, ..Memory::default() };
    run(p, [1, 1, 1], &mut memory).unwrap();
    memory.buffers.remove(2)
}

#[test]
fn the_turns_in_front_store_what_the_march_stored() {
    // More turns than are read in front, as many, fewer, and a sum that ends the march early.
    for (turns, end) in [(AHEAD + 3, u32::MAX), (AHEAD, u32::MAX), (2, u32::MAX), (AHEAD + 3, 3000)] {
        let title = program(Other::Nothing, turns, end);
        let mut p = title.clone();
        assert!(together(&mut p));
        check(&p).unwrap();
        let left = stored(&title);
        assert_eq!(stored(&p), left, "{turns} turns");
        assert!(left.iter().all(|&word| word != 7));
    }
}

#[test]
fn the_reads_in_front_are_three_for_each_turn() {
    let title = program(Other::Nothing, 8, u32::MAX);
    let mut p = title.clone();
    assert!(together(&mut p));
    let reads = |p: &Clean, b: Body| p.body(b).iter().filter(|s| matches!(**s, Stmt::Let(v) if matches!(p.def(v).op, Op::Access(_)))).count();
    assert_eq!(reads(&p, p.main) - reads(&title, title.main), 3 * AHEAD as usize);
}

#[test]
fn another_form_is_left_alone() {
    for other in [Other::Late, Other::Carried, Other::Written] {
        let title = program(other, 8, u32::MAX);
        let mut p = title.clone();
        assert!(!together(&mut p));
        assert_eq!(p, title);
    }
}

/// The row waits to be asked for by its name.
#[test]
fn the_row_runs_where_it_is_asked_for_and_nowhere_else() {
    let title = program(Other::Nothing, 8, u32::MAX);
    let mut with = title.clone();
    assert!(together(&mut with));
    let sixteen: Vec<_> = crate::programs().filter(|(row, _)| *row == "sun-march").map(|(_, digest)| digest).collect();
    assert_eq!(sixteen.len(), 16);
    for digest in sixteen {
        let container = [b"DXBC".as_slice(), &digest].concat();
        let made = |asked: crate::Asked<'_>| {
            let mut p = title.clone();
            (crate::tune(&container, &mut p, asked).unwrap().done, p)
        };
        for off in [made(&|_| None), made(&|name| (name == "sun-march").then_some(false))] {
            assert_eq!(off, (vec![], title.clone()));
        }
        assert_eq!(made(&|name| (name == "sun-march").then_some(true)), (vec!["sun-march"], with.clone()));
    }
}
