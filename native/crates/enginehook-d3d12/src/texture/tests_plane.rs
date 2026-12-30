//! The persistent CPU plane on a real device with the debug layer: the
//! decoder's pointer stays put, the frame-ready copy lands in the texture
//! with its barriers and fence, and a copy over one still in flight is a
//! named stop. The test enables the process-wide debug layer, so it runs
//! alone: `cargo test -p enginehook-d3d12 --lib texture::tests_plane -- --ignored`.

use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_MESSAGE, D3D12_MESSAGE_SEVERITY_WARNING, 
    ID3D12Device, ID3D12InfoQueue,
};

use super::cpu::CpuSide;
use super::plane::{PLANE_OVERRUN, PLANE_SUBRESOURCE};
use super::tests_cpu::{allocator_on, mapped_bytes, read_subresource};
use super::*;
use crate::resource::tests::{bound_uploader, wait_fence};

/// A Bink luma plane, small: R8_UNORM 320x48, one mip, sampled.
fn plane_plan() -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 320, height: 48, depth_or_array: 1, mips: 1, samples: 1 },
        format: 61,
        flags: TextureFlags::default(),
        purpose: Purpose::Upload { persistent_map: true },
        decode: Decode::None,
        cast: 0,
        layout: InitialLayout::ShaderResource,
        clear: None,
    }
}

fn debug_device() -> (ID3D12Device, ID3D12InfoQueue) {
    enginehook_contract::test_card::warp().debug_layer().device_and_messages()
}

/// Errors and warnings the layer stored.
fn messages(queue: &ID3D12InfoQueue) -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: the info queue's own message storage protocol.
    for index in 0..unsafe { queue.GetNumStoredMessages() } {
        let mut len = 0usize;
        let _ = unsafe { queue.GetMessage(index, None, &mut len) };
        let mut storage = vec![0u64; len.div_ceil(8)];
        let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
        if unsafe { queue.GetMessage(index, Some(message), &mut len) }.is_ok() {
            let message = unsafe { &*message };
            if message.Severity.0 > D3D12_MESSAGE_SEVERITY_WARNING.0 {
                continue;
            }
            let text = unsafe { std::ffi::CStr::from_ptr(message.pDescription.cast()) };
            out.push(text.to_string_lossy().into_owned());
        }
    }
    out
}

#[test]
#[ignore = "enables the process-wide debug layer; run alone"]
fn the_frame_ready_copy_moves_the_decoded_plane_into_the_texture() {
    let (device, queue) = debug_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let host = create_texture(&allocator, &plane_plan()).unwrap();
    let CpuSide::Plane(plane) = host.cpu() else { panic!("a persistent plane") };
    let f = *plane.footprint();
    assert_eq!(f.row_pitch, 512, "(320 + 255) & !255: the engine's own plane pitch");
    let rows = plane.lock(0).unwrap();
    assert_eq!(plane.lock(0).unwrap(), rows, "the decoder keeps one pointer");
    assert_eq!(plane.lock(1).unwrap_err(), PLANE_SUBRESOURCE);
    let write = |frame: u8| {
        for y in 0..48usize {
            for x in 0..320usize {
                // SAFETY: inside the plane (row pitch 512, 48 rows).
                unsafe { ((rows.ptr + y * rows.row_pitch as usize + x) as *mut u8).write(frame ^ (x as u8) ^ (y as u8)) };
            }
        }
    };
    for frame in [1u8, 2] {
        write(frame);
        let value = plane.commit(&up, &host).unwrap();
        assert!(host.has_content());
        // The decoder may not overwrite the plane before the copy ran.
        assert_eq!(plane.commit(&up, &host).unwrap_err(), PLANE_OVERRUN);
        wait_fence(&up, value);
        let got = mapped_bytes(&read_subresource(&up, &host, 0, &f), f.size() as usize);
        for y in 0..48usize {
            for x in 0..320usize {
                assert_eq!(got[y * 512 + x], frame ^ (x as u8) ^ (y as u8), "frame {frame} texel {x},{y}");
            }
        }
    }
    let found = messages(&queue);
    assert!(found.is_empty(), "debug layer: {found:#?}");
}
