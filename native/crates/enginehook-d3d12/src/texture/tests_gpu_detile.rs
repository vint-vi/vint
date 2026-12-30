//! The GPU detile against the contract's CPU walk, on WARP only (never the
//! real GPU: hardware tests are run by hand, serially): synthetic linear
//! content is tiled by the CPU walk, placed in a buffer at an offset,
//! detiled by the compute pass into a texture and read back; every row must
//! equal the linear source (the same check as the CPU load's test).

use enginehook_contract::plan::Dimension;
use enginehook_contract::texture::{Placement, Swizzle};
#[cfg(feature = "test-debug-layer")]
use windows::Win32::Graphics::Direct3D12::{CLSID_D3D12Debug, ID3D12Debug1};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_MESSAGE, ID3D12InfoQueue, D3D12_HEAP_TYPE_UPLOAD, D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ,
    ID3D12Device, 
};

use super::super::tests_detile::{allocator_on, assert_reads_back, content, plan};
use super::*;
use crate::resource::buffer::committed_buffer;
use crate::resource::tests::{bound_uploader, wait_fence};
use crate::texture::create_texture;

/// The process's one WARP device on the shipped Agility runtime (enhanced
/// barriers). Shared and never released: tests that each made and dropped a
/// device factory at the same time crashed inside the runtime.
pub(crate) fn warp_device() -> ID3D12Device {
    static DEVICE: std::sync::OnceLock<ID3D12Device> = std::sync::OnceLock::new();
    DEVICE.get_or_init(create_warp_device).clone()
}

/// A software device of the caller's own (a new device factory each time).
pub(crate) fn create_warp_device() -> ID3D12Device {
    let open = enginehook_contract::test_card::warp().shipped(env!("AGILITY_TEST_DIR"));
    // By hand (`--features test-debug-layer`): the debug layer, with its checks
    // of what the shaders read too.
    if cfg!(feature = "test-debug-layer") { open.gpu_validation() } else { open }.device()
}

/// Prints what the debug layer said so far, when the device has one.
pub(crate) fn print_debug_messages(device: &ID3D12Device) {
    let Ok(queue) = windows::core::Interface::cast::<ID3D12InfoQueue>(device) else { return };
    // SAFETY: each message is read into a buffer of the size the queue answers.
    unsafe {
        let count = queue.GetNumStoredMessages();
        eprintln!("debug layer: {count} messages");
        for n in 0..count {
            let mut size = 0usize;
            if queue.GetMessage(n, None, &raw mut size).is_err() && size == 0 {
                continue;
            }
            let mut bytes = vec![0u64; size.div_ceil(8)];
            let message = bytes.as_mut_ptr().cast::<D3D12_MESSAGE>();
            if queue.GetMessage(n, Some(message), &raw mut size).is_ok() {
                let message = &*message;
                let text = std::slice::from_raw_parts(message.pDescription, message.DescriptionByteLength.saturating_sub(1));
                eprintln!("  severity {} id {}: {}", message.Severity.0, message.ID.0, String::from_utf8_lossy(text));
            }
        }
        queue.ClearStoredMessages();
    }
}

/// An upload buffer holding `bytes` at `offset`.
fn source_buffer(device: &ID3D12Device, bytes: &[u8], offset: usize) -> ID3D12Resource {
    let size = (offset + bytes.len()) as u64;
    let buffer = committed_buffer(device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, size, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: an upload buffer of `size` bytes, mapped for the write.
    unsafe {
        buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut ptr)).unwrap();
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>().add(offset), bytes.len());
        buffer.Unmap(0, None);
    }
    buffer
}

