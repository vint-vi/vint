// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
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

// HDR tests exercise real ten-bit targets on WARP, with no dependency
// on Windows HDR being enabled or on the process-wide boot decision.
fn compose_for(ui_case: UiCase, picture: Picture, transform: Option<[u32; crate::hdr::WORDS]>) -> [[u8; 4]; 4] {
    compose_frame(ui_case, picture, transform, None, true)
}

fn compose_frame(
    ui_case: UiCase,
    picture: Picture,
    transform: Option<[u32; crate::hdr::WORDS]>,
    ev: Option<&str>,
    gameplay: bool,
) -> [[u8; 4]; 4] {
    let pq_base = transform.is_some_and(|words| words[4] != 0);
    let output_format = if transform.is_some() { DXGI_FORMAT_R10G10B10A2_UNORM } else { DXGI_FORMAT_R8G8B8A8_UNORM };
    let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE).expect("the software adapter");
    let queue = Arc::new(DirectQueue::create(device.device()).expect("a direct queue"));
    let frame = FrameHost::new(device.device(), &queue).expect("a frame host");
    let timeline = frame.timeline();
    let dev = device.device();

    // Plane 0: 2x1, left texel red, right texel blue (scaled 4x to 8x4).
    let mut desc = texture_desc(2, 1);
    if pq_base {
        desc.Format = DXGI_FORMAT_R10G10B10A2_UNORM;
    }
    let base = committed(dev, D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COMMON);
    // Plane 1: top half clear, bottom half premultiplied green at alpha 0.5.
    let ui = ui_case.map(|(w, h)| {
        committed(dev, D3D12_HEAP_TYPE_DEFAULT, &texture_desc(u64::from(w), h), D3D12_RESOURCE_STATE_COMMON)
    });
    // The output stands in for a back buffer (`PRESENT` = `COMMON`).
    let mut desc = texture_desc(8, 4);
    desc.Format = output_format;
    let output = committed(dev, D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_PRESENT);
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

    let white = transform.map(|words| f32::from_bits(words[0]));
    let mut composer = Composer::with_exposure(dev, output_format, 1, white, exposure_gain(ev)).expect("a composer");
    composer.transform = transform;
    composer.begin_frame(if pq_base { HostColour::Hdr10 } else { HostColour::Sdr709 }, gameplay);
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
                    Format: output_format,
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
        let raw = unsafe { std::ptr::read(mapped.cast::<u8>().add(at).cast::<[u8; 4]>()) };
        if output_format == DXGI_FORMAT_R10G10B10A2_UNORM {
            let word = u32::from_le_bytes(raw);
            let channel = |shift: u32| ((((word >> shift) & 1023) * 255 + 511) / 1023) as u8;
            [channel(0), channel(10), channel(20), (word >> 30) as u8 * 85]
        } else {
            raw
        }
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

#[test]
fn exposure_accepts_finite_stops_only_and_keeps_neutral_stages_at_zero() {
    assert_eq!(exposure_gain(None), None);
    for ev in ["", "0", "-0.0", "NaN", "inf", "-inf", "2.01", "-2.01", "text", "0,25"] {
        assert_eq!(exposure_gain(Some(ev)), None, "{ev}");
    }
    assert_eq!(exposure_gain(Some("-1.0")), Some(0.5));
    assert_eq!(exposure_gain(Some("+1")), Some(2.0));
    assert_eq!(exposure_gain(Some("-2")), Some(0.25));
    assert_eq!(exposure_gain(Some("+2")), Some(4.0));
    assert!((exposure_gain(Some(" 0.5 ")).unwrap() - std::f32::consts::SQRT_2).abs() < 1e-6);
}

#[test]
fn exposure_is_linear_and_leaves_the_sdr_interface_and_single_plane_untouched() {
    let whole = Picture::whole((OUT_W, OUT_H));
    let ui = Some((8, 4));
    let original = compose_case(ui);
    assert_eq!(compose_frame(ui, whole, None, Some("0"), true), original);
    assert_eq!(compose_frame(ui, whole, None, Some("-1"), false), original);
    assert_eq!(compose_frame(None, whole, None, Some("-1"), true), compose_case(None));
    let dark = compose_frame(ui, whole, None, Some("-1"), true);
    // Half the linear light is 186 in gamma 2.2. Half-covered red falls
    // to 93, while the premultiplied UI green stays 128.
    assert!(near(dark[0], [186, 0, 0, 255]), "{dark:?}");
    assert!(near(dark[3], [93, 128, 0, 255]), "{dark:?}");
    let bright = compose_frame(ui, whole, None, Some("1"), true);
    assert!(near(bright[1], [218, 0, 131, 255]), "{bright:?}");
}

