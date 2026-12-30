//! The rows of the walk (decode, shape, refusals).

use enginehook_seam::sitetable::SiteTable;

use enginehook_rt_gather::entry::Unported;

use super::install::{decode, hook, shape, Form, Mode, Row};
use super::*;

const ROWS: &str = include_str!("../../sites/rt-gather.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn rows(table: &SiteTable) -> Vec<Row<'_>> {
    table.sites.iter().map(|s| decode(s).unwrap()).collect()
}

#[test]
fn the_rows_decode_and_have_their_shape() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows = rows(&table);
    assert_eq!(shape(&rows), Ok(()));
    let of = |form| rows.iter().find(|r| r.form == form).unwrap();
    assert_eq!(of(Form::Walk).target_rva, 0x326_1FD0);
    assert_eq!(of(Form::Geometry).target_rva, 0x29_1A00);
    assert_eq!(of(Form::Instance).target_rva, 0x4E9_3BD0);
    let places = of(Form::Walk).places.unwrap();
    assert_eq!((places.slot_matrix, places.slot_bounds, places.slot_centre), (0xA0, 0xB0, 0xC0));
    let moved = places.at(0x1000);
    assert_eq!((moved.tan, moved.slot_shape), (places.tan + 0x1000, places.slot_shape));
    assert!(of(Form::Geometry).places.is_none());
    assert_eq!(of(Form::Spot).target_rva, of(Form::Instance).target_rva);
    assert_eq!(of(Form::Strand).target_rva, of(Form::Instance).target_rva);
    assert_eq!((places.slot_fade, places.slot_fade_first, places.thread_kind_at), (0x178, 0x180, 0x12D8));
    assert_eq!((places.fade_shared, places.fade_shared_first, places.fade_own, places.fade_own_first), (0x4E6_5350, 0x4E6_56E0, 0x557_9B90, 0x4ED_F480));
    let fades = moved.fades();
    assert_eq!((fades.copies, fades.step, fades.pick, fades.one), (0xA15_F080, 0x615_ACE0, 0x617_3270, places.one as u64 + 0x1000));
    assert_eq!((fades.slot, fades.slot_first), (0x178, 0x180));
    assert_eq!(rows.iter().filter(|r| r.form == Form::Scene).count(), 1);
    assert_eq!(rows.iter().filter(|r| matches!(r.form, Form::Given(_))).count(), ARMS.len());
    let composite = rows.iter().find(|r| r.form == Form::Given(1)).unwrap();
    assert_eq!((composite.rva, composite.target_rva, ARMS[1].0), (0x326_2985, 0x6A_8870, Unported::Composite));
    assert_eq!(rows.iter().filter(|r| matches!(r.form, Form::Body(_))).count(), 2);
    assert_eq!((places.body_frame, places.strand_count), (0x261_DF20, 0x840_647C));
    let near = |site| of(Form::Near(site));
    assert_eq!((near(0).rva, near(1).rva, near(0).target_rva, near(1).target_rva), (0x326_306E, 0x326_4DDF, 0x326_9CD0, 0x326_9CD0));
    assert_eq!((of(Form::Tail).rva, of(Form::Tail).target_rva, places.build_word), (0x326_5FE5, 0x326_BE60, 0x840_D918));
    assert_eq!((of(Form::Tagged).rva, of(Form::Tagged).target_rva), (0x326_37B9, 0x6A_8720));
    assert_eq!((places.body_geometry, places.marked_list, places.marked_rows, places.mark_scale), (0x840_DBC0, 0x840_63E8, 0x840_D890, 0x615_B98C));
    // The title's functions our commit calls.
    assert_eq!((places.build_record, places.entity_record, places.tag_row, places.pool_room), (0x4EE_0570, 0x509_4FA0, 0x531_0DD0, 0x4EE_01B0));
    assert_eq!((places.touch, places.touch_second, places.height_place, places.kind_record), (0x4E8_9F90, 0x4E2_F880, 0x4E9_4180, 0x6A_87C0));
    assert_eq!((places.body_geometry_own_fn, places.body_geometry_fn, places.curve, places.mark, places.grow_marked_rows), (0x326_B1E0, 0x552_D4C0, 0x4DA_CF70, 0x261_EE30, 0x5D4_2850));
    assert_eq!((places.part_near, places.part_far, places.slot_part_drawn, places.slot_part_type), (0x4E5_1EE0, 0x4E5_1ED0, 0x60, 0x68));
    // The globals the commit writes through.
    assert_eq!((places.head_owner, places.head_words, places.head_list, places.head_base), (0x856_26B0, 0x616_DE60, 0x840_6390, 0xA94_3AA0));
    assert_eq!((places.build_records, places.cleared_word, places.heights_halves), (0x840_63D8, 0x840_DB58, 0x840_6460));
    assert_eq!((places.kept_heap, places.kept_heap_begin_at), (0x840_63E0, 0x20));
    assert_eq!((places.geometry_tables, places.geometry_current), (0x840_D850, 0x840_D8A8));
}

#[test]
fn a_missing_a_doubled_and_a_changed_row_are_refused() {
    let table = table();
    let all = rows(&table);
    for skip in 0..all.len() {
        let mut rest = all.clone();
        let row = rest.remove(skip);
        assert!(shape(&rest).is_err(), "row {skip} missing");
        rest.extend([row, row]);
        assert!(shape(&rest).is_err(), "row {skip} twice");
    }
    for at in 0..table.sites.len() {
        let mut changed = table.clone();
        let last = changed.sites[at].bytes.len() - 1;
        changed.sites[at].bytes[last] ^= 1;
        assert!(decode(&changed.sites[at]).is_err(), "row {at}: bytes that call elsewhere");
    }
    let mut far = table.clone();
    let other = far.sites.iter_mut().find(|s| s.name.starts_with("body_strand")).unwrap();
    other.fields.insert("site".into(), enginehook_seam::sitetable::Field::Int(2));
    assert!(far.sites.iter().any(|s| decode(s).is_err()), "a site past the last");
    let mut short = table.clone();
    let walk = short.sites.iter_mut().find(|s| s.name.starts_with("walk")).unwrap();
    walk.fields.remove("heights_rva");
    assert!(short.sites.iter().any(|s| decode(s).is_err()), "a walk row without one of its places");
}

#[test]
fn the_functions_of_the_arms_are_kept_in_the_arms_own_order() {
    assert!(ARMS.iter().enumerate().all(|(at, (arm, _))| *arm as usize == at));
}

#[test]
fn our_walk_takes_the_walks_call_and_leaves_every_other_to_the_title() {
    let table = table();
    for row in rows(&table) {
        assert_eq!(hook(Mode::Ours, row.form).is_some(), row.form == Form::Walk, "{:?}", row.form);
        #[cfg(feature = "telemetry")]
        {
            assert_eq!([Mode::Title, Mode::Turns].map(|mode| hook(mode, row.form).is_some()), [row.form == Form::Walk; 2]);
            assert!(hook(Mode::Beside, row.form).is_some(), "checked call by call: {:?}", row.form);
        }
    }
}
