//! First use of UAV-only textures and UAV companions
//! ([`super::discard`]), on WARP only. The debug-layer test makes its own
//! WARP device with the shipped layer: run it alone,
//! `cargo test -p enginehook-d3d12 --lib texture::tests_first_use -- --ignored`.

use enginehook_contract::plan::{InitialLayout, TextureFlags, TexturePlan, UavCompanion};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::gpu_detile::tests::warp_device;
use super::tests_cpu::{allocator_on, light_grid_plan};
use super::*;
use crate::resource::tests::{bound_uploader, wait_fence};

/// The engine's UAV-only target (bind 0x88).
fn mask() -> TexturePlan {
    let mut p = light_grid_plan();
    p.shape.dimension = Dimension::Texture2D;
    (p.shape.width, p.shape.height, p.shape.depth_or_array, p.shape.mips) = (256, 128, 2, 3);
    p.format = 61;
    p.flags = TextureFlags { unordered_access: true, ..Default::default() };
    p.purpose = Purpose::GpuOnly;
    p.layout = InitialLayout::UnorderedAccess;
    p
}

pub(crate) fn depth() -> TexturePlan {
    let mut p = mask();
    (p.shape.depth_or_array, p.shape.mips) = (1, 1);
    p.format = 19;
    p.flags = TextureFlags { depth_stencil: true, uav_companion: UavCompanion::DepthStencil, ..Default::default() };
    p
}

#[test]
fn a_uav_only_texture_is_initialised_at_create_and_a_sampled_one_is_not() {
    let device = warp_device();
    let (allocator, up) = (allocator_on(&device), bound_uploader(&device));
    let p = mask();
    assert_eq!(layout::write_layout(&p), Some(D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS));
    let host = create_texture(&allocator, &p).unwrap();
    wait_fence(&up, discard::record(&up, host.resource(), &p).unwrap().expect("a UAV texture is initialised"));

    let mut sampled = mask();
    sampled.flags = TextureFlags::default();
    sampled.layout = InitialLayout::ShaderResource;
    let host = create_texture(&allocator, &sampled).unwrap();
    assert_eq!(discard::record(&up, host.resource(), &sampled), Ok(None));
}

/// The layer's messages without its advice on `CheckFeatureSupport` (989),
/// which the allocator's device facts cause.
pub(crate) fn problems(info: &ID3D12InfoQueue) -> Vec<String> {
    super::tests_layout::messages(info).into_iter().filter(|m| !m.starts_with("id=989 ")).collect()
}

/// A debug WARP device on the shipped runtime and layer.
pub(crate) fn debug_warp() -> (ID3D12Device, ID3D12InfoQueue) {
    enginehook_contract::test_card::warp().shipped(env!("AGILITY_TEST_DIR")).debug_layer().device_and_messages()
}

#[test]
#[ignore = "makes its own device factory with the debug layer: run alone"]
fn the_first_use_of_a_uav_texture_a_grid_and_the_companions_is_clean_on_the_warp_debug_layer() {
    let (device, info) = debug_warp();
    let (allocator, up) = (allocator_on(&device), bound_uploader(&device));
    for plan in [mask(), light_grid_plan(), depth()] {
        let host = create_texture(&allocator, &plan).unwrap();
        // The create's own messages (the 4 KiB alignment probe) are not judged.
        problems(&info);
        let value = discard::record(&up, host.resource(), &plan).unwrap().expect("a GPU-written texture");
        wait_fence(&up, value);
        assert_eq!(problems(&info), Vec::<String>::new(), "{:?}", plan.flags);
    }
    // The layer is on: a discard from a named layout is reported.
    let host = create_texture(&allocator, &mask()).unwrap();
    problems(&info);
    let ua = D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS;
    let lease = up.lease_for(host.resource(), crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible);
    let wrong = layout::barrier(host.resource(), ua, ua, layout::ALL, D3D12_TEXTURE_BARRIER_FLAG_DISCARD);
    let _ = up.record(lease, |list| {
        layout::record(&list.raw().cast().unwrap(), &[wrong]);
        Ok(None)
    });
    assert!(!problems(&info).is_empty(), "the debug layer reports a wrong discard");
}
