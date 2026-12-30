//! The console-image load on a real device: synthetic linear content is
//! tiled by the contract's walk, uploaded as `Decode::Detile`, read back
//! through a READBACK buffer and compared with the linear source, for every
//! subresource (2D with mips, an array, a cube, BC formats, a volume,
//! a linear console image).

use enginehook_contract::plan::{Decode, Dimension, Purpose, TextureFlags, TexturePlan, TextureShape};
use enginehook_contract::texture::{Linear, Swizzle};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_READBACK, D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
};

use super::*;
use crate::resource::buffer::committed_buffer;
use crate::resource::tests::{ring_test_device, wait_fence};
use crate::resource::upload::Uploader;

pub(super) fn allocator_on(device: &ID3D12Device) -> Arc<Allocator> {
    use crate::device::DeviceInfo;
    use crate::resource::alloc::AllocatorConfig;
    let info = DeviceInfo::from_device(device).unwrap();
    Arc::new(Allocator::new(device.clone(), &info, AllocatorConfig { block_bytes: 64 << 20 }).unwrap())
}

pub(super) fn plan(dimension: Dimension, (width, height, depth_or_array, mips): (u32, u32, u16, u16), format: u32, swizzle: Swizzle) -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension, width, height, depth_or_array, mips, samples: 1 },
        format,
        flags: TextureFlags::default(),
        purpose: Purpose::GpuOnly,
        decode: Decode::Detile { swizzle },
        cast: 0,
        layout: enginehook_contract::plan::InitialLayout::ShaderResource,
        clear: None,
    }
}

