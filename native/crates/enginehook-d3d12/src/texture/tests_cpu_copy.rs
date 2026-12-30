//! The CPU texel copy (`cpu_copy`) on WARP only, never the real GPU: every
//! mip of slice 0 of a texture with content lands in the destination at the
//! caller's rows, for a block format, an array and a volume. And the way in:
//! a CPU-written block texture takes the writer's block rows.

use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose};
use enginehook_contract::texture::Swizzle;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_READBACK, D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
};

use super::cpu_copy::{self, MipRows};
use super::tests_detile::{allocator_on, content, plan};
use super::*;
use crate::resource::buffer::committed_buffer;
use crate::resource::tests::{bound_uploader, wait_fence};

#[test]
fn every_mip_of_the_first_slice_lands_at_its_rows_on_warp() {
    let device = super::gpu_detile::tests::warp_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    for (dimension, extent, format, layout) in [
        (Dimension::Texture2D, (64, 32, 1, 7), 98, InitialLayout::Common),
        (Dimension::Texture2D, (33, 20, 3, 4), 28, InitialLayout::ShaderResource),
        (Dimension::Texture3D, (16, 16, 8, 3), 28, InitialLayout::Common),
    ] {
        let mut p = plan(dimension, extent, format, Swizzle::SW_4KB_S);
        p.layout = layout;
        let host = create_texture(&allocator, &p).unwrap();
        let (linear, tiled) = content(&p);
        upload_texture(&up, &host, &p, &tiled, 0, host.subresources()).unwrap();
        let mut offset = 0;
        let mips: Vec<MipRows> = linear.subresources[..usize::from(extent.3)]
            .iter()
            .map(|s| {
                // One step wider than the smallest pitch: the caller's pitch rules.
                let pitch = s.row_pitch.next_multiple_of(256) as u32 + 256;
                let mip = MipRows { offset, pitch, rows: s.height, depth: s.depth };
                offset = mip.next_offset();
                mip
            })
            .collect();
        let placed = cpu_copy::footprints(&device, &host, &mips).unwrap();
        let bytes = mips.last().unwrap().end();
        let to = committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, bytes, D3D12_RESOURCE_FLAG_NONE).unwrap();
        let value = cpu_copy::record(&up, &host, &to, &placed).unwrap();
        wait_fence(&up, value);
        let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: a readback buffer of `bytes` bytes, mapped for the read.
        let got = unsafe {
            to.Map(0, Some(&D3D12_RANGE { Begin: 0, End: bytes as usize }), Some(&mut ptr)).unwrap();
            std::slice::from_raw_parts(ptr.cast::<u8>(), bytes as usize)
        };
        for (m, (s, mip)) in linear.subresources.iter().zip(&mips).enumerate() {
            for z in 0..s.depth as usize {
                for y in 0..s.height as usize {
                    let at = mip.offset as usize + (z * mip.rows as usize + y) * mip.pitch as usize;
                    let want = s.offset + z * s.depth_pitch + y * s.row_pitch;
                    assert_eq!(got[at..at + s.row_pitch], linear.bytes[want..want + s.row_pitch], "{extent:?} mip {m} z{z} y{y}");
                }
            }
        }
        // Rows that are not the mip's own are refused by name.
        let wrong = MipRows { rows: mips[0].rows + 1, ..mips[0] };
        assert_eq!(cpu_copy::footprints(&device, &host, &[wrong]).unwrap_err(), cpu_copy::SHAPE);
    }
}

#[test]
fn a_cpu_written_block_texture_takes_block_rows_on_warp() {
    use super::cpu::CpuSide;
    use super::tests_cpu::{mapped_bytes, read_subresource};
    let device = super::gpu_detile::tests::warp_device();
    let up = bound_uploader(&device);
    let mut p = plan(Dimension::Texture2D, (128, 64, 1, 2), 98, Swizzle::LINEAR);
    (p.purpose, p.decode, p.layout) = (Purpose::Upload { persistent_map: false }, Decode::None, InitialLayout::ShaderResource);
    let host = create_texture(&allocator_on(&device), &p).unwrap();
    let CpuSide::Write(write) = host.cpu() else { panic!("a CPU-write side") };
    let f = write.footprints()[1];
    // Mip 1 is 64x32 texels: 8 block rows of 16 blocks, 16 bytes each.
    let rows = write.lock(1, &up).unwrap();
    assert_eq!((rows.row_pitch, f.rows, f.row_bytes), (256, 8, 256));
    let block = |x: usize, y: usize| (x * 31 + y * 17 + 1) as u8;
    for y in 0..8 {
        for x in 0..16 {
            // SAFETY: inside the locked block rows.
            unsafe { std::ptr::write_bytes((rows.ptr + y * rows.row_pitch as usize + x * 16) as *mut u8, block(x, y), 16) };
        }
    }
    let value = write.commit(1, &up, &host).unwrap();
    wait_fence(&up, value);
    let got = mapped_bytes(&read_subresource(&up, &host, 1, &f), f.size() as usize);
    for y in 0..8 {
        for x in 0..16 {
            let at = y * f.row_pitch as usize + x * 16;
            assert!(got[at..at + 16].iter().all(|&b| b == block(x, y)), "block {x},{y}");
        }
    }
}

/// A picture the title decoded on the CPU: tight rows go up once and read
/// back the same, for BC1 and for an
/// RGBA8 width whose rows are no multiple of 256 bytes.
#[test]
fn a_tight_linear_picture_reads_back_the_same_on_warp() {
    let device = super::gpu_detile::tests::warp_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    // The rounded extent, the format, the bytes of a row (of blocks) and the rows.
    for ((width, height), format, row, rows) in [((536, 536), 71, 1072, 134), ((320, 180), 71, 640, 45), ((100, 30), 28, 400, 30)] {
        let mut p = plan(Dimension::Texture2D, (width, height, 1, 1), format, Swizzle::LINEAR);
        (p.decode, p.layout) = (Decode::None, InitialLayout::ShaderResource);
        let host = create_texture(&allocator, &p).unwrap();
        let picture: Vec<u8> = (0..row * rows).map(|i: usize| (i * 7 + i / row) as u8).collect();
        upload_texture(&up, &host, &p, &picture, 0, 1).unwrap();
        let mip = MipRows { offset: 0, pitch: row.next_multiple_of(256) as u32, rows: rows as u32, depth: 1 };
        let placed = cpu_copy::footprints(&device, &host, &[mip]).unwrap();
        let to = committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, mip.end(), D3D12_RESOURCE_FLAG_NONE).unwrap();
        wait_fence(&up, cpu_copy::record(&up, &host, &to, &placed).unwrap());
        let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: a readback buffer of `mip.end()` bytes, mapped for the read.
        let got = unsafe {
            to.Map(0, None, Some(&mut ptr)).unwrap();
            std::slice::from_raw_parts(ptr.cast::<u8>(), mip.end() as usize)
        };
        for y in 0..rows {
            let at = y * mip.pitch as usize;
            assert_eq!(got[at..at + row], picture[y * row..][..row], "{width}x{height} row {y}");
        }
    }
}
