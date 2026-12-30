//! The driver key of a mesh stream reads every field of it.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_DEPTH_STENCIL_DESC, D3D12_PIPELINE_STATE_FLAGS, D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    D3D12_RASTERIZER_DESC,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::*;

fn state(salt: i32) -> MeshState {
    let mut blend = D3D12_BLEND_DESC::default();
    blend.RenderTarget[0].RenderTargetWriteMask = 0x0F;
    blend.RenderTarget[1].BlendEnable = true.into();
    let rasterizer = D3D12_RASTERIZER_DESC { DepthBias: salt, SlopeScaledDepthBias: 1.5, ..Default::default() };
    let depth = D3D12_DEPTH_STENCIL_DESC { DepthEnable: true.into(), StencilReadMask: 0xF0, ..Default::default() };
    let mut rtv_formats = [DXGI_FORMAT(0); 8];
    rtv_formats[0] = DXGI_FORMAT(28);
    rtv_formats[1] = DXGI_FORMAT(10 + salt);
    MeshState {
        blend,
        sample_mask: u32::MAX,
        rasterizer,
        depth,
        depth_bounds: salt % 2 == 1,
        num_render_targets: 2,
        rtv_formats,
        dsv_format: DXGI_FORMAT(40),
        sample_desc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE(3),
        node_mask: 0,
        flags: D3D12_PIPELINE_STATE_FLAGS(0),
    }
}

#[test]
fn the_key_is_the_root_the_stages_and_the_state() {
    let (ms, ps) = (vec![0x11u8; 300], vec![0x22u8; 77]);
    let base = key_on(7, &ms, Some(&ps), &state(0));
    assert_eq!(base, key_on(7, &ms, Some(&ps), &state(0)));
    let others = [
        key_on(8, &ms, Some(&ps), &state(0)),
        key_on(7, &ps, Some(&ms), &state(0)),
        key_on(7, &ms, None, &state(0)),
        key_on(7, &ms, Some(&ps), &state(1)),
        key_on(7, &ms, Some(&ps), &MeshState { depth_bounds: true, ..state(0) }),
        key_on(7, &ms, Some(&ps), &MeshState { sample_mask: 1, ..state(0) }),
    ];
    assert!(others.iter().all(|other| *other != base));
}
