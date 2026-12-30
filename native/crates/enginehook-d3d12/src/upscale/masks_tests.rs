//! VINT, 2026-12-30. Temporal mask contracts and shader readback on WARP.

use super::*;
use super::super::ffx::DISPATCH_UPSCALE_SIZE;
use super::super::temporal::{READ, input_format};
use crate::present::transition;
use crate::fence::Submit;
use crate::queue::DirectQueue;
use crate::resource::buffer::committed_buffer;
use crate::texture::gpu_detile::tests::warp_device;
use std::sync::Arc;

const SIZE: [u32; 2] = [8, 1];
const SAMPLE: Sample = Sample {
    render: SIZE, jitter: [0.0; 2], vector_scale: [1.0; 2], pre_exposure: 1.0, reset: false,
};

#[test]
fn selection_preserves_supplied_slots_and_writes_the_ffx_abi() {
    let mut desc = [0; DISPATCH_UPSCALE_SIZE];
    for request in [[false; 2], [true, false], [false, true], [true; 2]] {
        assert_eq!(missing(request, &desc), request);
    }
    let marker = std::ptr::dangling_mut::<u8>().cast();
    bind(&mut desc, 4, marker, [23, 7]);
    assert_eq!(missing([true; 2], &desc), [false, true]);
    assert_eq!(pointer(&desc, 4), marker);
    let at = DISPATCH_RESOURCES_AT + 4 * RESOURCE_SIZE;
    let fields: Vec<u32> = desc[at + 8..at + RESOURCE_SIZE].chunks_exact(4)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap())).collect();
    assert_eq!(fields, [2, 25, 23, 7, 1, 1, 0, 2, 4, 0]);
    bind(&mut desc, 5, marker, SIZE);
    assert_eq!(missing([true; 2], &desc), [false; 2]);
}

#[test]
fn only_adjacent_compatible_history_contributes() {
    let last = Some((42, Sample { jitter: [0.25, -0.5], ..SAMPLE }));
    let now = Sample { jitter: [0.5, 0.25], vector_scale: [-8.0, 7.0], pre_exposure: 1.5, ..SAMPLE };
    let args = constants(last, 43, now);
    assert_eq!(args[2], 1);
    assert_eq!(args[3..], [1.5f32, -0.25, -0.75, -8.0, 7.0].map(f32::to_bits));
    assert_eq!(constants(None, 43, now)[2], 0);
    assert_eq!(constants(last, 42, now)[2], 0);
    assert_eq!(constants(last, 44, now)[2], 0);
    for sample in [
        Sample { render: [7, 1], ..now }, Sample { reset: true, ..now },
        Sample { pre_exposure: f32::NAN, ..now }, Sample { pre_exposure: 0.49, ..now },
        Sample { pre_exposure: 2.01, ..now },
    ] {
        assert_eq!(constants(last, 43, sample)[2], 0);
    }
}

#[test]
fn descriptors_wait_for_both_submission_and_completion() {
    let mut usage = Use::Recording(42);
    assert!(!usage.complete(43, 23, 23));
    assert!(!usage.complete(44, 31, 23));
    assert!(!usage.complete(45, 45, 30));
    assert!(usage.complete(46, 55, 31));
}

#[test]
fn rejects_unreadable_and_mismatched_inputs() {
    let mut d = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: 8, Height: 1, DepthOrArraySize: 1, MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Format: DXGI_FORMAT_R32G8X24_TYPELESS,
        ..Default::default()
    };
    assert_eq!(input_format(1, d, SIZE, 12), Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS));
    assert_eq!(input_format(1, d, SIZE, 2), None);
    assert_eq!(input_format(2, d, SIZE, 4), None);
    assert_eq!(input_format(1, d, [4, 1], 4), None);
    d.Flags = D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE;
    assert_eq!(input_format(1, d, SIZE, 4), None);
}