#[test]
fn gpu_detile_reads_back_as_the_linear_source_on_warp() {
    let device = warp_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let cases = [
        // RGBA8 2D, full chain with tail mips, the resource-file mode.
        plan(Dimension::Texture2D, (300, 200, 1, 9), 28, Swizzle::SW_4KB_S),
        // RGBA8 array.
        plan(Dimension::Texture2D, (128, 64, 3, 7), 28, Swizzle::SW_64KB_D),
        // BC1 cube (8-byte blocks).
        plan(Dimension::Texture2D, (64, 64, 6, 7), 71, Swizzle::SW_4KB_S),
        // BC7 2D (16-byte blocks).
        plan(Dimension::Texture2D, (256, 128, 1, 9), 98, Swizzle::SW_4KB_S),
        // RGBA8 volume with mips.
        plan(Dimension::Texture3D, (32, 16, 8, 3), 28, Swizzle::SW_4KB_S),
        // Linear console image.
        plan(Dimension::Texture2D, (100, 60, 2, 4), 28, Swizzle::LINEAR),
        // 1-byte elements (R8), odd width: the gathered dword path.
        plan(Dimension::Texture2D, (37, 21, 1, 3), 61, Swizzle::SW_4KB_S),
        // 2-byte elements (R16).
        plan(Dimension::Texture2D, (45, 19, 1, 2), 56, Swizzle::SW_64KB_S),
    ];
    for p in &cases {
        let host = create_texture(&allocator, p).unwrap();
        let (linear, tiled) = content(p);
        let offset = 0x300;
        let source = source_buffer(&device, &tiled, offset);
        let value = upload_texture_from_buffer(&up, &allocator, &host, p, &source, offset as u64, tiled.len() as u64)
            .unwrap_or_else(|r| panic!("format {} refused: {}", p.format, r.name()));
        assert!(host.has_content());
        wait_fence(&up, value);
        assert_reads_back(&up, &host, &linear);
    }
}

#[test]
fn gpu_detile_check_is_not_vacuous() {
    let device = warp_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let p = plan(Dimension::Texture2D, (64, 32, 1, 1), 28, Swizzle::SW_4KB_S);
    let host = create_texture(&allocator, &p).unwrap();
    let (linear, tiled) = content(&p);
    // The image one dword later: every texel's bytes are wrong.
    let mut shifted = vec![0u8; 4];
    shifted.extend_from_slice(&tiled);
    let source = source_buffer(&device, &shifted, 0);
    let value = upload_texture_from_buffer(&up, &allocator, &host, &p, &source, 0, tiled.len() as u64).unwrap();
    wait_fence(&up, value);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| assert_reads_back(&up, &host, &linear)));
    assert!(caught.is_err(), "a wrong source must not read back as the linear image");
}

#[test]
fn gpu_detile_refusals_are_named() {
    let device = warp_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let p = plan(Dimension::Texture2D, (64, 64, 1, 7), 28, Swizzle::SW_4KB_S);
    let host = create_texture(&allocator, &p).unwrap();
    let (_, tiled) = content(&p);
    let source = source_buffer(&device, &tiled, 0);
    let short = upload_texture_from_buffer(&up, &allocator, &host, &p, &source, 0, tiled.len() as u64 - 1);
    assert_eq!(short.unwrap_err(), SOURCE_RANGE, "shorter than the console image");
    let past = upload_texture_from_buffer(&up, &allocator, &host, &p, &source, 4, tiled.len() as u64);
    assert_eq!(past.unwrap_err(), SOURCE_RANGE, "past the buffer's end");
    let unaligned = upload_texture_from_buffer(&up, &allocator, &host, &p, &source, 2, 16);
    assert_eq!(unaligned.unwrap_err(), SOURCE_RANGE, "a root view starts on a dword");
    assert!(!host.has_content(), "a refusal records nothing");
}

#[test]
fn dispatch_constants_follow_the_walk() {
    let p = plan(Dimension::Texture2D, (37, 21, 1, 3), 61, Swizzle::SW_4KB_S);
    let layout = console_layout(&p).unwrap();
    let params = layout.detile_params(0, 0).unwrap();
    let placement = Placement { offset: 512, row_pitch: 256, depth_pitch: 256 * 21 };
    let d = dispatch(&params, layout.pattern_tables(), &placement).unwrap();
    assert_eq!(d.constants[1], 1, "element bytes");
    assert_eq!(d.constants[19], 10, "ceil(37 / 4) dwords per row");
    assert_eq!(d.groups, [1, 21, 1]);
    let tight = Placement { offset: 0, row_pitch: 36, depth_pitch: 36 * 21 };
    assert_eq!(dispatch(&params, layout.pattern_tables(), &tight).unwrap_err(), TextureRefusal::Footprint.refusal(), "a dword past the row pitch");
    let (y, z) = table_offsets(layout.pattern_tables());
    assert_eq!(y as usize, layout.pattern_tables()[0].len());
    assert_eq!(z as usize, y as usize + layout.pattern_tables()[1].len());
    assert_eq!(table_bytes([&[], &[], &[]]).len(), 4, "a linear layout still names one dword");
}

#[test]
fn the_scratch_holds_the_last_whole_dword() {
    // The two sizes GPU-based validation named: a last row of one byte.
    for (span, bytes) in [(130_561, 130_564), (349_185, 349_188), (4, 4), (65_536, 65_536)] {
        assert_eq!(scratch_bytes(span), bytes);
    }
}
