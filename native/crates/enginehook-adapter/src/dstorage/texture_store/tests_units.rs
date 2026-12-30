//! The cache unit: spans per finer mip and coarsest group, the unit's facts and its key
//! (pure).

use crate::dstorage::textures::stream::tests::{BC1_1024, BC7_TALL, CUBE_BC7_128, XG_ARRAY, cube_record};
use crate::dstorage::textures::stream::{LayoutRecord, StreamPlan, plan, texture};
use crate::dstorage::texture_store::ttpf::layout_record;
use super::*;

fn shape(pair: (u64, u64)) -> (LayoutRecord, StreamTexture) {
    let r = LayoutRecord::from_bytes(&layout_record(pair.0, pair.1).unwrap());
    let t = texture(&r).unwrap();
    (r, t)
}

#[test]
fn the_coarsest_streams_mips_are_one_unit_and_every_finer_mip_its_own() {
    for pair in [BC1_1024, BC7_TALL, XG_ARRAY] {
        let (r, t) = shape(pair);
        let mips = t.desc.mips;
        let coarsest = coarsest_mip(&r).unwrap();
        let all = spans(&t, 0, 0, mips - 1, coarsest).unwrap();
        let layout = chain_layout(&t, 0).unwrap();
        let group = layout.first_tail_mip.min(coarsest);
        let slices = layout.host_slices();
        assert_eq!(all.len() as u32, slices * (group + 1), "{pair:x?}");
        // Every subresource once; per slice the units' bytes follow each other.
        assert_eq!(all.iter().map(|s| s.count).sum::<u32>(), slices * mips);
        for (slice, units) in all.chunks((group + 1) as usize).enumerate() {
            let base = slice as u64 * layout.slice_size;
            assert_eq!((units[group as usize].first % mips, units[group as usize].lo), (group, base));
            assert_eq!(units[0].hi, base + layout.slice_size);
            assert!(units.windows(2).all(|u| u[1].hi == u[0].lo && u[0].lo < u[0].hi), "{units:x?}");
        }
        // The first residency's only stream is the group alone, one unit per
        // slice and one submit each; a deeper upgrade is the other units.
        let n = r.streams();
        for (tag, state) in [(0, 1), (1, n)] {
            let StreamPlan::Read { read, .. } = plan(&r, &t, tag, state).unwrap() else { panic!("a read") };
            let some = spans(&t, read.top, read.first_mip, read.last_mip, coarsest).unwrap();
            assert!(some.iter().all(|u| all.contains(u)));
            if tag == 0 {
                assert_eq!(some.len() as u32, slices, "{pair:x?}");
            }
        }
    }
}

#[test]
fn a_cube_streams_group_starts_at_the_same_mip_of_its_own_image() {
    let r = cube_record(CUBE_BC7_128);
    let t = texture(&r).unwrap();
    let coarsest = coarsest_mip(&r).unwrap();
    for state in 1..=r.streams() {
        let StreamPlan::Read { read, .. } = plan(&r, &t, 0, state).unwrap() else { panic!("a read") };
        let units = spans(&t, read.top, read.first_mip, read.last_mip, coarsest).unwrap();
        let size = chain_layout(&t, read.top).unwrap().size;
        assert_eq!(units.iter().map(|u| u.count).sum::<u32>(), 6 * (t.desc.mips - read.top));
        assert!(units.iter().all(|u| u.lo < u.hi && u.hi <= size));
    }
}

#[test]
fn a_partial_group_or_a_range_outside_the_chain_is_refused() {
    let (r, t) = shape(BC1_1024);
    let mips = t.desc.mips;
    let group = coarsest_mip(&r).unwrap();
    assert!(group > 0 && group < chain_layout(&t, 0).unwrap().first_tail_mip, "the case has a full mip in its group");
    assert_eq!(spans(&t, 0, 0, group, group), Err(PARTIAL_MIP), "the group's first mip alone");
    assert_eq!(spans(&t, 0, group + 1, mips - 1, group), Err(PARTIAL_MIP), "the group from inside");
    assert_eq!(spans(&t, 1, 0, mips - 1, group), Err(PARTIAL_MIP), "above the image's top");
    assert_eq!(spans(&t, 0, 0, mips, group), Err(PARTIAL_MIP));
    // A stream table that splits the tail cannot split its unit.
    let tail = chain_layout(&t, 0).unwrap().first_tail_mip;
    assert_eq!(spans(&t, 0, 0, mips - 1, mips - 1).unwrap().last().map(|u| (u.first, u.count)), Some((tail, mips - tail)));
}

#[test]
fn a_unit_lies_in_one_submit_and_names_its_codecs() {
    let span = Span { first: 3, count: 1, lo: 0x1000, hi: 0x3000 };
    let submits = [SubmitAt { logical: 0x50_0000, dest: 0, size: 0x2000 }, SubmitAt { logical: 0x90_0000, dest: 0x2000, size: 0x2000 }];
    assert_eq!(unit_id(&span, 0, 7, &submits, &[]), None, "across two submits");
    let inside = Span { lo: 0x2800, hi: 0x3800, ..span };
    let requests = [
        RequestAt { staging: 0x2000, size: 0x1000, codec: 1 },
        RequestAt { staging: 0x3000, size: 0x1000, codec: 0x21 },
        RequestAt { staging: 0x4000, size: 0x1000, codec: 0 },
    ];
    let id = unit_id(&inside, 2, 7, &submits, &requests).unwrap();
    assert_eq!(id, UnitId { first: 3, count: 1, top: 2, archive: 7, logical: 0x90_0800, size: 0x1000, codecs: (1 << 1) | (1 << 0x21) });
}

#[test]
fn the_key_follows_every_fact_of_the_unit() {
    let (r, _) = shape(BC1_1024);
    let facts = Facts::of_desc(&r.desc).unwrap();
    let id = UnitId { first: 2, count: 1, top: 0, archive: 9, logical: 0x40_0000, size: 0x8000, codecs: 2 };
    let k = unit_key(&r.desc, &facts, &id);
    assert_eq!(k, unit_key(&r.desc, &facts, &id), "stable");
    let mut other = r.desc;
    other[7] ^= 1;
    assert_ne!(k, unit_key(&other, &facts, &id), "descriptor");
    let mut f = facts;
    f.format ^= 1;
    assert_ne!(k, unit_key(&r.desc, &f, &id), "plan facts");
    for changed in [
        UnitId { first: 3, ..id },
        UnitId { count: 2, ..id },
        UnitId { top: 1, ..id },
        UnitId { archive: 8, ..id },
        UnitId { logical: 0x41_0000, ..id },
        UnitId { size: 0x4000, ..id },
        UnitId { codecs: 1, ..id },
    ] {
        assert_ne!(k, unit_key(&r.desc, &facts, &changed), "{changed:?}");
    }
}
