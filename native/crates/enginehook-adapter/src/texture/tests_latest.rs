//! The exposure readback pairs (`super::latest`): rows, statement and shape
//! checks, the targets' stride and the refusal names.

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, LATEST_SITES, decode, latest_facts, shape_ok};
use super::latest::{self, CreateFacts, args_ok, target_stride, texture_ok};

const ROWS: &str = include_str!("../../sites/texture.toml");

#[test]
fn the_two_exposure_creates_carry_the_statement() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    let want = Form::LatestReadbackCreate { callee_rva: 0xcc24a0, class: 2, bind: 0x100 };
    for (name, rva) in [("exposure_create_145cd57b0_a", 0x5cd5864), ("exposure_create_145cd57b0_b", 0x5cd58c9)] {
        let row = decode(table.entry(name).expect("row")).expect("decodes");
        assert_eq!(row.rva, rva);
        assert_eq!(row.form, want);
    }
    let rows: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    assert_eq!(rows.iter().filter(|r| matches!(r.form, Form::LatestReadbackCreate { .. })).count(), LATEST_SITES);
    assert!(shape_ok(&rows).is_ok());
    assert_eq!(latest_facts(0x1_4000_0000, &rows), Some(CreateFacts { callee: 0x1_40cc_24a0, class: 2, bind: 0x100 }));
}

#[test]
fn a_row_with_another_statement_is_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    let mut rows: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    let at = rows.iter().position(|r| matches!(r.form, Form::LatestReadbackCreate { .. })).unwrap();
    rows[at].form = Form::LatestReadbackCreate { callee_rva: 0xcc24a0, class: 2, bind: 0x200 };
    assert!(shape_ok(&rows).is_err(), "both rows state the same class and bind");
    rows.remove(at);
    assert!(shape_ok(&rows).is_err(), "both rows are required");
}

#[test]
fn the_create_must_be_the_stated_shape() {
    assert!(args_ok((2, 0x100), 0xFFFF_FF02, 0x100));
    assert!(!args_ok((2, 0x100), 1, 0x100), "class 1");
    assert!(!args_ok((2, 0x100), 2, 0x128), "another bind");
    assert!(texture_ok(1, 1, 1, 1));
    assert!(!texture_ok(2, 1, 1, 1));
    assert!(!texture_ok(1, 1, 1, 2));
    assert!(!texture_ok(1, 1, 6, 1));
}

#[test]
fn the_targets_are_placement_aligned() {
    assert_eq!(target_stride(256, 1), Some(512));
    assert_eq!(target_stride(512, 1), Some(512));
    assert_eq!(target_stride(768, 2), Some(1536));
    assert_eq!(target_stride(u32::MAX, u32::MAX), None);
}

#[test]
fn the_refusals_are_named() {
    assert_eq!(latest::SHAPE.name(), "texture-latest-readback-shape");
    assert_eq!(latest::NO_INITIAL.name(), "texture-latest-readback-initial-missing");
    assert_eq!(latest::LOCK_WRITE.name(), "texture-latest-readback-lock-write");
    assert_eq!(latest::SUBRESOURCE.name(), "texture-latest-readback-subresource");
    assert_eq!(latest::CLOCK.name(), "texture-latest-readback-clock");
    assert_eq!(enginehook_d3d12::texture::readback::LATEST_NOT_READY.name(), "texture-readback-latest-not-ready");
}

#[test]
fn the_pairs_entry_carries_the_pair_facts() {
    use super::latest::PairFacts;
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    let row = decode(table.entry("exposure_pairs_145bca590").expect("row")).expect("decodes");
    assert_eq!(row.rva, 0x5bca590);
    assert_eq!(row.bytes, [0x41, 0x56, 0x56, 0x57, 0x53]);
    assert_eq!(row.form, Form::LatestReadbackPairs { facts: PairFacts { first: 0xc8, stride: 0x20, pairs: 4, staging: 8 } });
}

#[test]
fn every_pair_staging_must_be_latest() {
    use super::latest::{STAGING_MISSING, stagings_ok};
    assert_eq!(stagings_ok(&[Some(1), None, Some(2), None], |_| true), Ok(()));
    assert_eq!(stagings_ok(&[None, None, None, None], |_| false), Ok(()), "no staging: a class-2 source");
    assert_eq!(stagings_ok(&[Some(1), Some(2)], |r| r == 1), Err(STAGING_MISSING));
}

#[test]
fn a_create_under_the_pairs_statement_must_be_a_readback() {
    use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};
    use super::latest::{STAGING_SHAPE, staging_plan};
    let shape = TextureShape { dimension: Dimension::Texture2D, width: 5, height: 1, depth_or_array: 1, mips: 1, samples: 1 };
    let base = TexturePlan {
        shape,
        format: 2,
        flags: TextureFlags::default(),
        purpose: Purpose::Readback,
        decode: Decode::None,
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    };
    let mut plan = base;
    assert_eq!(staging_plan(&mut plan), Ok(()));
    assert!(plan.flags.latest_readback);
    let mut gpu = TexturePlan { purpose: Purpose::GpuOnly, ..base };
    assert_eq!(staging_plan(&mut gpu), Err(STAGING_SHAPE));
    assert!(!gpu.flags.latest_readback);
    let mut mips = TexturePlan { shape: TextureShape { mips: 2, ..shape }, ..base };
    assert_eq!(staging_plan(&mut mips), Err(STAGING_SHAPE));
    assert_eq!(STAGING_SHAPE.name(), "texture-latest-staging-shape");
    assert_eq!(super::latest::STAGING_MISSING.name(), "texture-latest-staging-missing");
    assert_eq!(super::latest::STAGING_NESTED.name(), "texture-latest-staging-nested");
}
