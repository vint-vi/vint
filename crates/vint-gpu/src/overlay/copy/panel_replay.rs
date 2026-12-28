//! Offscreen replay of the two actual overlay recording paths. Use private
//! panel slots in a dedicated test process, with no title or window.
mod upload_replay;

use super::*;
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
    overlay::{composite, put},
};
use std::time::Duration;

const WIDTH: u32 = 3840;
const HEIGHT: u32 = 2160;
const RGBA: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;

fn isolated_slots() -> std::sync::MutexGuard<'static, ()> {
    static TEST: Mutex<()> = Mutex::new(());
    let guard = TEST.lock().unwrap();
    for place in PLACES {
        let slot = &SLOTS[place as usize];
        *slot.panel.lock().unwrap() = None;
        slot.shown
            .store(false, std::sync::atomic::Ordering::Release);
        *DRAWN[place as usize].lock().unwrap() = None;
    }
    guard
}

fn layout(w: u32, h: u32) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 0,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: RGBA,
            Width: w,
            Height: h,
            Depth: 1,
            RowPitch: (w * 4).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT),
        },
    }
}

fn panel(h: &Host, place: Place, w: u32, height: u32, inset: u32, colour: u32) {
    let dims = layout(w, height);
    let bytes = (dims.Footprint.RowPitch * height) as usize;
    let mask = (w * height) as usize;
    let (buffer, ptr) = h
        .upload_buffer(Pool::Upload, (bytes + mask.next_multiple_of(4)) as u64)
        .unwrap();
    // SAFETY: fill the exact immutable colour and coverage allocation.
    unsafe {
        std::slice::from_raw_parts_mut(ptr.cast::<u32>(), bytes / 4).fill(colour);
        for i in 0..mask.next_multiple_of(4) {
            ptr.add(bytes + i).write((i * 17) as u8);
        }
        buffer.Unmap(0, None);
    }
    let number = put(
        place,
        Panel {
            columns: 1,
            rows: vec![],
        },
        Surface::Panel,
    );
    *DRAWN[place as usize].lock().unwrap() = Some(Drawn {
        surface: Surface::Panel,
        instance: number,
        entered: Instant::now() - Duration::from_secs(1),
        previous: None,
        composite: true,
        scratch: Default::default(),
        output: (WIDTH, HEIGHT, RGBA.0, 0),
        buffer: Some((buffer, dims)),
        number,
        inset,
        runs: Vec::new(),
    });
}

fn scene_pixel(i: u32) -> u32 {
    i.wrapping_mul(0x9e37_79b1) ^ (i >> 6)
}

fn compare(h: &Host, source_format: DXGI_FORMAT, opaque_first: bool) {
    let dst = D3D12_RESOURCE_STATE_COPY_DEST;
    let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
    let texture = |format| {
        crate::framegen::texture(
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: WIDTH.into(),
                Height: HEIGHT,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            },
            dst,
        )
        .unwrap()
    };
    let source = texture(source_format);
    let back = texture(RGBA);
    let pixels = (WIDTH * HEIGHT) as usize;
    let (buffer, ptr) = h.upload_buffer(Pool::Upload, (pixels * 4) as u64).unwrap();
    let command = h.new_list().unwrap();
    let l = &command.list;
    assert!(composite::source_matches(
        &source,
        &back,
        RGBA,
        [WIDTH, HEIGHT]
    ));
    assert!(!composite::source_matches(
        &back,
        &back,
        RGBA,
        [WIDTH, HEIGHT]
    ));
    assert!(!composite::source_matches(
        &source,
        &back,
        RGBA,
        [2560, 1440]
    ));
    // SAFETY: RGBA8 rows are pitch aligned. The upload, both textures,
    // both sets of scratch leases and readbacks outlive synchronous execution.
    unsafe {
        for i in 0..pixels {
            ptr.cast::<u32>().add(i).write(scene_pixel(i as u32));
        }
        buffer.Unmap(0, None);
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: layout(WIDTH, HEIGHT),
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&source),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        l.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        l.ResourceBarrier(&[transition(&source, dst, src)]);
        let mut holds = Vec::new();
        let read = [false, true].map(|native| {
            l.CopyResource(&back, &source);
            let panels = if native {
                record_present(h, &command, &back, RGBA, WIDTH, HEIGHT, Some(&source))
            } else {
                record(h, l, &back, RGBA, WIDTH, HEIGHT)
            }
            .unwrap();
            assert_eq!(panels.len(), 2);
            assert_eq!(panels[0].1.is_some(), !opaque_first);
            assert!(panels[1].1.is_some());
            assert_eq!(command.kept_for_test(&source), native && !opaque_first);
            holds.push(panels);
            l.ResourceBarrier(&[transition(&back, dst, src)]);
            let (result, footprint) = crate::capture::read_back(&h.device, l, &back).unwrap();
            assert_eq!(footprint.Footprint.RowPitch, WIDTH * 4);
            l.ResourceBarrier(&[transition(&back, src, dst)]);
            result
        });
        command.close();
        assert_eq!(h.log_messages(), None);
        h.execute(&[&command]);
        h.device.GetDeviceRemovedReason().unwrap();
        let [before, after] = read.each_ref().map(|b| {
            let mut p = std::ptr::null_mut();
            b.Map(0, None, Some(&mut p)).unwrap();
            std::slice::from_raw_parts(p.cast::<u32>(), pixels)
        });
        let mut changed = 0;
        for (i, (&a, &b)) in before.iter().zip(after).enumerate() {
            assert_eq!(a, b, "panel pixel {i}");
            changed += usize::from(a != scene_pixel(i as u32));
        }
        assert!(
            changed > 100_000 && changed < 200_000,
            "panel coverage {changed}"
        );
        for b in &read {
            b.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        }
    }
}

#[test]
#[ignore = "D3D12, isolated process, VINT_NATIVE_PANEL_SOURCE=1"]
fn native_panel_source_bitwise() {
    let _slots = isolated_slots();
    assert!(composite::source_enabled());
    let h = host().unwrap();
    // Two overlapping rectangles, odd extents and partial byte masks.
    panel(h, Place::Corner, 453, 293, 1781, 0xff99_1155);
    panel(h, Place::Top, 361, 315, 1777, 0xff22_88aa);
    for format in [
        RGBA,
        DXGI_FORMAT_R8G8B8A8_TYPELESS,
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
    ] {
        compare(h, format, false);
    }
    DRAWN[Place::Corner as usize]
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .composite = false;
    compare(h, RGBA, true);
    eprintln!("4K panel source matched 3 RGBA8 views and overlapping opaque fallback");
}