fn pattern(len: usize, seed: u64) -> Vec<u8> {
    (0..len as u64).map(|i| (i.wrapping_add(seed).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as u8).collect()
}

/// The linear source and its console image for `p`.
pub(super) fn content(p: &TexturePlan) -> (Linear, Vec<u8>) {
    let layout = console_layout(p).unwrap();
    let subresources = layout.linear_footprint().unwrap();
    let total = subresources.last().map_or(0, |s| s.offset + s.bytes());
    let linear = Linear { bytes: pattern(total, u64::from(p.format)), subresources };
    let tiled = layout.tile_resource(&linear).unwrap();
    (linear, tiled)
}

/// Test-only: every subresource of `host` copied into one READBACK buffer at
/// its copyable footprint, then compared row by row with `linear`.
pub(super) fn assert_reads_back(up: &Uploader, host: &HostTexture, linear: &Linear) {
    let device = up.device();
    let count = host.subresources();
    let (footprints, rows, row_bytes, span) = copyable(device, host.desc(), 0, count).unwrap();
    let readback = committed_buffer(device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, span, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let texture = host.resource();
    let value = up
        .record(up.lease_for(texture, crate::resource::upload::Region::WHOLE, crate::resource::upload::Class::Visible), |list| {
            let [to_src, back] = layout::read_bracket(texture, host.layout());
            record_texture_barriers(list, &[to_src]).unwrap();
            for (i, f) in footprints.iter().enumerate() {
                let to = copy_location(&readback, Some(*f), 0);
                let from = copy_location(texture, None, i as u32);
                // SAFETY: both resources outlive the recording.
                unsafe { list.raw().CopyTextureRegion(&to, 0, 0, 0, &from, None) };
            }
            record_texture_barriers(list, &[back]).unwrap();
            Ok(None)
        })
        .unwrap();
    wait_fence(up, value);
    let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let all = D3D12_RANGE { Begin: 0, End: span as usize };
    // SAFETY: a readback buffer of `span` bytes, mapped for the read.
    let back = unsafe {
        readback.Map(0, Some(&all), Some(&mut ptr)).unwrap();
        let out = std::slice::from_raw_parts(ptr.cast::<u8>(), span as usize).to_vec();
        readback.Unmap(0, None);
        out
    };
    assert_eq!(linear.subresources.len(), footprints.len());
    for (i, s) in linear.subresources.iter().enumerate() {
        let f = &footprints[i];
        assert_eq!((row_bytes[i] as usize, rows[i]), (s.row_pitch, s.height), "subresource {i}");
        let pitch = f.Footprint.RowPitch as usize;
        for z in 0..s.depth as usize {
            for y in 0..s.height as usize {
                let at = f.Offset as usize + (z * rows[i] as usize + y) * pitch;
                let tight = s.offset + z * s.depth_pitch + y * s.row_pitch;
                assert_eq!(back[at..at + s.row_pitch], linear.bytes[tight..tight + s.row_pitch], "subresource {i} z{z} y{y}");
            }
        }
    }
}

fn upload_and_check(device: &ID3D12Device, up: &Uploader, allocator: &Arc<Allocator>, p: &TexturePlan) {
    let host = create_texture(allocator, p).unwrap();
    let (linear, tiled) = content(p);
    let value = upload_texture(up, &host, p, &tiled, 0, host.subresources()).unwrap();
    assert!(host.has_content());
    wait_fence(up, value);
    assert_reads_back(up, &host, &linear);
    let _ = device;
}

#[test]
fn console_images_read_back_as_their_linear_source() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let cases = [
        // RGBA8 2D, full chain with tail mips, the resource-file mode.
        plan(Dimension::Texture2D, (300, 200, 1, 9), 28, Swizzle::SW_4KB_S),
        // RGBA8 array, arm C's mode.
        plan(Dimension::Texture2D, (128, 64, 3, 7), 28, Swizzle::SW_64KB_D),
        // BC1 cube: six faces, full chain.
        plan(Dimension::Texture2D, (64, 64, 6, 7), 71, Swizzle::SW_4KB_S),
        // BC7 2D, full chain, non-square.
        plan(Dimension::Texture2D, (256, 128, 1, 9), 98, Swizzle::SW_4KB_S),
        // RGBA8 volume with mips.
        plan(Dimension::Texture3D, (32, 16, 8, 3), 28, Swizzle::SW_4KB_S),
        // A linear console image (selector 0): console pitch != card pitch.
        plan(Dimension::Texture2D, (100, 60, 2, 4), 28, Swizzle::LINEAR),
    ];
    for p in &cases {
        upload_and_check(&device, &up, &allocator, p);
    }
}

#[test]
fn console_image_refusals_are_named() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let p = plan(Dimension::Texture2D, (64, 64, 1, 7), 28, Swizzle::SW_4KB_S);
    let host = create_texture(&allocator, &p).unwrap();
    let (_, tiled) = content(&p);
    // A partial load of an array covers mips of one slice (a streamed
    // upgrade loads each slice's range); a range across slices is refused.
    let array = plan(Dimension::Texture2D, (64, 64, 2, 7), 28, Swizzle::SW_4KB_S);
    let array_host = create_texture(&allocator, &array).unwrap();
    let (_, array_tiled) = content(&array);
    let err = upload_texture(&up, &array_host, &array, &array_tiled, 5, 3).unwrap_err();
    assert_eq!(err.name(), "texture-detile-shape");
    let value = upload_texture(&up, &array_host, &array, &array_tiled, 9, 5).unwrap();
    wait_fence(&up, value);
    // A mip range of a single-slice texture (a streamed upgrade) is one load.
    let value = upload_texture(&up, &host, &p, &tiled, 2, 3).unwrap();
    wait_fence(&up, value);
    // A short image.
    let err = upload_texture(&up, &host, &p, &tiled[1..], 0, 7).unwrap_err();
    assert_eq!(err.name(), "texture-source-size");
    // An XOR mode with content.
    let mut xor = p;
    xor.decode = Decode::Detile { swizzle: Swizzle::SW_64KB_R_X };
    let err = upload_texture(&up, &host, &xor, &tiled, 0, 7).unwrap_err();
    assert_eq!(err.name(), "texture-detile-xor-content");
    // Nothing was recorded by the refusals: the uploader is not faulted.
    let value = upload_texture(&up, &host, &p, &tiled, 0, 7).unwrap();
    wait_fence(&up, value);
}

