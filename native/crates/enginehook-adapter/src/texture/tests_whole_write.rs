//! The whole-write statement of the tiled lighting's depth
//! ([`super::whole_write`]): the plan it gives, its refusals and its row.

use enginehook_contract::plan::UavCompanion;
use enginehook_seam::sitetable::SiteTable;

use super::decode::decode;
use super::record::Record;
use super::whole_write::{CALLEE, Statement, state, take, under_statement};
use super::{WHOLE_WRITE_NESTED, WHOLE_WRITE_NO_CREATE, WHOLE_WRITE_SHAPE};

/// The one record shape both D32S8 depths have.
fn record(format: u8) -> Record {
    Record { format, bind: 0x1c8, mips: 1, width: 2560, height: 1440, ..super::tests::rec() }
}

#[test]
fn the_record_alone_keeps_the_depth_and_the_statement_makes_it_overwritten() {
    let mut plan = decode(&record(20), None).unwrap().plan;
    assert_eq!(plan.flags.uav_companion, UavCompanion::Depth);
    assert!(plan.flags.uav_companion.loads(), "the mirror's depth keeps what its pass does not write");
    let kept = plan;
    state(&mut plan, Statement::Overwritten).unwrap();
    assert_eq!(plan.flags.uav_companion, UavCompanion::DepthOverwritten);
    assert!(!plan.flags.uav_companion.loads());
    // Nothing else of the target changes.
    let (a, b) = (kept.flags.uav_companion, plan.flags.uav_companion);
    assert_eq!((a.target_format(), a.companion_format()), (b.target_format(), b.companion_format()));
    plan.flags.uav_companion = UavCompanion::Depth;
    assert_eq!(plan, kept);
}

#[test]
fn another_shape_under_the_statement_is_refused_and_untouched() {
    let mut plan = decode(&record(40), None).unwrap().plan;
    let before = plan;
    assert_eq!(state(&mut plan, Statement::Overwritten), Err(WHOLE_WRITE_SHAPE));
    assert_eq!(plan, before);
}

#[test]
fn the_statement_is_taken_by_exactly_one_create() {
    assert_eq!(take(), None, "no statement outside the call");
    assert_eq!(under_statement(Statement::Overwritten, || (take(), take())), Ok((Some(Statement::Overwritten), None)));
    assert_eq!(under_statement(Statement::Overwritten, || ()), Err(WHOLE_WRITE_NO_CREATE));
    let nested = under_statement(Statement::Overwritten, || (take(), under_statement(Statement::Overwritten, || ())));
    assert_eq!(nested, Ok((Some(Statement::Overwritten), Err(WHOLE_WRITE_NESTED))));
    assert_eq!(take(), None, "disarmed after the call");
}

/// The class target's statement changes the kind and nothing else, and each
/// statement refuses the other's target.
#[test]
fn the_class_targets_companions_hold_the_content() {
    let mut plan = decode(&record(118), None).unwrap().plan;
    let kept = plan;
    assert!(plan.flags.uav_companion.loads() && !plan.flags.uav_companion.held());
    assert_eq!(state(&mut plan, Statement::Overwritten), Err(WHOLE_WRITE_SHAPE));
    assert_eq!(plan, kept);
    state(&mut plan, Statement::Held).unwrap();
    let (a, b) = (kept.flags.uav_companion, plan.flags.uav_companion);
    assert_eq!(b, UavCompanion::DepthStencilHeld);
    assert!(b.held() && !b.loads() && b.stencil());
    assert_eq!((a.target_format(), a.companion_format(), a.depth_view()), (b.target_format(), b.companion_format(), b.depth_view()));
    plan.flags.uav_companion = a;
    assert_eq!(plan, kept);
    let mut mirror = decode(&record(20), None).unwrap().plan;
    assert_eq!(state(&mut mirror, Statement::Held), Err(WHOLE_WRITE_SHAPE));
}