fn copy(
    list: &ID3D12GraphicsCommandList, texture: &ID3D12Resource, buffer: &ID3D12Resource,
    offset: u64, readback: bool,
) {
    // SAFETY: each transfer uses a distinct 512-aligned one-row footprint.
    // All references remain owned by the test until its direct fence passes.
    unsafe {
        let place = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: offset, Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: texture.GetDesc().Format, Width: SIZE[0], Height: SIZE[1], Depth: 1, RowPitch: 256,
                }
            } },
        };
        let image = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let state = if readback { D3D12_RESOURCE_STATE_COPY_SOURCE } else { D3D12_RESOURCE_STATE_COPY_DEST };
        list.ResourceBarrier(&[transition(texture, READ, state)]);
        if readback {
            list.CopyTextureRegion(&place, 0, 0, 0, &image, None);
        } else {
            list.CopyTextureRegion(&image, 0, 0, 0, &place, None);
        }
        list.ResourceBarrier(&[transition(texture, state, READ)]);
    }
}

// Three dispatches in the same submitted list exercise descriptor lifetime.
// A flat black-to-white change yields a bounded reactive mask. Divergent
// motion beside pixel 1 alone makes that pixel a composition candidate.
#[test]
fn warp_reads_both_masks_and_clears_them_on_reset() {
    let device = warp_device();
    let queue = Arc::new(DirectQueue::create(&device).unwrap());
    let host = FrameHost::new(&device, &queue).unwrap();
    let upload = committed_buffer(&device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 2048, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let readback = committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, 3072, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let mut data = [0u8; 2048];
    for x in 0..8 {
        // Row 0 is FP16 black, row 1 FP16 white, row 2 constant R32 depth.
        data[512 + 8*x..520 + 8*x].copy_from_slice(&[0, 60, 0, 60, 0, 60, 0, 60]);
        data[1024 + 4*x..1028 + 4*x].copy_from_slice(&0.5f32.to_le_bytes());
    }
    data[1536 + 4*2 + 1] = 0x44; // FP16 x motion of four pixels at index 2.
    let formats = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R16G16_FLOAT];
    let inputs = formats.map(|f| image(&device, SIZE, f).unwrap());
    let mut masks = Masks::new([true; 2]);
    // SAFETY: one live device, single direct list, mapped ranges within the
    // buffers. All resources remain live through submission and completion.
    unsafe {
        let mut dst = std::ptr::null_mut();
        upload.Map(0, None, Some(&mut dst)).unwrap();
        dst.cast::<[u8; 2048]>().write(data);
        upload.Unmap(0, None);
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        copy(&list, &inputs[1], &upload, 1024, false);
        copy(&list, &inputs[2], &upload, 1536, false);
        for pass in 0..3 {
            host.token_opened(pass + 1).unwrap();
            copy(&list, &inputs[0], &upload, (pass % 2) * 512, false);
            let mut desc = [0; DISPATCH_UPSCALE_SIZE];
            for (i, input) in inputs.iter().enumerate() {
                bind(&mut desc, i, input.as_raw(), SIZE);
            }
            let sample = Sample { reset: pass == 2, ..SAMPLE };
            assert_eq!(masks.apply(&device, &list, &host, &mut desc, sample), [true; 2]);
            for i in 0..2 {
                let mask = &masks.pass.as_ref().unwrap().images.masks[i];
                assert_eq!(pointer(&desc, 4 + i), mask.as_raw());
                copy(&list, mask, &readback, pass * 1024 + i as u64 * 512, true);
            }
        }
        list.Close().unwrap();
        let fence = host.submit(&Submit::Lists(&[Some(list.cast().unwrap())]), &mut |_| {}).unwrap();
        host.timeline().wait_for(fence, 10_000).unwrap();
        let mut src = std::ptr::null_mut();
        readback.Map(0, None, Some(&mut src)).unwrap();
        let bytes = src.cast::<[u8; 3072]>().read();
        readback.Unmap(0, None);
        for row in [0, 512, 2048, 2560] {
            assert_eq!(&bytes[row..row + 8], &[0; 8], "first and reset masks are zero");
        }
        assert_eq!(bytes[1024 + 1], 166, "reactive");
        assert_eq!(bytes[1536 + 1], 115, "composition near diverging motion");
        assert_eq!(bytes[1024 + 6], 166, "reactive at stable motion");
        assert_eq!(bytes[1536 + 6], 0, "composition needs motion divergence");
    }
}

