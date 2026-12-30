//! Slot `0x428` answers only the regions plan's arena shape; slot `0x230`
//! keeps `texture-view-by-address` for an address outside the arena.

use std::panic::catch_unwind;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAGS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use super::{ARENA_ENGINE_FLAGS, ARENA_ENGINE_STATE, is_arena_create, placed_resource_body, placed_srv_body, placed_uav_body};
use crate::descriptor::arena::ArenaPlan;
use crate::descriptor::node_uav::NodeUavDesc;
use crate::descriptor::node_view::NodeSrvDesc;

const BASE: usize = 0x2_0000_0000;
const ENGINE: u64 = 27 << 20;

fn plan() -> ArenaPlan {
    ArenaPlan::new(BASE, ENGINE, ENGINE + 0x1_0000).unwrap()
}

/// The desc the engine builds.
fn engine_desc() -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: ENGINE,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAGS(ARENA_ENGINE_FLAGS),
        ..Default::default()
    }
}

#[test]
fn only_the_engine_arena_create_is_the_arena() {
    let plan = plan();
    let null = std::ptr::null();
    assert!(is_arena_create(&plan, BASE, &engine_desc(), ARENA_ENGINE_STATE, null));
    assert!(!is_arena_create(&plan, BASE + 0x1_0000, &engine_desc(), ARENA_ENGINE_STATE, null));
    assert!(!is_arena_create(&plan, BASE, &engine_desc(), 0, null));
    let clear = 1usize as *const core::ffi::c_void;
    assert!(!is_arena_create(&plan, BASE, &engine_desc(), ARENA_ENGINE_STATE, clear));
    let mut wide = engine_desc();
    wide.Width += 0x1_0000;
    assert!(!is_arena_create(&plan, BASE, &wide, ARENA_ENGINE_STATE, null));
    let mut texture = engine_desc();
    texture.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    assert!(!is_arena_create(&plan, BASE, &texture, ARENA_ENGINE_STATE, null));
    let mut flags = engine_desc();
    flags.Flags = D3D12_RESOURCE_FLAGS(4);
    assert!(!is_arena_create(&plan, BASE, &flags, ARENA_ENGINE_STATE, null));
}

fn stop_text(result: std::thread::Result<()>) -> String {
    let payload = result.expect_err("a named stop");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

#[test]
fn a_placed_resource_without_the_regions_plan_keeps_resource_unported() {
    // No regions seam ran in this process: every 0x428 is unported.
    let desc = engine_desc();
    let text = stop_text(catch_unwind(|| {
        placed_resource_body(
            std::ptr::null(),
            BASE,
            &desc,
            ARENA_ENGINE_STATE,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null_mut(),
        );
    }));
    assert!(text.contains("resource-unported"), "{text}");
}

#[test]
fn a_null_view_desc_keeps_texture_view_by_address() {
    let text = stop_text(catch_unwind(|| {
        placed_srv_body(std::ptr::null(), std::ptr::null::<NodeSrvDesc>(), 0);
    }));
    assert!(text.contains("texture-view-by-address"), "{text}");
}

#[test]
fn a_null_uav_desc_keeps_buffer_uav_by_address() {
    let text = stop_text(catch_unwind(|| {
        placed_uav_body(std::ptr::null(), std::ptr::null::<NodeUavDesc>(), 0);
    }));
    assert!(text.contains("buffer-uav-by-address"), "{text}");
}

#[test]
fn a_uav_without_the_console_device_is_named() {
    let desc = std::mem::MaybeUninit::<NodeUavDesc>::zeroed();
    let text = stop_text(catch_unwind(|| {
        placed_uav_body(std::ptr::null(), desc.as_ptr(), 0);
    }));
    assert!(text.contains("console-device"), "{text}");
}
