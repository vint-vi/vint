//! The variant's hand-off: a draw never waits, never gets an answer before the
//! build published one, and brings forward the make it is left out for.

use std::sync::Arc;

use super::*;

#[test]
fn a_draw_goes_without_until_the_thread_that_took_the_build_answers() {
    let pending = Arc::new(Pending::taken());
    // Taken by the pool: the draw neither runs it nor waits for it.
    assert!(!pending.run());
    assert!(pending.ready().is_none() && pending.ready().is_none());
    assert_ne!(pending.left_at.load(Ordering::Relaxed), 0, "the frame of the first draw left out");
    pending.publish(Err("test-variant"));
    assert_eq!(pending.ready().and_then(Result::err), Some("test-variant"));
    assert_eq!(pending.left_at.load(Ordering::Relaxed), 0, "counted once");
}

#[test]
fn a_failed_build_answers_its_name_to_every_draw() {
    let pending = Arc::new(Pending::taken());
    pending.publish(Err(VARIANT_FAILED));
    // The first answer stays: a second publish changes nothing.
    pending.publish(Err("another"));
    for _ in 0..2 {
        assert_eq!(pending.ready().and_then(Result::err), Some(VARIANT_FAILED));
    }
}

#[test]
fn a_limited_variant_waits_for_a_draw_and_a_masked_one_that_is_queued_goes_first() {
    let listed = |kind| Arc::new(Pending::new(kind, None, true, Some(Work::Make(9, None))));
    for kind in [Kind::Masked, Kind::Limited, Kind::LimitedMasked] {
        assert!(!listed(kind).asked.load(Ordering::Relaxed), "its base's create queues nothing");
    }
    // Asked for once: with its task gone, a second ask finds nothing to queue.
    let taken = Arc::new(Pending::taken());
    assert!(taken.asked.load(Ordering::Relaxed));
    taken.hurry();
    assert!(taken.maker.get().is_none(), "neither queued nor run");
}

#[test]
fn only_a_title_base_gets_a_head_start() {
    use crate::pipeline::RootSignaturePlan;
    let device = crate::texture::gpu_detile::tests::warp_device();
    let source = "[RootSignature(\"CBV(b0)\")] [numthreads(1,1,1)] void main() {}";
    let blob = crate::test_process::compiler::compile_hlsl(source, "shape-test", "main", "cs_5_1", "test-compiler", "test-compile").unwrap();
    let root = RootSignature::create(&device, &RootSignaturePlan::from_serialized(&blob).unwrap()).unwrap();
    let console = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::Console };
    let both = [console(ShaderStage::Mesh, &[1u8; 64][..]), console(ShaderStage::Pixel, &[2u8; 64][..])];
    for (stages, force_z_order) in [(&both[..], false), (&both[..], true), (&both[..1], false)] {
        let mut render_target_formats = [DXGI_FORMAT::default(); 8];
        render_target_formats[0] = DXGI_FORMAT(28);
        let base = GraphicsPipelinePlan {
            root_signature: &root,
            stages,
            input_layout: &[],
            blend_state: Default::default(),
            sample_mask: u32::MAX,
            rasterizer_state: Default::default(),
            depth_stencil_state: Default::default(),
            strip_cut_value: Default::default(),
            topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE(3),
            num_render_targets: 1,
            render_target_formats,
            dsv_format: DXGI_FORMAT(40),
            sample_desc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            node_mask: 0,
            flags: Default::default(),
            stream_output: None,
            cached_pso: None,
            pixel: PixelForm { force_z_order, ..Default::default() },
            rect_list: false,
            depth_bounds: false,
        };
        let limited = GraphicsPipelinePlan { pixel: PixelForm { mesh_limit: true, ..base.pixel }, ..base };
        assert!(leads(&base) && !leads(&limited), "only a title base gets a head start");
        let masked = GraphicsPipelinePlan { pixel: PixelForm { quad_mask: true, ..base.pixel }, ..base };
        let multisampled = GraphicsPipelinePlan { sample_desc: DXGI_SAMPLE_DESC { Count: 4, Quality: 0 }, ..base };
        assert!(!leads(&masked) && !leads(&multisampled));
    }
}
