use std::collections::HashSet;

use crate::pipeline::ShaderStage;
use super::super::translate::with_test_device;
use super::*;
use crate::gpu_build::{AGS, AMD_VENDOR};

const PROGRAM: &[u8] = b"DXBC one program";

/// Files on disk hold these: the format stays.
#[test]
fn a_source_key_is_what_it_always_was() {
    let hex = |form| source_key(PROGRAM, form).iter().map(|b| format!("{b:02x}")).collect::<String>();
    let by_hand = |tail: &[u8]| {
        let content = blake3::hash(PROGRAM);
        blake3::hash(&[b"enginehook-source-key/1", &content.as_bytes()[..], tail].concat()).to_hex().to_string()
    };
    let masked = PixelForm { quad_mask: true, ..PixelForm::default() };
    assert_eq!(hex(PixelForm::default()), by_hand(&[0, 0]));
    assert_eq!(hex(PixelForm { force_z_order: true, ..PixelForm::default() }), by_hand(&[0, 1]));
    assert_eq!(hex(masked), by_hand(&[1, 0]));
    assert_eq!(
        hex(PixelForm { mask_row: Some(5), mask_early: true, ..masked }),
        by_hand(b"\x01\x00pixel-mask-row\x05\x00\x00\x00pixel-mask-early")
    );
    assert_eq!(hex(PixelForm { mesh_limit: true, ..PixelForm::default() }), by_hand(b"\x00\x00mesh-limit"));
}

#[test]
fn only_the_masked_form_has_a_row_and_an_early_test() {
    let plain = source_key(PROGRAM, PixelForm::default());
    let key = |form| source_key(PROGRAM, form);
    assert_eq!(key(PixelForm { mask_row: Some(2), mask_early: true, ..PixelForm::default() }), plain);
    let masked = PixelForm { quad_mask: true, ..PixelForm::default() };
    // The masked form ignores the force flag.
    assert_eq!(key(PixelForm { force_z_order: true, ..masked }), key(masked));
    assert_ne!(source_key(b"DXBC another program", PixelForm::default()), plain);
}

#[test]
fn every_form_of_a_container_is_among_its_source_keys() {
    let all: Vec<_> = source_keys(*blake3::hash(PROGRAM).as_bytes()).collect();
    assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len(), "each once");
    let some = [None, Some(0), Some(31)];
    let flags = || [false, true];
    for stage in [ShaderStage::Pixel, ShaderStage::Mesh, ShaderStage::Vertex, ShaderStage::Compute] {
        for mask_row in some {
            for (force_z_order, quad_mask) in flags().into_iter().flat_map(|a| flags().map(|b| (a, b))) {
                for (mask_early, mesh_limit) in flags().into_iter().flat_map(|a| flags().map(|b| (a, b))) {
                    let form = PixelForm { force_z_order, quad_mask, mask_early, mesh_limit, mask_row };
                    assert!(all.contains(&source_key(PROGRAM, form.of(stage))), "{stage:?} {form:?}");
                }
            }
        }
    }
}

/// Two cards the translator is told the same of share their stages, and no
/// others do.
#[test]
fn a_stage_key_says_what_the_translator_is_told_of_the_card() {
    let source = source_key(PROGRAM, PixelForm::default());
    let on = |device| with_test_device(device, || host_key(&source));
    let amd = on((AMD_VENDOR, true, u32::MAX, false, false));
    let plain = on((AMD_VENDOR, true, 0, false, false));
    let radv = on((AMD_VENDOR, false, 0, true, false));
    let other = on((0, false, 0, false, false));
    assert_eq!(amd != plain, AGS, "the vendor library's own forms");
    assert_eq!([plain, radv, other].iter().collect::<HashSet<_>>().len(), 3);
    assert_eq!(on((0, false, 0, true, false)), other, "no other vendor's card has that driver");
    let cuts = on((AMD_VENDOR, true, u32::MAX, false, true));
    assert_ne!(cuts, amd, "a device that says its point samplers cut");
    let nvidia = |cuts| on((0x10de, false, 0, false, cuts));
    let told = crate::gpu_build::NVIDIA;
    assert_eq!(nvidia(true) == nvidia(false), told, "its flavour knows that an NVIDIA card cuts");
    for key in [amd, plain, radv, other, cuts] {
        assert_eq!(source_of(&key), Some(source));
    }
    assert_eq!(source_of(&source), None);
}
