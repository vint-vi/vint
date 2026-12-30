//! CPU-overwritten textures rest in `COMMON` (`common_rest`), on WARP: each
//! write copies with no layout move, the last content reads back, and the
//! texture is published for the barrier seam while it lives.

use enginehook_contract::plan::{InitialLayout, Purpose};
use windows::Win32::Graphics::Direct3D12::{D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS};

use super::cpu::CpuSide;
use super::gpu_detile::tests::warp_device;
use super::tests_cpu::{allocator_on, assert_second_fill, light_grid_fills, light_grid_plan, mapped_bytes, read_subresource};
use super::*;
use crate::resource::tests::{bound_uploader, wait_fence};
use crate::resource::upload::Engine;

#[test]
fn the_light_grid_volume_is_refilled_with_no_layout_move() {
    assert_second_fill(&light_grid_fills(&warp_device()).0);
}

#[test]
fn a_cpu_written_atlas_is_overwritten_in_common_on_the_copy_queue() {
    let device = warp_device();
    let up = bound_uploader(&device);
    let mut p = light_grid_plan();
    p.flags.unordered_access = false;
    p.layout = InitialLayout::ShaderResource;
    let host = create_texture(&allocator_on(&device), &p).unwrap();
    assert_eq!(host.layout(), D3D12_BARRIER_LAYOUT_COMMON);
    assert_eq!(upload_route(&host), Engine::Copy);
    let CpuSide::Write(write) = host.cpu() else { panic!("a CPU-write side") };
    let f = write.footprints()[0];
    for value in [0x11u8, 0x22] {
        let rows = write.lock(0, &up).unwrap();
        // SAFETY: the locked rows.
        unsafe { std::ptr::write_bytes(rows.ptr as *mut u8, value, rows.size as usize) };
        wait_fence(&up, write.commit(0, &up, &host).unwrap());
    }
    assert_eq!(host.cpu_write_start(), Ok(Some(D3D12_BARRIER_LAYOUT_COMMON)));
    let got = mapped_bytes(&read_subresource(&up, &host, 0, &f), f.size() as usize);
    assert!(got[..128].iter().all(|&b| b == 0x22), "the second write");
}

#[test]
fn a_live_cpu_overwritten_texture_is_published_with_the_engine_layout() {
    let allocator = allocator_on(&warp_device());
    let volume = create_texture(&allocator, &light_grid_plan()).unwrap();
    let raw = volume.resource().as_raw();
    assert_eq!(common_rest::of(raw), Some(D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS));
    drop(volume);
    assert_eq!(common_rest::of(raw), None, "the drop unpublishes it");

    let mut plane = light_grid_plan();
    plane.shape.dimension = Dimension::Texture2D;
    plane.shape.depth_or_array = 1;
    plane.flags.unordered_access = false;
    plane.layout = InitialLayout::ShaderResource;
    plane.purpose = Purpose::Upload { persistent_map: true };
    let plane_texture = create_texture(&allocator, &plane).unwrap();
    assert_eq!(common_rest::of(plane_texture.resource().as_raw()), Some(D3D12_BARRIER_LAYOUT_SHADER_RESOURCE));
    assert_eq!(plane_texture.layout(), D3D12_BARRIER_LAYOUT_COMMON);

    plane.purpose = Purpose::GpuOnly;
    let fixed = create_texture(&allocator, &plane).unwrap();
    assert_eq!(common_rest::of(fixed.resource().as_raw()), None, "GPU-only: the engine's own layouts");
    assert_eq!(fixed.layout(), D3D12_BARRIER_LAYOUT_SHADER_RESOURCE);
}

/// The light grid's life on `device`: the create-time discard (direct upload
/// queue) and two fills with no submit between them, so all three share one
/// upload value. The fills go to the copy queue, after the discard; the
/// volume's bytes after the second one are answered.
fn volume_filled_on_the_copy_queue(device: &ID3D12Device) -> Vec<u8> {
    let up = bound_uploader(device);
    let p = light_grid_plan();
    let host = create_texture(&allocator_on(device), &p).unwrap();
    assert_eq!(upload_route(&host), Engine::Copy, "only the CPU writes it");
    let discarded = discard::record(&up, host.resource(), &p).unwrap().expect("a UAV texture is initialised");
    let CpuSide::Write(write) = host.cpu() else { panic!("a CPU-write side") };
    let f = write.footprints()[0];
    let mut last = 0;
    for frame in 0..2u32 {
        let rows = write.lock(0, &up).unwrap();
        for texel in 0..rows.size as usize / 4 {
            // SAFETY: inside the locked rows of the whole volume.
            unsafe { ((rows.ptr as *mut u32).add(texel)).write_unaligned(frame << 24 | texel as u32) };
        }
        last = write.commit(0, &up, &host).unwrap();
        assert_eq!(last, up.proof_of(discarded).1, "the discard and both fills in one upload value");
    }
    wait_fence(&up, last);
    mapped_bytes(&read_subresource(&up, &host, 0, &f), f.size() as usize)
}

fn assert_second_write(got: &[u8]) {
    // A row is 256 bytes, of which the first 128 are texels.
    for (z, y, x) in [(0usize, 0usize, 0usize), (0, 1, 31), (17, 9, 5), (35, 31, 31)] {
        let word = (z * 8192 + y * 256) / 4 + x;
        let value = u32::from_le_bytes(got[word * 4..][..4].try_into().unwrap());
        assert_eq!(value, 1 << 24 | word as u32, "texel {x},{y},{z} of the second write");
    }
}

#[test]
fn the_light_grid_volume_is_filled_on_the_copy_queue_after_its_discard() {
    assert_second_write(&volume_filled_on_the_copy_queue(&warp_device()));
}

/// The same on a WARP debug device with GPU-based validation: no message.
/// Run alone (process-wide debug layer).
#[test]
#[ignore = "process-wide debug layer: run alone"]
fn the_light_grid_volume_on_the_copy_queue_passes_the_debug_layer() {
    let (device, info) = super::tests_layout::debug_device();
    assert_second_write(&volume_filled_on_the_copy_queue(&device));
    assert_eq!(super::tests_layout::messages(&info), Vec::<String>::new(), "a UAV-flagged volume copied in COMMON");
}

/// The route follows the plan: a UAV texture only the GPU fills stays on the
/// direct queue even when it rests in `COMMON`.
#[test]
fn a_uav_texture_the_engine_writes_stays_on_the_direct_upload_queue() {
    let allocator = allocator_on(&warp_device());
    let mut p = light_grid_plan();
    p.purpose = Purpose::GpuOnly;
    p.layout = InitialLayout::Common;
    let host = create_texture(&allocator, &p).unwrap();
    assert_eq!(host.layout(), D3D12_BARRIER_LAYOUT_COMMON);
    assert!(host.engine_written());
    assert_eq!(upload_route(&host), Engine::Direct);
}
