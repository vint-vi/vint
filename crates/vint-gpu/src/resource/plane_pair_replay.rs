//! Compare the real copy-plus-draw and paired exits, including the
//! published D24 and S8 planes. No game data or swap chain.
use super::{HostTexture, ResourceDesc, TWINS, Twin, twin_texture};
use crate::{
    barriers::{ACCESS_COPY_SOURCE, LAYOUT_COMMON, WHOLE, around, record_textures},
    host::{Host, host, transition},
    hostmem::Pool,
};
use std::sync::{Arc, atomic::Ordering::Relaxed};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const WIDTH: usize = 3840;
const HEIGHT: usize = 2160;
const PIXELS: usize = WIDTH * HEIGHT;

fn image(texture: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed only through the recording call.
        pResource: unsafe { std::mem::transmute_copy(texture) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: index,
        },
    }
}

fn buffer(
    b: &ID3D12Resource,
    fp: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: borrowed only through the recording call.
        pResource: unsafe { std::mem::transmute_copy(b) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: fp,
        },
    }
}

fn stencil(i: usize) -> u8 {
    (i.wrapping_mul(37) ^ (i >> 11)) as u8
}

fn draw(h: &Host, paired: bool) -> Vec<u32> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: WIDTH as u64,
        Height: HEIGHT as u32,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R24G8_TYPELESS,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
        ..Default::default()
    };
    let target = crate::framegen::texture(&desc, D3D12_RESOURCE_STATE_COMMON).unwrap();
    let title = ResourceDesc {
        dimension: desc.Dimension.0 as u32,
        alignment: 0,
        width: desc.Width,
        height: desc.Height,
        depth_or_array_size: 1,
        mip_levels: 1,
        format: 118,
        sample_count: 1,
        sample_quality: 0,
        layout: 0,
        flags: 6,
    };
    let twin = twin_texture(&title, &target).unwrap();
    let depth = Arc::new(HostTexture::new(target, LAYOUT_COMMON));
    if !paired {
        // Exercise the ordinary recording path when the private heap was
        // unavailable, without mutating the environment between commands.
        assert!(twin.pair_views.set(None).is_ok());
    }
    let command = h.new_list().unwrap();
    let l = &command.list;
    let (upload, ptr) = h.upload_buffer(Pool::Upload, (3 * PIXELS) as u64).unwrap();
    let steps = twin.plane.as_ref().unwrap();
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let dest = D3D12_RESOURCE_STATE_COPY_DEST;
    // SAFETY: two aligned images at distinct offsets in one allocation.
    // The first covers every 16-bit class, including the rounding edges.
    unsafe {
        for i in 0..PIXELS {
            ptr.cast::<u16>().add(i).write(i as u16);
            ptr.add(2 * PIXELS + i).write(stencil(i));
        }
        upload.Unmap(0, None);
        for (source, offset, bytes) in [(steps, 0, 2), (&twin.colour, 2 * PIXELS, 1)] {
            let t = &source.texture;
            let fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: offset as u64,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: t.GetDesc().Format,
                    Width: WIDTH as u32,
                    Height: HEIGHT as u32,
                    Depth: 1,
                    RowPitch: (WIDTH * bytes) as u32,
                },
            };
            l.ResourceBarrier(&[transition(t, uav, dest)]);
            l.CopyTextureRegion(&image(t, 0), 0, 0, 0, &buffer(&upload, fp), None);
            l.ResourceBarrier(&[transition(t, dest, uav)]);
        }
    }
    let copies = TWINS[2].load(Relaxed);
    command.twin_out(&depth, &twin, WHOLE);
    assert!(command.pass_state_left());
    assert!(!command.pass_state_left());
    assert_eq!(TWINS[2].load(Relaxed) - copies, u64::from(!paired));
    assert_eq!(twin.pair_views.get().is_some_and(Option::is_some), paired);

    let mut footprints = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2];
    let mut rows = [0; 2];
    let mut size = 0;
    // SAFETY: exactly two subresources and two footprint and row slots.
    unsafe {
        h.device.GetCopyableFootprints(
            &desc,
            0,
            2,
            0,
            Some(footprints.as_mut_ptr()),
            None,
            Some(rows.as_mut_ptr()),
            Some(&mut size),
        );
    }
    assert_eq!(rows[0], (4 * WIDTH) as u64);
    assert!([WIDTH as u64, rows[0]].contains(&rows[1]));
    let readback = h.read_back_buffer(Pool::ReadBack, size).unwrap();
    let [to, back] = around(&depth.texture, WHOLE, LAYOUT_COMMON, ACCESS_COPY_SOURCE);
    record_textures(l, &[to]);
    for (i, fp) in footprints.iter().enumerate() {
        // SAFETY: full planes at the device's own layout and offsets.
        unsafe {
            l.CopyTextureRegion(
                &buffer(&readback, *fp),
                0,
                0,
                0,
                &image(&depth.texture, i as u32),
                None,
            );
        }
    }
    record_textures(l, &[back]);
    command.close();
    assert_eq!(h.log_messages(), None);
    // The list alone now holds the twin and its private SRV heap.
    let held = Arc::downgrade(&twin);
    drop(twin);
    assert!(held.upgrade().is_some());
    h.execute(&[&command]);
    assert_eq!(h.log_messages(), None);
    if paired {
        time_exits(h, &depth, &held.upgrade().unwrap());
    }
    // SAFETY: the command has completed. Ignore padding and undefined
    // channels in the device's planar representation.
    unsafe {
        h.device.GetDeviceRemovedReason().unwrap();
        let mut mapped = std::ptr::null_mut();
        readback.Map(0, None, Some(&mut mapped)).unwrap();
        let mut pixels = Vec::with_capacity(PIXELS);
        for i in 0..PIXELS {
            let row = |fp: D3D12_PLACED_SUBRESOURCE_FOOTPRINT| {
                mapped
                    .cast::<u8>()
                    .add(fp.Offset as usize + i / WIDTH * fp.Footprint.RowPitch as usize)
            };
            let x = i % WIDTH;
            let class = row(footprints[0]).cast::<u32>().add(x).read() & 0xff_ffff;
            let s = row(footprints[1]);
            let mask = if rows[1] == WIDTH as u64 {
                s.add(x).read()
            } else {
                (s.cast::<u32>().add(x).read() >> 24) as u8
            };
            assert_eq!(mask, stencil(i), "mask {i}");
            pixels.push(class | (u32::from(mask) << 24));
        }
        readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        assert_eq!(pixels[0] & 0xff_ffff, 0);
        assert_eq!(pixels[65535] & 0xff_ffff, 0xff_ffff);
        pixels
    }
}

