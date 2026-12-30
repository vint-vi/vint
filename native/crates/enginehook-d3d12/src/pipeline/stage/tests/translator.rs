use super::*;
use crate::pipeline::stage::own_rows::tests::give;

#[path = "../../../../../enginehook-decompiler/tests/common/empty.rs"]
mod empty;

const AMD: u32 = gpu_build::AMD_VENDOR;

#[test]
fn a_card_is_told_by_its_driver() {
    let of = |radv| card(Some((AMD, false, 0, radv, false)));
    assert_eq!((of(false).driver, of(true).driver), (Driver::Amd, Driver::Radv));
    assert_eq!(card(Some((0, false, 0, true, false))).driver, Driver::Other);
    let own = if gpu_build::NVIDIA {
        Driver::Nvidia
    } else if gpu_build::INTEL {
        Driver::Intel
    } else {
        Driver::Amd
    };
    assert_eq!(card(None).driver, own);
    // One lane count in the flavour whose cards have one; Intel's have 8 to 32.
    assert_eq!(of(false).lanes.0, if gpu_build::INTEL { 8 } else { 32 });
    assert_eq!(of(false).lanes.1, if gpu_build::LANES == 0 { 64 } else { 32 });
    assert_eq!(of(false).last_view, (gpu_build::VIEW_SLOTS != u32::MAX).then_some(999_999));
    // Another maker's card is no card of the flavour: no form of its driver.
    let intel = card(Some((0x8086, false, 0, false, false))).driver;
    assert_eq!(intel, if gpu_build::INTEL { Driver::Intel } else { Driver::Other });
}

#[test]
fn the_vendor_library_answers_for_the_fused_form() {
    assert_eq!(card(Some((AMD, false, 0, false, false))).fused_by_name, !gpu_build::AGS);
    assert!(card(Some((AMD, true, u32::MAX, false, false))).fused_by_name);
    assert!(!card(Some((0, false, 0, false, false))).fused_by_name);
}

/// The NVIDIA flavour knows it of its cards, so their stages have one key.
#[test]
fn the_device_answers_for_its_point_samplers() {
    let of = |vendor, cuts| card(Some((vendor, false, 0, false, cuts))).points_cut;
    assert_eq!([of(AMD, false), of(AMD, true), of(0, true)], [false, true, true]);
    assert_eq!(of(0x10de, true), !gpu_build::NVIDIA);
    assert!(!card(None).points_cut);
}

#[test]
fn a_sampler_of_a_program_is_described_in_the_numbers_of_d3d12() {
    let sampler = Sampler {
        min: Filter::Linear,
        mag: Filter::Point,
        mip: Filter::Linear,
        anisotropy: 1,
        wrap: [Wrap::Clamp; 3],
        least_lod: 0x80,
        most_lod: 0x400,
        lod_bias: 0x180,
        fold: Fold::Average,
        test: Test::LessEqual,
        border: Border::OpaqueBlack,
        rounds: false,
    };
    let words = ImmediateSampler {
        filter: 0x11,
        address: [3; 3],
        mip_lod_bias: 1.5,
        max_anisotropy: 1,
        comparison: 4,
        border: 1,
        min_lod: 0.5,
        max_lod: 4.0,
    };
    assert_eq!(description(&sampler, false), words);
    assert_eq!(description(&sampler, true), ImmediateSampler { filter: 0x91, ..words });
}

#[test]
fn the_forms_of_a_create_reach_the_translator() {
    let masked = PixelForm { force_z_order: true, quad_mask: true, mask_early: true, mesh_limit: true, mask_row: Some(7) };
    let Form::Pixel(pixel) = form(ShaderStage::Pixel, masked) else { panic!() };
    // The force flag is the base form's.
    assert!(!pixel.forced_order && !pixel.linked);
    assert_eq!(pixel.quad_mask, Some(QuadMask { position_row: Some(7), keeps_early: true }));
    let forced = PixelForm { force_z_order: true, ..PixelForm::default() };
    let Form::Pixel(pixel) = form(ShaderStage::Pixel, forced) else { panic!() };
    assert!(pixel.forced_order && pixel.quad_mask.is_none());
    assert_eq!(form(ShaderStage::Mesh, masked), Form::Mesh(MeshForm { limited: true, linked: None }));
    assert_eq!(form(ShaderStage::Vertex, masked), Form::Plain);
}

#[test]
fn a_stop_has_the_name_and_the_reason() {
    let stopped = translate(b"no container", Form::Plain).unwrap_err();
    assert_eq!(stopped.name, "shader-read-container");
    assert!(!stopped.why.is_empty());
}

/// Without its correction a program is wrong and nothing would say so. The
/// digest is that of a program with one: the row asks for a form that an empty
/// program has not.
#[test]
fn every_shader_of_the_host_goes_through_the_corrections() {
    // Each once: a program may have a tuning beside its correction.
    let digests: std::collections::BTreeSet<_> = tuning::programs().map(|(_, digest)| digest).collect();
    let corrected: Vec<_> = digests.into_iter().map(empty::empty_compute).filter(|c| tuning::corrected(c).is_some()).collect();
    assert!(!corrected.is_empty());
    for container in corrected {
        let stopped = translate(&container, Form::Plain).unwrap_err();
        assert_eq!(stopped.name, "shader-row-container", "a row for it, and not the container of its line");
        give(&container, Some(1));
        let stopped = translate(&container, Form::Plain).unwrap_err();
        assert_eq!(stopped.name, "shader-repair");
        assert!(stopped.why.starts_with(tuning::corrected(&container).unwrap()), "{stopped}");
    }
    assert!(translate(&empty::empty_compute([0; 16]), Form::Plain).is_ok());
}