/// A streamed cube's stream image is the console image of its chain from
/// mip `top` (`console_chain_layout`): uploaded per face into mips `top..`
/// of the full-chain cube, it reads back as the chain's linear source there
/// and leaves mips `..top` as they were.
#[test]
fn a_cube_chain_image_lands_in_mips_from_its_top() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    // The live shape: BC7 128x128, six faces, 8 mips; stream 2 is the 32x32
    // cube of 6 mips.
    let p = plan(Dimension::Texture2D, (128, 128, 6, 8), 98, Swizzle::SW_4KB_S);
    let host = create_texture(&allocator, &p).unwrap();
    let (full, tiled) = content(&p);
    let value = upload_texture(&up, &host, &p, &tiled, 0, host.subresources()).unwrap();
    wait_fence(&up, value);
    let top = 2u32;
    let chain = plan(Dimension::Texture2D, (32, 32, 6, 6), 98, Swizzle::SW_4KB_S);
    assert_eq!(console_chain_layout(&p, top).unwrap(), console_layout(&chain).unwrap());
    // Its own content (the pattern runs over the chain's offsets, not the
    // full image's), so a misplaced mip would read back wrong.
    let (chain_linear, chain_tiled) = content(&chain);
    assert_ne!(chain_linear.bytes[..64], full.bytes[full.subresources[2].offset..full.subresources[2].offset + 64]);
    let mut expected = full.clone();
    for face in 0..6u32 {
        let value = upload_texture_chain(&up, &host, &p, &chain_tiled, top, face * 8 + top, 6).unwrap();
        wait_fence(&up, value);
        for m in 0..6u32 {
            let src = chain_linear.subresources[(face * 6 + m) as usize];
            let dst = expected.subresources[(face * 8 + m + top) as usize];
            expected.bytes[dst.offset..dst.offset + dst.bytes()].copy_from_slice(&chain_linear.bytes[src.offset..src.offset + src.bytes()]);
        }
    }
    assert_reads_back(&up, &host, &expected);
    // Mips above the chain's top, or a range past the slice, are refused.
    let err = upload_texture_chain(&up, &host, &p, &chain_tiled, top, 1, 2).unwrap_err();
    assert_eq!(err.name(), "texture-detile-shape");
    let err = upload_texture_chain(&up, &host, &p, &chain_tiled, top, 3, 6).unwrap_err();
    assert_eq!(err.name(), "texture-detile-shape");
    let err = upload_texture_chain(&up, &host, &p, &tiled, top, 2, 6).unwrap_err();
    assert_eq!(err.name(), "texture-source-size");
}

/// Wall time of the whole upload call (detile into the write-combined
/// staging + recording) for the two reference shapes:
/// `cargo test --release -p enginehook-d3d12 upload_detile_throughput -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run in release"]
fn upload_detile_throughput() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    for (name, p) in [
        ("BC7 2048x2048 full chain SW_4KB_S", plan(Dimension::Texture2D, (2048, 2048, 1, 12), 98, Swizzle::SW_4KB_S)),
        ("RGBA8 4096x4096 SW_64KB_D", plan(Dimension::Texture2D, (4096, 4096, 1, 1), 28, Swizzle::SW_64KB_D)),
    ] {
        let host = create_texture(&allocator, &p).unwrap();
        let (linear, tiled) = content(&p);
        let mut best = f64::MAX;
        for _ in 0..8 {
            let start = std::time::Instant::now();
            let value = upload_texture(&up, &host, &p, &tiled, 0, host.subresources()).unwrap();
            best = best.min(start.elapsed().as_secs_f64());
            wait_fence(&up, value);
        }
        let bytes = linear.bytes.len() as f64;
        println!("{name}: {:.1} MiB, upload call {:.3} ms = {:.0} MB/s", bytes / 1048576.0, best * 1e3, bytes / best / 1e6);
        assert_reads_back(&up, &host, &linear);
    }
}
