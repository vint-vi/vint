//! The compose on the real default adapter: two synthetic planes composed
//! into an output target, read back, and checked for the scale of plane 0 and
//! the premultiplied blend of plane 1.

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, D3D12_COMMAND_LIST_TYPE_DIRECT,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_HEAP_TYPE_READBACK, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    D3D12_TEXTURE_LAYOUT_UNKNOWN,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;
use windows::core::Interface;

use super::*;
use crate::device::{open, AdapterRequest, DeviceRequirements};
use crate::fence::Submit;
use crate::frame::FrameHost;
use crate::queue::DirectQueue;

fn shape(error: Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } => shape,
        other => panic!("not a named refusal: {other:?}"),
    }
}

#[test]
fn plane_views_are_unorm_or_named() {
    assert_eq!(plane_view_format(DXGI_FORMAT_R8G8B8A8_UNORM).unwrap(), DXGI_FORMAT_R8G8B8A8_UNORM);
    assert_eq!(plane_view_format(DXGI_FORMAT_R8G8B8A8_TYPELESS).unwrap(), DXGI_FORMAT_R8G8B8A8_UNORM);
    assert_eq!(
        shape(plane_view_format(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB).unwrap_err()),
        "present-compose-srgb-unported"
    );
    assert_eq!(shape(plane_view_format(DXGI_FORMAT_UNKNOWN).unwrap_err()), "present-plane-shape");
}

fn texture_desc(width: u64, height: u32) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: width,
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    }
}

fn committed(
    device: &ID3D12Device,
    kind: windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE,
    desc: &D3D12_RESOURCE_DESC,
    state: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: live device and descriptions; the out value is ours.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            desc,
            state,
            None,
            &mut resource,
        )
    }
    .expect("a committed resource");
    resource.expect("a committed resource")
}

