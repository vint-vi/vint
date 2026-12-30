use crate::build::{Build, bytes, whole};
use crate::one_level::{PLACES, at_level_0};
use enginehook_decompiler::{clean::*, improve::improve};

/// Samples each view in `places` places by the quad's level, and one more view
/// beside them, and stores what it gets.
fn sampled(views: [u32; 3], places: usize) -> Clean {
    let mut b = Build::new([64, 1, 1]);
    let to = whole(b.resource(Class::Write, Shape::Bytes, Bound::Root { slot: 63 }));
    let sampler = b.resource(Class::Sampler, Shape::Sampler { compares: false }, Bound::Heap);
    let (zero, four) = (b.u32(0), b.u32(4));
    let sampler = Binding { resource: sampler, index: Some(zero), per_lane: false };
    let how = Sampling { sampler, level: Level::Implicit, against: None, offset: [None; 3], least: None };
    let n = b.input(Input::GroupIndex, Ty::U32);
    let x = b.make(Op::UnsignedToFloat, Ty::F32, &[n]);
    let word = b.make(Op::IntMul, Ty::U32, &[n, four]);
    for (slot, register) in views.into_iter().chain([339]).enumerate() {
        let r = b.resource(Class::Read, Shape::Texture2D { array: false, samples: false }, Bound::Root { slot: slot as u8 });
        b.p.resources[r.0 as usize].register = Some(register);
        for place in 0..places {
            let y = b.f32(place as f32);
            let at = Address::Texel([Some(x), Some(y), None, None]);
            let v = b.access(Some(whole(r)), at, What::Sample { mask: 1, how }, Ty::F32);
            b.line(Stmt::Let(v));
            b.store(to, bytes(word, 256 * (slot * places + place) as u32), v);
        }
    }
    let mut p = b.finish();
    improve(&mut p).unwrap();
    p
}

#[test]
fn a_view_of_one_level_is_read_at_level_0() {
    let mut p = sampled([341, 338, 340], PLACES);
    assert!(at_level_0(&mut p));
    check::check(&p).unwrap();
    let mut seen = 0;
    for a in &p.accesses {
        let (Some(on), Some(how)) = (a.on, a.sampling()) else { continue };
        let other = p.resources[on.resource.0 as usize].register == Some(339);
        assert_eq!(how.level, if other { Level::Implicit } else { Level::Zero });
        seen += 1;
    }
    assert_eq!(seen, 4 * PLACES);
}

#[test]
fn another_program_is_left_alone() {
    for mut p in [sampled([341, 338, 342], PLACES), sampled([341, 338, 340], PLACES - 1), sampled([341, 338, 340], PLACES + 1)] {
        let before = p.clone();
        assert!(!at_level_0(&mut p));
        assert_eq!(p, before);
    }
}