// The consumer keeps the first pair alive across another dispatch. The
// second capture sees different data at the same title resource addresses.
// Reading both pairs afterwards catches aliasing and unintended scaling.
#[test]
fn warp_preserves_two_snapshots_of_reused_title_resources() {
    use super::super::frame_inputs::Snapshots;
    use crate::framegen::Inputs;

    let device = warp_device();
    let queue = Arc::new(DirectQueue::create(&device).unwrap());
    let host = FrameHost::new(&device, &queue).unwrap();
    let upload = committed_buffer(&device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 2048, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let readback = committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, 2048, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let mut data = [0u8; 2048];
    for x in 0..8 {
        data[4*x..4*x + 4].copy_from_slice(&(x as f32 / 8.0).to_le_bytes());
        data[512 + 4*x..516 + 4*x].copy_from_slice(&[0, 60, 0, 192]); // FP16 (+1, -2)
        data[1024 + 4*x..1028 + 4*x].copy_from_slice(&0.75f32.to_le_bytes());
        data[1536 + 4*x..1540 + 4*x].copy_from_slice(&[0, 188, 0, 68]); // FP16 (-1, +4)
    }
    let depth = image(&device, SIZE, DXGI_FORMAT_R32_FLOAT).unwrap();
    let motion = image(&device, SIZE, DXGI_FORMAT_R16G16_FLOAT).unwrap();
    let mut desc = [0; DISPATCH_UPSCALE_SIZE];
    bind(&mut desc, 1, depth.as_raw(), SIZE);
    bind(&mut desc, 2, motion.as_raw(), SIZE);
    let mut pool = Snapshots::default();
    // SAFETY: both input resources are live render-sized SRVs. All lists,
    // resources and descriptors are retained until submission completes.
    unsafe {
        let mut dst = std::ptr::null_mut();
        upload.Map(0, None, Some(&mut dst)).unwrap();
        dst.cast::<[u8; 2048]>().write(data);
        upload.Unmap(0, None);
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        let mut capture = |reset| {
            pool.capture(&device, &list, &host, &desc, SIZE, |depth, vectors| Inputs {
                depth, vectors, render: SIZE, output: [16, 2], jitter: [0.25, -0.25], vectors_scale: [-8.0, 1.0],
                planes: [1000.0, 0.1], fov: 0.9, frame_ms: 16.0, reset, camera: None,
            }).unwrap()
        };
        let captures = [0, 1].map(|pass| {
            host.token_opened(pass + 1).unwrap();
            copy(&list, &depth, &upload, pass * 1024, false);
            copy(&list, &motion, &upload, pass * 1024 + 512, false);
            capture(pass == 0)
        });
        assert_ne!(captures[0].depth.as_raw(), captures[1].depth.as_raw());
        assert_ne!(captures[0].vectors.as_raw(), captures[1].vectors.as_raw());
        for (i, pair) in captures.iter().enumerate() {
            assert_eq!(pair.reset, i == 0);
            copy(&list, &pair.depth, &readback, i as u64 * 1024, true);
            copy(&list, &pair.vectors, &readback, i as u64 * 1024 + 512, true);
        }
        list.Close().unwrap();
        let fence = host.submit(&Submit::Lists(&[Some(list.cast().unwrap())]), &mut |_| {}).unwrap();
        host.timeline().wait_for(fence, 10_000).unwrap();
        let mut src = std::ptr::null_mut();
        readback.Map(0, None, Some(&mut src)).unwrap();
        let bytes = src.cast::<[u8; 2048]>().read();
        readback.Unmap(0, None);
        for row in [0, 512, 1024, 1536] {
            assert_eq!(&bytes[row..row + 32], &data[row..row + 32]);
        }

        // Both producer writes have completed. The consumer still owns
        // both pairs. Only releasing its Arcs allows the pool to reuse them.
        host.token_opened(3).unwrap();
        host.token_opened(4).unwrap();
        allocator.Reset().unwrap();
        list.Reset(&allocator, None).unwrap();
        let third = capture(false);
        assert!(captures.iter().all(|c| c.depth.as_raw() != third.depth.as_raw()));
        let first = (captures[0].depth.as_raw(), captures[0].vectors.as_raw());
        drop(captures);
        let recycled = capture(false);
        assert_eq!(first, (recycled.depth.as_raw(), recycled.vectors.as_raw()));
        list.Close().unwrap();
        let fence = host.submit(&Submit::Lists(&[Some(list.cast().unwrap())]), &mut |_| {}).unwrap();
        host.timeline().wait_for(fence, 10_000).unwrap();
    }
}