/// Clears `rects` of `target` (in `COMMON`) to their colours on `list`.
fn fill(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    heap: &ID3D12DescriptorHeap,
    slot: u32,
    target: &ID3D12Resource,
    rects: &[(RECT, [f32; 4])],
) {
    // SAFETY: live heap and device; the slot is inside the heap.
    let rtv = unsafe {
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
        let start = heap.GetCPUDescriptorHandleForHeapStart();
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + (slot * step) as usize }
    };
    // SAFETY: a recording list, live resources.
    unsafe {
        device.CreateRenderTargetView(target, None, rtv);
        list.ResourceBarrier(&[transition(target, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
        for (rect, colour) in rects {
            list.ClearRenderTargetView(rtv, colour, Some(&[*rect]));
        }
        list.ResourceBarrier(&[transition(target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COMMON)]);
    }
}

const OUT_W: u32 = 8;
const OUT_H: u32 = 4;
const PITCH: u32 = 256;

/// The UI plane of a case: its extent; the bottom half is premultiplied
/// green at alpha 0.5, the top half clear.
type UiCase = Option<(u32, u32)>;

/// Composes the 2x1 red|blue base plane (and the UI plane of `ui`) into an
/// 8x4 output and answers the pixels (0,0), (3,0), (7,0), (0,3).
fn compose_case(ui_case: UiCase) -> [[u8; 4]; 4] {
    compose_at(ui_case, Picture::whole((OUT_W, OUT_H)))
}

fn compose_at(ui_case: UiCase, picture: Picture) -> [[u8; 4]; 4] {
    compose_for(ui_case, picture, None)
}

fn compose_for(ui_case: UiCase, picture: Picture, hdr10_white: Option<f32>) -> [[u8; 4]; 4] {
    let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE).expect("the software adapter");
    let queue = Arc::new(DirectQueue::create(device.device()).expect("a direct queue"));
    let frame = FrameHost::new(device.device(), &queue).expect("a frame host");
    let timeline = frame.timeline();
    let dev = device.device();

    // Plane 0: 2x1, left texel red, right texel blue (scaled 4x to 8x4).
    let base = committed(dev, D3D12_HEAP_TYPE_DEFAULT, &texture_desc(2, 1), D3D12_RESOURCE_STATE_COMMON);
    // Plane 1: top half clear, bottom half premultiplied green at alpha 0.5.
    let ui = ui_case.map(|(w, h)| {
        committed(dev, D3D12_HEAP_TYPE_DEFAULT, &texture_desc(u64::from(w), h), D3D12_RESOURCE_STATE_COMMON)
    });
    // The output stands in for a back buffer (`PRESENT` = `COMMON`).
    let output = committed(dev, D3D12_HEAP_TYPE_DEFAULT, &texture_desc(8, 4), D3D12_RESOURCE_STATE_PRESENT);
    let readback = committed(
        dev,
        D3D12_HEAP_TYPE_READBACK,
        &D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: u64::from(PITCH * OUT_H),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
            ..Default::default()
        },
        D3D12_RESOURCE_STATE_COPY_DEST,
    );

    let composer = Composer::create_for(dev, DXGI_FORMAT_R8G8B8A8_UNORM, 1, hdr10_white).expect("a composer");
    composer.write_target(0, &output).unwrap();
    assert_eq!(shape(composer.write_target(1, &output).unwrap_err()), "present-back-buffer");

    // SAFETY: a live device; objects owned here.
    let allocator: ID3D12CommandAllocator =
        unsafe { dev.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    // SAFETY: as above.
    let list: ID3D12GraphicsCommandList =
        unsafe { dev.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }.unwrap();
    let rtvs = heap(dev, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 2, false).unwrap();
    fill(dev, &list, &rtvs, 0, &base, &[
        (RECT { left: 0, top: 0, right: 1, bottom: 1 }, [1.0, 0.0, 0.0, 1.0]),
        (RECT { left: 1, top: 0, right: 2, bottom: 1 }, [0.0, 0.0, 1.0, 1.0]),
    ]);
    if let (Some(ui), Some((w, h))) = (&ui, ui_case) {
        let (w, h, half) = (w as i32, h as i32, h as i32 / 2);
        fill(dev, &list, &rtvs, 1, ui, &[
            (RECT { left: 0, top: 0, right: w, bottom: half }, [0.0, 0.0, 0.0, 0.0]),
            (RECT { left: 0, top: half, right: w, bottom: h }, [0.0, 0.5, 0.0, 0.5]),
        ]);
    }
    // SAFETY: live resources.
    let base_desc = unsafe { base.GetDesc() };
    // SAFETY: as above.
    let ui_desc = ui.as_ref().map(|ui| unsafe { ui.GetDesc() });
    composer
        .record(
            &list,
            0,
            &output,
            (OUT_W, OUT_H),
            picture,
            ComposePlane { resource: &base, desc: &base_desc },
            ui.as_ref().zip(ui_desc.as_ref()).map(|(resource, desc)| ComposePlane { resource, desc }),
        )
        .expect("the compose records");
    let source = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed, never released (`ManuallyDrop`).
        pResource: unsafe { std::mem::transmute_copy(&output) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    let destination = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: as above.
        pResource: unsafe { std::mem::transmute_copy(&readback) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    Width: OUT_W,
                    Height: OUT_H,
                    Depth: 1,
                    RowPitch: PITCH,
                },
            },
        },
    };
    // SAFETY: a recording list; live resources.
    unsafe {
        list.ResourceBarrier(&[transition(&output, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        list.CopyTextureRegion(&destination, 0, 0, 0, &source, None);
        list.ResourceBarrier(&[transition(&output, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT)]);
        list.Close().unwrap();
    }
    std::mem::forget(source.pResource);
    std::mem::forget(destination.pResource);
    let executable: ID3D12CommandList = list.cast().unwrap();
    let value = timeline.submit(&Submit::Lists(&[Some(executable.clone())]), &mut |_| {}).unwrap();
    timeline.wait_for(value, 5_000).expect("the compose completes");

    let mut mapped = std::ptr::null_mut();
    // SAFETY: a readback buffer whose copy completed.
    unsafe { readback.Map(0, Some(&D3D12_RANGE { Begin: 0, End: (PITCH * OUT_H) as usize }), Some(&mut mapped)) }
        .unwrap();
    let pixel = |x: u32, y: u32| -> [u8; 4] {
        let at = (y * PITCH + x * 4) as usize;
        // SAFETY: inside the mapped buffer.
        unsafe { std::ptr::read(mapped.cast::<u8>().add(at).cast::<[u8; 4]>()) }
    };
    let pixels = [pixel(0, 0), pixel(3, 0), pixel(7, 0), pixel(0, 3)];
    // SAFETY: mapped above.
    unsafe { readback.Unmap(0, None) };
    pixels
}

fn near(got: [u8; 4], want: [u8; 4]) -> bool {
    got.iter().zip(want).all(|(g, w)| (i32::from(*g) - i32::from(w)).abs() <= 2)
}

/// Plane 0 scaled 4x with the bilinear mix inside.
fn assert_base_scaled([left, mid, right, _]: [[u8; 4]; 4]) {
    // Scale: the ends are the two source texels, the inside is the bilinear
    // mix (x = 3: texel coordinate 0.375 -> 62.5 % red, 37.5 % blue).
    assert!(near(left, [255, 0, 0, 255]), "left {left:?}");
    assert!(near(right, [0, 0, 255, 255]), "right {right:?}");
    assert!(near(mid, [159, 0, 96, 255]), "mid {mid:?}");
}

/// The HDR10 stage: plane 0 passes as it is, plane 1 is laid over it as the codes
/// that show its white at the screen's level.
#[test]
fn an_hdr10_output_shows_the_interface_at_the_screens_white() {
    for white in [80.0, 240.0] {
        let whole = Picture { left: 0, top: 0, width: OUT_W, height: OUT_H };
        let pixels = compose_for(Some((8, 4)), whole, Some(white));
        assert_base_scaled(pixels);
        // Green at alpha 0.5 over red.
        let code = enginehook_contract::hdr::hdr10_codes([0, 255, 0], white).map(|c| f32::from(c) / 1023.0 * 0.5 * 255.0);
        let want = [(code[0] + 127.5) as u8, code[1] as u8, code[2] as u8, 255];
        assert!(near(pixels[3], want), "{white} nits: {:?}, not {want:?}", pixels[3]);
    }
}

#[test]
fn two_planes_compose_scaled_and_premultiplied_on_the_real_adapter() {
    // The UI plane at the output extent: sampled texel for texel.
    let pixels = compose_case(Some((8, 4)));
    assert_base_scaled(pixels);
    let left_low = pixels[3];
    // Premultiplied blend: 0.5 green over red = (0.5, 0.5, 0); straight alpha
    // would give (0.5, 0.25, 0).
    assert!(near(left_low, [128, 128, 0, 255]), "left low {left_low:?}");
}

#[test]
fn a_ui_plane_larger_than_the_output_is_downsampled_in_the_same_draw() {
    // The title's shape: the UI plane at 3/2 of the output (4K over 1440p).
    // Output row 3 samples UI rows 4..5 (both green), row 0 rows 0..1 (clear).
    let pixels = compose_case(Some((12, 6)));
    assert_base_scaled(pixels);
    assert!(near(pixels[3], [128, 128, 0, 255]), "left low {:?}", pixels[3]);
}

/// Picture in columns 2 to 5 of 8: black beside it, the planes inside it.
#[test]
fn a_picture_of_another_shape_leaves_black_bars() {
    let [left, inside, right, left_low] =
        compose_at(Some((8, 4)), Picture { left: 2, top: 0, width: 4, height: 4 });
    for bar in [left, right, left_low] {
        assert_eq!(bar, [0, 0, 0, 255]);
    }
    // x = 3: the picture's texel coordinate 0.75, a quarter in from red's middle.
    assert!(near(inside, [191, 0, 64, 255]), "inside {inside:?}");
}

#[test]
fn one_plane_of_another_size_is_scaled_alone() {
    let pixels = compose_case(None);
    assert_base_scaled(pixels);
    assert!(near(pixels[3], [255, 0, 0, 255]), "left low {:?}", pixels[3]);
}
