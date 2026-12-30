//! The rectangle-list plan's refusals.

use super::super::variant::masked_tests::{device, masked_parts, plan};
use super::super::*;
use windows::Win32::Graphics::Direct3D12::D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE;

fn shape(result: Result<()>) -> &'static str {
    match result {
        Err(Error::Unsupported { shape, .. }) => shape,
        other => panic!("expected a named refusal, got {other:?}"),
    }
}

#[test]
fn a_rectangle_list_plan_is_host_triangles_without_a_title_geometry_stage() {
    let device = device();
    let (root, _, vs, ps, _) = masked_parts(&device);
    let host = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::HostDxil };
    let stages = [host(ShaderStage::Vertex, &vs[..]), host(ShaderStage::Pixel, &ps[..])];
    let mut rect = plan(&root, &stages, 1);
    rect.rect_list = true;
    assert!(rect.check().is_ok());
    rect.topology = D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE;
    assert_eq!(shape(rect.check()), "rect-list-topology");
    let with_gs = [
        host(ShaderStage::Vertex, &vs[..]),
        host(ShaderStage::Geometry, &vs[..]),
        host(ShaderStage::Pixel, &ps[..]),
    ];
    let mut rect = plan(&root, &with_gs, 1);
    rect.rect_list = true;
    assert_eq!(shape(rect.check()), "rect-list-with-geometry");
}

/// A vertex stage the emitter cannot complete (no DXIL output signature: a
/// DXBC container) is refused by name before the host is asked.
#[test]
fn a_vertex_stage_without_a_position_output_is_refused_by_name() {
    let device = device();
    let (root, _, vs, ps, _) = masked_parts(&device);
    let host = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::HostDxil };
    let stages = [host(ShaderStage::Vertex, &vs[..]), host(ShaderStage::Pixel, &ps[..])];
    let mut rect = plan(&root, &stages, 1);
    rect.rect_list = true;
    let error = Pipeline::create_graphics(&device, &rect).err().expect("a refusal");
    assert!(matches!(error, Error::Unsupported { shape: "rect-list-stage-unported", .. }), "{error:?}");
}
