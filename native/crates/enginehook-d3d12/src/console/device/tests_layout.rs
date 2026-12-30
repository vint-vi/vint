//! Slot `0xC8` tests: the 0x88 descriptor head decodes into the portable
//! description, the answer is [`Layout::new`]'s console size, and every shape
//! the decode cannot name stops by its own name.

use super::*;
use super::tests::*;
use enginehook_contract::texture::{Desc, Dimension, Layout, Swizzle};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_ALLOCATION_INFO, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION,
    D3D12_RESOURCE_FLAGS, D3D12_TEXTURE_LAYOUT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

/// The descriptor writes for a 2D `R8G8B8A8_UNORM` (28) texture in the 64 KB
/// standard swizzle (`0x109`).
fn built(width: u64, height: u32, mips: u16, format: i32, layout: i32) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION(3),
        Alignment: 0,
        Width: width,
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: mips,
        Format: DXGI_FORMAT(format),
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT(layout),
        Flags: D3D12_RESOURCE_FLAGS(0),
    }
}

#[test]
fn the_descriptor_head_is_the_portable_description() {
    let desc = console_desc(&built(256, 128, 9, 28, 0x109)).expect("a named shape");
    assert_eq!(
        desc,
        Desc {
            dimension: Dimension::Tex2d,
            width: 256,
            height: 128,
            depth: 1,
            mips: 9,
            element_bytes: 4,
            block: 1,
            samples: 1,
            swizzle: Swizzle::SW_64KB_S,
        }
    );
    // A block format (BC1 = 71) carries its block bytes and edge.
    let bc = console_desc(&built(64, 64, 1, 71, 0x105)).expect("a named shape");
    assert_eq!((bc.element_bytes, bc.block, bc.swizzle), (8, 4, Swizzle::SW_4KB_S));
    // The linear word is the console's linear mode.
    let linear = console_desc(&built(64, 1, 1, 28, 1)).expect("a named shape");
    assert_eq!(linear.swizzle, Swizzle::LINEAR);
}

#[test]
fn the_answer_is_the_console_layout_size() {
    for (width, height, mips, format, layout) in [
        (256, 128, 9, 28, 0x109),
        (1920, 1080, 1, 28, 0x11b),
        (128, 128, 8, 71, 0x105),
        (64, 64, 1, 10, 0x100),
    ] {
        let desc = built(width, height, mips, format, layout);
        let image = console_image(&desc).expect("a named shape");
        let expected = Layout::new(&console_desc(&desc).unwrap()).unwrap();
        assert_eq!(image.size, expected.size, "{width}x{height} {layout:#x}");
        assert_eq!(image.alignment, expected.alignment);
        assert!(image.size >= width * u64::from(height) / 16);
    }
}

#[test]
fn every_unnamed_shape_is_refused_by_name() {
    let mut buffer = built(256, 1, 1, 0, 1);
    buffer.Dimension = D3D12_RESOURCE_DIMENSION(1);
    let mut aligned = built(64, 64, 1, 28, 0x109);
    aligned.Alignment = 0x10000;
    let mut quality = built(64, 64, 1, 28, 0x109);
    quality.SampleDesc.Quality = 1;
    for (desc, shape) in [
        (buffer, "allocation-info-dimension"),
        (aligned, "allocation-info-alignment"),
        (built(1 << 40, 64, 1, 28, 0x109), "allocation-info-extent"),
        (built(64, 64, 0, 28, 0x109), "allocation-info-mips"),
        (quality, "allocation-info-sample-quality"),
        (built(64, 64, 1, 1, 0x109), "allocation-info-format"),
        (built(64, 64, 1, 28, 2), "allocation-info-layout"),
        (built(64, 64, 1, 28, 0x209), "allocation-info-layout"),
        (built(64, 64, 1, 28, 0x1ff), "allocation-info-layout-invalid"),
        (built(1 << 15, 64, 1, 28, 0x109), "allocation-info-layout-invalid"),
    ] {
        assert_eq!(console_image(&desc), Err(shape));
    }
    // Layout 0 (driver's choice) of a sampled 2D texture is the suggested SW_4KB_S.
    let sw_4kb_s = (0x100 | enginehook_contract::texture::Swizzle::SW_4KB_S.0) as i32;
    assert_eq!(console_image(&built(64, 64, 1, 28, 0)), console_image(&built(64, 64, 1, 28, sw_4kb_s)));
    // The engine's 4 KiB small-placement probe gets the same image as 0.
    for layout in [0, 0x100, 0x105, 0x109] {
        let mut probe = built(64, 64, 1, 28, layout);
        probe.Alignment = 4096;
        assert_eq!(console_image(&probe), console_image(&built(64, 64, 1, 28, layout)));
    }
}

#[test]
fn the_call_arguments_are_one_description_on_the_one_node() {
    let desc = built(64, 64, 1, 28, 0x109);
    assert_eq!(allocation_info_args(0, 1, &desc), Ok(()));
    assert_eq!(allocation_info_args(1, 1, &desc), Ok(()));
    assert_eq!(allocation_info_args(2, 1, &desc), Err("allocation-info-node-mask"));
    assert_eq!(allocation_info_args(1, 2, &desc), Err("allocation-info-count"));
    assert_eq!(allocation_info_args(1, 1, std::ptr::null()), Err("allocation-info-desc"));
}

#[test]
fn the_slot_is_installed_and_no_longer_a_stop() {
    assert_eq!(refusal_name(slot::RESOURCE_ALLOCATION_INFO), None);
    assert_eq!(
        entry(slot::RESOURCE_ALLOCATION_INFO),
        resource_allocation_info as *const ()
    );
}

#[test]
fn the_slot_writes_the_answer_and_returns_the_result_buffer() {
    let (_device, console) = console_on_host();
    let desc = built(256, 128, 9, 28, 0x109);
    let mut out = D3D12_RESOURCE_ALLOCATION_INFO::default();
    let returned = resource_allocation_info_body(&mut out, console, 1, 1, &desc);
    assert_eq!(returned, &mut out as *mut _);
    let expected = console_image(&desc).unwrap();
    assert_eq!((out.SizeInBytes, out.Alignment), (expected.size, expected.alignment));
    let text = stopped(move || {
        let mut out = D3D12_RESOURCE_ALLOCATION_INFO::default();
        resource_allocation_info_body(&mut out, console, 1, 1, &built(64, 64, 1, 28, 2));
    });
    assert!(text.contains("allocation-info-layout"), "{text}");
    object::release_boxed::<ConsoleDevice>(console);
}

#[test]
fn the_slot_stops_by_name_before_any_read() {
    let desc = built(64, 64, 1, 28, 0x109);
    let text = stopped(move || {
        resource_allocation_info_body(std::ptr::null_mut(), std::ptr::null(), 1, 1, &desc);
    });
    assert!(text.contains("allocation-info-out"), "{text}");
    let text = stopped(move || {
        let mut out = D3D12_RESOURCE_ALLOCATION_INFO::default();
        resource_allocation_info_body(&mut out, std::ptr::null(), 1, 1, &desc);
    });
    assert!(text.contains("console-device"), "{text}");
}