// Reuse the exact same two inputs and DSV for alternating ABBA blocks.
// The 68 ordinary passes stay below the stock 256-entry descriptor ring.
// Retain the single-exit readback above for the correctness comparison.
fn time_exits(h: &Host, depth: &Arc<HostTexture>, twin: &Arc<Twin>) {
    const BLOCKS: usize = 34;
    const STAMPS: u32 = (BLOCKS * 4 + 1) as u32;
    let (_, hz) = h.queue_clock(crate::queues::GRAPHICS).unwrap();
    let command = h.new_list().unwrap();
    let l = &command.list;
    let out = h
        .read_back_buffer(Pool::ReadBack, u64::from(STAMPS) * 8)
        .unwrap();
    let mut queries: Option<ID3D12QueryHeap> = None;
    // SAFETY: one more timestamp than draws, all resolved to the fully
    // sized readback on the same list. The queue finishes before Map.
    unsafe {
        h.device
            .CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: STAMPS,
                    NodeMask: 0,
                },
                &mut queries,
            )
            .unwrap();
        let queries = queries.unwrap();
        let kind = D3D12_QUERY_TYPE_TIMESTAMP;
        let copies = TWINS[2].load(Relaxed);
        l.EndQuery(&queries, kind, 0);
        for i in 0..STAMPS - 1 {
            if matches!(i % 4, 0 | 3) {
                command.twin_out_copy(depth, twin, WHOLE);
            } else {
                command.twin_out(depth, twin, WHOLE);
            }
            assert!(command.pass_state_left());
            l.EndQuery(&queries, kind, i + 1);
        }
        assert_eq!(TWINS[2].load(Relaxed) - copies, (BLOCKS * 2) as u64);
        l.ResolveQueryData(&queries, kind, 0, STAMPS, &out, 0);
        command.close();
        assert_eq!(h.log_messages(), None);
        h.execute(&[&command]);
        assert_eq!(h.log_messages(), None);
        h.device.GetDeviceRemovedReason().unwrap();
        let mut p = std::ptr::null_mut();
        out.Map(0, None, Some(&mut p)).unwrap();
        let stamps = std::slice::from_raw_parts(p.cast::<u64>(), STAMPS as usize);
        let mut times = [Vec::new(), Vec::new()];
        for (i, pair) in stamps.windows(2).enumerate().skip(8) {
            let arm = usize::from(matches!(i % 4, 1 | 2));
            times[arm].push((pair[1] - pair[0]) as f64 * 1000. / hz as f64);
        }
        out.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        for (arm, mut rows) in ["copy", "paired"].into_iter().zip(times) {
            rows.sort_by(f64::total_cmp);
            let n = rows.len();
            eprintln!(
                "4K stencil exit {arm}, {n} marks, mean {:.5} ms, median {:.5} ms",
                rows.iter().sum::<f64>() / n as f64,
                (rows[n / 2 - 1] + rows[n / 2]) * 0.5
            );
        }
    }
}

#[test]
#[ignore = "D3D12, isolated process, VINT_NATIVE_PLANE_PAIR=1"]
fn native_plane_pair_bitwise() {
    assert_eq!(std::env::var("VINT_NATIVE_PLANE_PAIR").as_deref(), Ok("1"));
    let h = host().unwrap();
    let control = draw(h, false);
    let paired = draw(h, true);
    for (i, (a, b)) in control.iter().zip(&paired).enumerate() {
        assert_eq!(a, b, "D24S8 pixel {i}");
    }
    eprintln!("paired D24S8 draw matched {PIXELS} texels and all 65536 class steps");
}