#[test]
fn exposure_precedes_hdr_mapping_and_preserves_ui_white_and_sdr_loading_frames() {
    use enginehook_contract::hdr::{P709_TO_P2020, pq_encode};
    let whole = Picture::whole((OUT_W, OUT_H));
    let ui = Some((8, 4));
    let render = |words, ev| compose_frame(ui, whole, Some(words), ev, true);
    let loading = crate::hdr::constants(203.0, false, true);
    assert_eq!(render(loading, Some("-1")), render(loading, None));
    let mut words = crate::hdr::constants(203.0, true, true);
    assert_eq!(render(words, Some("0.0")), render(words, None));
    let dark = render(words, Some("-1"));
    let code = |nits| (pq_encode(nits) * 255.0).round() as u8;
    assert!(near(dark[0], [code(5000.0), 0, 0, 255]), "{dark:?}");
    let alpha = 128.0 / 255.0;
    let expected = |c: usize| {
        let scene = if c == 0 { 5000.0 } else { 0.0 };
        code(P709_TO_P2020[c][1] * 203.0 * alpha + scene * (1.0 - alpha))
    };
    assert!(near(dark[3], [expected(0), expected(1), expected(2), 255]), "{dark:?}");
    // Half of 10,000 nits still reaches the mapper ceiling. Multiplying
    // after mapping instead would incorrectly reduce it to 300 nits.
    words[1] = 0;
    words[2] = 600.0f32.to_bits();
    words[3] = 203.0f32.to_bits();
    let limited = render(words, Some("-1"));
    assert!(near(limited[0], [code(600.0), 0, 0, 255]), "{limited:?}");
    // On SDR fallback the 0.625/0.375 PQ texel becomes ~309/25 nits.
    // After Rec.709 conversion, half the light and the SDR shoulder,
    // red stays near white while blue drops to 68.
    let fallback = render(crate::hdr::constants(203.0, true, false), Some("-1"));
    assert!(near(fallback[1], [251, 0, 68, 255]), "{fallback:?}");
}

#[test]
fn an_hdr10_output_shows_the_interface_at_the_screens_white() {
    use enginehook_contract::hdr::{P709_TO_P2020, pq_encode};
    for white in [80.0f32, 240.0] {
        let whole = Picture::whole((OUT_W, OUT_H));
        let pixels = compose_for(Some((8, 4)), whole, Some(crate::hdr::constants(white, true, true)));
        assert_base_scaled(pixels);
        // Premultiplied green over full-scale red. Composite absolute
        // light, then PQ encode. Alpha is quantised in the SDR plane.
        let alpha = 128.0 / 255.0;
        let expected = |channel: usize| {
            let ui = P709_TO_P2020[channel][1] * f64::from(white);
            let base = if channel == 0 { 10_000.0 } else { 0.0 };
            (pq_encode(ui * alpha + base * (1.0 - alpha)) * 255.0).round() as u8
        };
        let want = [expected(0), expected(1), expected(2), 255];
        assert!(near(pixels[3], want), "{white} nits: {:?}, expected {want:?}", pixels[3]);
    }
}

#[test]
fn hdr_single_plane_maps_the_scene_and_changes_output_encoding() {
    use enginehook_contract::hdr::{hdr10_codes, pq_encode};
    let whole = Picture::whole((OUT_W, OUT_H));
    let show = |words| compose_for(None, whole, Some(words));
    // No UI. The pass-through stage must leave the original PQ values alone.
    assert_base_scaled(show(crate::hdr::constants(203.0, true, true)));
    let mut words = crate::hdr::constants(203.0, true, true);
    words[1] = 0;
    words[2] = 600.0f32.to_bits();
    words[3] = 203.0f32.to_bits();
    let limited = show(words);
    let ceiling = (pq_encode(600.0) * 255.0).round() as u8;
    assert!(near(limited[0], [ceiling, 0, 0, 255]), "limited {:?}", limited[0]);

    let gamma = show(crate::hdr::constants(203.0, true, false));
    assert!(near(gamma[0], [255, 0, 0, 255]));
    assert!(near(gamma[2], [0, 0, 255, 255]));
    // The mixed PQ texel is no longer the raw code when shown on SDR.
    assert!(!near(gamma[1], [159, 0, 96, 255]), "SDR fallback {:?}", gamma[1]);

    let loading = show(crate::hdr::constants(203.0, false, true));
    let [r, g, b] = hdr10_codes([255, 0, 0], 203.0).map(|v| (u32::from(v) * 255 / 1023) as u8);
    assert!(near(loading[0], [r, g, b, 255]), "SDR to PQ {:?}", loading[0]);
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