/// The output-size depth with an upscaler (a UAV) and at native resolution
/// (none, bind 0x148): the first is overwritten, the second is left as decoded.
#[test]
fn the_output_size_depth_is_overwritten_when_it_has_a_uav() {
    let mut plan = decode(&record(40), None).unwrap().plan;
    let kept = plan;
    assert!(plan.flags.uav_companion.loads(), "the record alone keeps the content");
    state(&mut plan, Statement::Output).unwrap();
    let (a, b) = (kept.flags.uav_companion, plan.flags.uav_companion);
    assert_eq!(b, UavCompanion::Depth32Overwritten);
    assert!(b.any() && !b.loads() && !b.held() && !b.stencil() && !b.copied());
    assert_eq!((a.target_format(), a.companion_format(), a.depth_view()), (b.target_format(), b.companion_format(), b.depth_view()));
    plan.flags.uav_companion = a;
    assert_eq!(plan, kept);

    let mut native = decode(&Record { bind: 0x148, ..record(40) }, None).unwrap().plan;
    let kept = native;
    assert_eq!(native.flags.uav_companion, UavCompanion::None);
    state(&mut native, Statement::Output).unwrap();
    assert_eq!(native, kept);
}

/// The output-size statement refuses the other depths, with and without a UAV,
/// and the others refuse the output-size depth.
#[test]
fn the_output_size_statement_is_for_its_own_target_alone() {
    for (format, bind) in [(20, 0x1c8), (118, 0xc8), (20, 0x148)] {
        let mut plan = decode(&Record { bind, ..record(format) }, None).unwrap().plan;
        let before = plan;
        assert_eq!(state(&mut plan, Statement::Output), Err(WHOLE_WRITE_SHAPE), "{format} {bind:#x}");
        assert_eq!(plan, before);
    }
    for bind in [0x1c8, 0x148] {
        for statement in [Statement::Overwritten, Statement::Held] {
            let mut plan = decode(&Record { bind, ..record(40) }, None).unwrap().plan;
            assert_eq!(state(&mut plan, statement), Err(WHOLE_WRITE_SHAPE), "{statement:?} {bind:#x}");
        }
    }
}

#[test]
fn one_row_states_it_at_the_output_size_depths_create() {
    let table = SiteTable::parse(include_str!("../../sites/texture.toml")).unwrap();
    let rows: Vec<_> = table.sites.iter().filter(|e| e.fields.get("form").and_then(|f| f.as_str()) == Some("output-depth-call")).collect();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].rva, rows[0].bytes.as_slice()), (Some(0x1df_9a8a), &[0xe8, 0x11, 0xc8, 0xf9, 0xff][..]));
    assert_eq!(rows[0].fields["callee"].as_int(), Some(CALLEE as i64));
    assert_eq!(0x1df_9a8a + 5 + i64::from(i32::from_le_bytes([0x11, 0xc8, 0xf9, 0xff])), CALLEE as i64);
}

#[test]
fn one_row_states_held_at_the_class_targets_create() {
    let table = SiteTable::parse(include_str!("../../sites/texture.toml")).unwrap();
    let rows: Vec<_> = table.sites.iter().filter(|e| e.fields.get("form").and_then(|f| f.as_str()) == Some("held-call")).collect();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].rva, rows[0].bytes.as_slice()), (Some(0xcd_17b7), &[0xe8, 0xe4, 0x4a, 0x0c, 0x01][..]));
    assert_eq!(rows[0].fields["callee"].as_int(), Some(CALLEE as i64));
}

/// Only the tiled lighting's call states it; the mirror's has no row.
#[test]
fn one_row_states_it_at_the_tiled_lightings_create() {
    let table = SiteTable::parse(include_str!("../../sites/texture.toml")).unwrap();
    let form = |e: &enginehook_seam::sitetable::SiteEntry| e.fields.get("form").and_then(|f| f.as_str()) == Some("whole-write-call");
    let rows: Vec<_> = table.sites.iter().filter(|e| form(e)).collect();
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].rva, rows[0].bytes.as_slice()), (Some(0x1ed_b9a9), &[0xe8, 0xf2, 0xa8, 0xeb, 0xff][..]));
    assert_eq!(rows[0].fields["callee"].as_int(), Some(CALLEE as i64));
    assert_eq!(0x1ed_b9a9 + 5 + i64::from(i32::from_le_bytes([0xf2, 0xa8, 0xeb, 0xff])), CALLEE as i64);
}
