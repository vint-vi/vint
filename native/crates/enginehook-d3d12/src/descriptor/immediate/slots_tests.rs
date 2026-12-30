use super::*;

/// A description of its own for each `bias`. The table is process-wide: each
/// test uses descriptions no other test books and checks relations, not
/// absolute slots.
pub(crate) fn sampler(bias: u32) -> ImmediateSampler {
    ImmediateSampler {
        filter: 0,
        address: [1, 2, 3],
        mip_lod_bias: bias as f32 / 256.0,
        max_anisotropy: 1,
        comparison: 4,
        border: 2,
        min_lod: 1.0,
        max_lod: 5.25,
    }
}

#[test]
fn a_description_survives_its_words() {
    let s = ImmediateSampler { filter: 0x55, address: [4, 5, 3], mip_lod_bias: -2.0, max_anisotropy: 8, ..sampler(0) };
    assert_eq!(s.bits(), [0x55, 4, 5, 3, 0xC000_0000, 8, 4, 2, 0x3F80_0000, 0x40A8_0000]);
    assert_eq!(ImmediateSampler::from_bits(s.bits()), s);
}

#[test]
fn equal_descriptions_share_one_slot() {
    let a = slot(&sampler(0x101)).unwrap();
    let b = slot(&sampler(0x102)).unwrap();
    assert_ne!(a, b);
    assert_eq!(slot(&sampler(0x101)).unwrap(), a);
    // Another test may drain concurrently: only check what is answered.
    assert!(take_pending().iter().all(|&(n, _)| n < IMMEDIATE_SAMPLER_SLOTS));
}

#[test]
fn a_slot_does_not_depend_on_the_order_of_booking() {
    let keys: Vec<_> = (0x301..0x309).map(|bias| sampler(bias).bits()).collect();
    let slots = |order: &[Bits]| {
        let mut table = Table::default();
        let mut slots: Vec<_> = order.iter().map(|&k| (k, table.book(k).unwrap())).collect();
        slots.sort_unstable();
        slots
    };
    let forward = slots(&keys);
    assert_eq!(forward, slots(&keys.iter().rev().copied().collect::<Vec<_>>()));
}

/// Hundreds of descriptions, so that many homes meet.
#[test]
fn an_arranged_table_is_the_same_from_any_order() {
    let all: Vec<Bits> = (0..600).map(|bias| sampler(bias).bits()).collect();
    let table = arranged(all.iter().copied()).unwrap();
    assert!(table.iter().filter(|(slot, bits)| *slot != home(bits)).count() > 50, "homes meet");
    let mut order = all.clone();
    for turn in 1..20 {
        // Another order each turn, some of them asked for again.
        order.sort_by_key(|bits| xxhash_rust::xxh3::xxh3_64_with_seed(&bits[4].to_le_bytes(), turn));
        assert_eq!(arranged(order.iter().chain(&all[..turn as usize]).copied()).unwrap(), table);
    }
    // Booked ahead, it answers every program with its slots, whoever comes first.
    let mut ahead = Table::default();
    assert!(table.iter().all(|&(slot, bits)| ahead.claim(slot, bits)));
    for &(slot, bits) in table.iter().rev() {
        assert_eq!(ahead.book(bits), Ok(slot));
    }
    // One more moves few.
    let more = arranged(all.iter().copied().chain([sampler(900).bits()])).unwrap();
    let moved = table.iter().filter(|row| !more.contains(row)).count();
    assert!(more.len() == 601 && moved < 60, "{moved} moved");
    assert_eq!(arranged([]), Ok(vec![]));
}

#[test]
fn descriptions_whose_homes_do_not_meet_are_at_home() {
    let bits = [[0, 4, 4, 4, 0, 1, 1, 0, 0, 0x4140_0000], [21, 3, 1, 1, 0, 1, 1, 0, 0, 0x4140_0000]];
    assert_eq!(arranged(bits), Ok(vec![(119, bits[0]), (120, bits[1])]));
}

/// The DXIL of every stored stage holds slots this rule gave.
#[test]
fn the_home_of_a_description_stays() {
    let at = |bits: Bits| Table::default().book(bits).unwrap();
    assert_eq!(at([0, 4, 4, 4, 0, 1, 1, 0, 0, 0x4140_0000]), 119);
    assert_eq!(at([21, 3, 1, 1, 0, 1, 1, 0, 0, 0x4140_0000]), 120);
}

#[test]
fn claim_refuses_a_slot_holding_another_description() {
    let a = slot(&sampler(0x201)).unwrap();
    let claim = |slot, bias| super::claim(slot, sampler(bias).bits());
    assert!(claim(a, 0x201));
    assert!(!claim(a, 0x202));
    assert!(!claim(IMMEDIATE_SAMPLER_SLOTS, 0x203));
    // A free slot is booked by the claim and later answers the same.
    let free = (0..IMMEDIATE_SAMPLER_SLOTS).rev().find(|&n| claim(n, 0x204)).unwrap();
    assert!(claim(free, 0x204));
    assert!(!claim(free, 0x205));
}

#[test]
fn a_full_range_is_refused_by_name() {
    let mut table = Table::default();
    for bias in 0..IMMEDIATE_SAMPLER_SLOTS {
        table.book(sampler(bias).bits()).unwrap();
    }
    assert_eq!(table.book(sampler(IMMEDIATE_SAMPLER_SLOTS).bits()), Err(IMMEDIATE_SAMPLERS_FULL));
}
