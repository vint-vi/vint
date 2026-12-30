//! The engine's barriers on CPU-overwritten textures (`barrier_common`): the
//! translation, the refusals, and one live record on WARP.

use windows::Win32::Graphics::Direct3D12::{D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS};
use windows::core::Interface;

use super::barrier_common::{LAYOUT, admitted, translate};
use super::barrier_groups::{ConsoleGroup, ConsoleTexture, GROUP_TEXTURE, barrier_groups, check};
use super::barrier_table::{ACCESS_NO_ACCESS, LAYOUT_COMMON, LAYOUT_CONSOLE_PRESENT, LAYOUT_RT, LAYOUT_UA, LAYOUT_UNDEFINED, TEXTURE_FLAG_DISCARD};
use super::tests::{as_this, drop_proven, live_list};

const SRV: u32 = 6;

/// State 5 to 259, as the engine leaves the light-grid volume.
fn barrier(resource: *mut std::ffi::c_void, layout: [u32; 2]) -> ConsoleTexture {
    ConsoleTexture { sync: [0x80, 0x1000], access: [0x10, 0x80], layout, resource, range: [u32::MAX, 0, 0, 0, 0, 0], flags: 0 }
}

#[test]
fn the_engine_layouts_become_common_with_the_engine_syncs() {
    let engine = barrier(std::ptr::null_mut(), [LAYOUT_UA, SRV]);
    let host = translate(&engine, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS).unwrap();
    assert_eq!((host.layout, host.sync, host.access, host.flags), ([LAYOUT_COMMON; 2], engine.sync, [0, 0], 0));
    assert_eq!(host.range, engine.range);
    let mut unused = barrier(std::ptr::null_mut(), [SRV, SRV]);
    unused.sync[0] = 0;
    unused.access[0] = ACCESS_NO_ACCESS;
    assert_eq!(translate(&unused, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE).unwrap().access, [ACCESS_NO_ACCESS, 0]);
}

#[test]
fn a_layout_common_does_not_stand_for_is_refused_by_name() {
    let (ua, srv) = (D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE);
    for after in [LAYOUT_COMMON, 1, SRV, 7, 8, 19, LAYOUT_CONSOLE_PRESENT] {
        assert_eq!(admitted([SRV, after], srv), Ok(()), "layout {after}");
    }
    for refused in [[LAYOUT_UA, LAYOUT_UA], [SRV, LAYOUT_UA], [SRV, LAYOUT_RT], [LAYOUT_UNDEFINED, SRV]] {
        assert_eq!(admitted(refused, ua), Err(LAYOUT), "{refused:?}");
    }
    assert_eq!(admitted([LAYOUT_UA, SRV], srv), Err(LAYOUT), "the engine never had it there");
    let mut discard = barrier(std::ptr::null_mut(), [SRV, SRV]);
    discard.flags = TEXTURE_FLAG_DISCARD;
    assert_eq!(translate(&discard, srv).unwrap_err(), LAYOUT);
}

#[test]
fn a_live_list_records_the_volume_barrier_translated() {
    use crate::texture::{create_texture, tests_cpu::{allocator_on, light_grid_plan}};
    let device = crate::texture::gpu_detile::tests::warp_device();
    let volume = create_texture(&allocator_on(&device), &light_grid_plan()).unwrap();
    let (list, _allocator) = live_list(&device);
    let raw = volume.resource().as_raw();
    let records = [barrier(raw, [LAYOUT_UA, SRV]), barrier(raw, [SRV, 7])];
    let groups = [ConsoleGroup { kind: GROUP_TEXTURE, count: 2, barriers: records.as_ptr().cast() }];
    // SAFETY: the group names its own records.
    let split = unsafe { check(&groups, true) }.unwrap();
    assert!(split.common && !split.present && !split.companion && !split.readback);
    assert_eq!(barrier_groups(as_this(list), 1, groups.as_ptr()), 0, "S_OK");

    let write = [barrier(raw, [SRV, LAYOUT_UA])];
    let group = [ConsoleGroup { kind: GROUP_TEXTURE, count: 1, barriers: write.as_ptr().cast() }];
    // SAFETY: as above.
    assert_eq!(unsafe { check(&group, true) }.unwrap_err().shape, LAYOUT);
    drop_proven(list);
}

/// The companion flow (`barrier_companion`) of an overwriting and a loading
/// kind, executed on a WARP device with the shipped debug layer: the engine's
/// leave from the created layout, an enter, and the leave that ends it.
#[test]
#[ignore = "makes its own device factory with the debug layer: run alone"]
fn the_companion_barriers_run_clean_on_the_warp_debug_layer() {
    use crate::texture::tests_cpu::allocator_on;
    use crate::texture::tests_first_use::{debug_warp, depth, problems};
    use crate::texture::{companion, create_texture, discard};
    use enginehook_contract::plan::UavCompanion;
    use windows::Win32::Graphics::Direct3D12::*;
    const DEPTH_WRITE: u32 = 4;
    let (device, info) = debug_warp();
    let up = crate::resource::tests::bound_uploader(&device);
    for kind in [UavCompanion::Depth, UavCompanion::DepthOverwritten, UavCompanion::DepthStencil, UavCompanion::DepthStencilHeld] {
        let mut plan = depth();
        plan.flags.uav_companion = kind;
        let host = create_texture(&allocator_on(&device), &plan).unwrap();
        problems(&info);
        let value = discard::record(&up, host.resource(), &plan).unwrap().unwrap();
        crate::resource::tests::wait_fence(&up, value);
        let raw = host.resource().as_raw();
        let companions = companion::of(raw).expect("published");
        // SAFETY: plain creates and records on live resources; the CPU waits
        // the fence before anything is released.
        unsafe {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList7 =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            let uav = (0x80u32, 0x10u32);
            let ds = (D3D12_BARRIER_SYNC_DEPTH_STENCIL.0 as u32, D3D12_BARRIER_ACCESS_DEPTH_STENCIL_WRITE.0 as u32);
            for (from, to, layout) in [(uav, ds, [LAYOUT_UA, DEPTH_WRITE]), (ds, uav, [DEPTH_WRITE, LAYOUT_UA]), (uav, ds, [LAYOUT_UA, DEPTH_WRITE])] {
                let title = ConsoleTexture { sync: [from.0, to.0], access: [from.1, to.1], ..barrier(raw, layout) };
                super::barrier_companion::record(&list, &title, companions);
            }
            list.Close().unwrap();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            queue.Signal(&fence, 1).unwrap();
            // A null event waits on this thread.
            fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).unwrap();
        }
        assert_eq!(problems(&info), Vec::<String>::new(), "{kind:?}");
    }
}
