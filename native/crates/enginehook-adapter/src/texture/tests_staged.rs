//! The CPU-read masks (`super::staged`): rows, facts, statement checks
//! and refusal names.

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, STAGED_SITES, decode, shape_ok, staged_facts};
use super::record::Record;
use super::staged::{CLASS, SHAPE, StagedFacts, args_ok, created_ok};

const ROWS: &str = include_str!("../../sites/texture.toml");

fn facts() -> StagedFacts {
    StagedFacts { create: 0x1_40cc_24a0, pairing: 0x1_45bc_a600, class: 2, bind: 0x100, staged_class: 0, staging: 8 }
}

#[test]
fn the_mask_rows_carry_the_statement() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    let create = Form::StagedReadbackCreate { callee_rva: 0xcc24a0, class: 2, bind: 0x100, staged_class: 0 };
    for (name, rva) in [
        ("mask_create_141ec4860_a", 0x1ec565f),
        ("mask_create_141ec4860_b", 0x1ec56d3),
        ("mask_create_145781010", 0x578108c),
    ] {
        let row = decode(table.entry(name).expect("row")).expect("decodes");
        assert_eq!((row.rva, row.form), (rva, create));
    }
    let pairing = Form::StagedReadbackPairing { callee_rva: 0x5bca600, staging: 8 };
    for (name, rva) in [
        ("mask_pairing_141ec4860_a", 0x1ec5676),
        ("mask_pairing_141ec4860_b", 0x1ec56ea),
        ("mask_pairing_145780c90", 0x5780f8a),
    ] {
        let row = decode(table.entry(name).expect("row")).expect("decodes");
        assert_eq!((row.rva, row.form), (rva, pairing));
    }
    let rows: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    assert_eq!(rows.iter().filter(|r| matches!(r.form, Form::StagedReadbackCreate { .. })).count(), STAGED_SITES);
    assert_eq!(rows.iter().filter(|r| matches!(r.form, Form::StagedReadbackPairing { .. })).count(), STAGED_SITES);
    assert!(shape_ok(&rows).is_ok());
    assert_eq!(staged_facts(0x1_4000_0000, &rows), Some(facts()));
}

#[test]
fn rows_that_disagree_or_are_missing_are_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    let mut rows: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    let at = rows.iter().position(|r| matches!(r.form, Form::StagedReadbackCreate { .. })).unwrap();
    rows[at].form = Form::StagedReadbackCreate { callee_rva: 0xcc24a0, class: 2, bind: 0x100, staged_class: 1 };
    assert!(shape_ok(&rows).is_err(), "every create states the same class");
    rows.remove(at);
    assert!(shape_ok(&rows).is_err(), "every create is required");
    let mut rows: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    let at = rows.iter().position(|r| matches!(r.form, Form::StagedReadbackPairing { .. })).unwrap();
    rows[at].form = Form::StagedReadbackPairing { callee_rva: 0x5bca600, staging: 0x10 };
    assert!(shape_ok(&rows).is_err(), "every pairing names the same staging offset");
    rows.remove(at);
    assert!(shape_ok(&rows).is_err(), "every pairing is required");
}

#[test]
fn a_call_whose_rel32_misses_the_callee_is_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    let mut entry = table.entry("mask_pairing_141ec4860_a").expect("row").clone();
    entry.rva = Some(0x1ec5677);
    assert!(decode(&entry).is_err());
}

#[test]
fn the_create_must_state_class_2_bind_0x100_and_no_request() {
    let f = facts();
    assert!(args_ok(&f, 0, 0xFFFF_FF02, 0x100));
    assert!(!args_ok(&f, 0x1000, 2, 0x100), "a request with content");
    assert!(!args_ok(&f, 0, 0, 0x100), "class 0");
    assert!(!args_ok(&f, 0, 2, 0x128), "another bind");
}

/// A record whose `+0x10` holds `class` in bits 3-4 (`Record::alloc_class`).
fn record_of_class(class: u16) -> Record {
    let mut bytes = vec![0u8; super::record::RECORD_READ_LEN];
    bytes[0x10..0x12].copy_from_slice(&(class << 3).to_le_bytes());
    Record::parse(&bytes).expect("a full record")
}

#[test]
fn the_created_target_took_class_0_and_one_subresource() {
    let f = facts();
    assert!(created_ok(&f, &record_of_class(0), 1, 1));
    assert!(!created_ok(&f, &record_of_class(2), 1, 1), "the engine kept the stated class");
    assert!(!created_ok(&f, &record_of_class(0), 2, 1), "mips");
    assert!(!created_ok(&f, &record_of_class(0), 1, 2), "slices");
}

#[test]
fn the_refusals_are_named() {
    assert_eq!(SHAPE.name(), "texture-staged-readback-shape");
    assert_eq!(CLASS.name(), "texture-staged-readback-class");
}
