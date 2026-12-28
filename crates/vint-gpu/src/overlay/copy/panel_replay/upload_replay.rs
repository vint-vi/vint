//! Compare actual expanded HUD refreshes under the two upload policies.
//! Use synthetic pixels only, with no title, swap chain or display.
use super::*;
use crate::overlay::{Band, Row, Span, Tone};

fn expanded() -> Panel {
    Panel {
        columns: 38,
        rows: (0..32)
            .map(|i| Row {
                band: Band::Plain,
                spans: vec![Span {
                    column: i % 4,
                    text: format!("GPU  {i}  Frame time"),
                    tone: Tone::Value,
                }],
            })
            .collect(),
    }
}

fn texture() -> ID3D12Resource {
    crate::framegen::texture(
        &D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: WIDTH.into(),
            Height: HEIGHT,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: RGBA,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        },
        D3D12_RESOURCE_STATE_COPY_DEST,
    )
    .unwrap()
}

fn heap(resource: &ID3D12Resource) -> D3D12_HEAP_TYPE {
    let mut desc = D3D12_HEAP_PROPERTIES::default();
    // SAFETY: the resource and its heap are live.
    unsafe { resource.GetHeapProperties(Some(&mut desc), None).unwrap() };
    desc.Type
}

type Cached = (ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT);

#[test]
#[ignore = "D3D12, isolated process, VINT_NATIVE_PANEL_UPLOAD=1"]
fn native_panel_upload_bitwise() {
    let _slots = isolated_slots();
    assert!(upload::enabled());
    let h = host().unwrap();
    let source = texture();
    let back = texture();
    let pixels = (WIDTH * HEIGHT) as usize;
    let dst = D3D12_RESOURCE_STATE_COPY_DEST;
    let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
    let copy = h.new_list().unwrap();
    let l = &copy.list;
    let (data, ptr) = h.upload_buffer(Pool::Upload, (pixels * 4) as u64).unwrap();
    // SAFETY: aligned RGBA rows. Hold both textures, all versions of the
    // panel and every scratch lease through completion of this list.
    unsafe {
        for i in 0..pixels {
            ptr.cast::<u32>().add(i).write(scene_pixel(i as u32));
        }
        data.Unmap(0, None);
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&data),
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
        // Prime the visibility slot then freeze the entrance animation.
        put(Place::Corner, expanded(), Surface::Hud(2));
        l.CopyResource(&back, &source);
        let warmup = record(h, l, &back, RGBA, WIDTH, HEIGHT).unwrap();
        let slot = &DRAWN[Place::Corner as usize];
        slot.lock().unwrap().as_mut().unwrap().entered = Instant::now() - Duration::from_secs(1);
        let mut holds = vec![warmup];
        let mut cached = Vec::new();
        let read = [false, true].map(|local| {
            put(Place::Corner, expanded(), Surface::Hud(2));
            l.CopyResource(&back, &source);
            let receipt = record_present(
                h,
                &copy,
                &back,
                RGBA,
                WIDTH,
                HEIGHT,
                local.then_some(&source),
            )
            .unwrap();
            assert_eq!(receipt.len(), 1);
            assert!(receipt[0].1.is_some());
            let panel = slot
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .buffer
                .clone()
                .unwrap();
            assert_eq!(receipt[0].0, panel.0);
            assert_ne!(holds.last().unwrap()[0].0, panel.0);
            cached.push(panel);
            holds.push(receipt);
            l.ResourceBarrier(&[transition(&back, dst, src)]);
            let (out, _) = crate::capture::read_back(&h.device, l, &back).unwrap();
            l.ResourceBarrier(&[transition(&back, src, dst)]);
            out
        });
        copy.close();
        assert_eq!(h.log_messages(), None);
        h.execute(&[&copy]);
        assert_eq!(h.log_messages(), None);
        h.device.GetDeviceRemovedReason().unwrap();
        let [a, b] = read.each_ref().map(|r| {
            let mut p = std::ptr::null_mut();
            r.Map(0, None, Some(&mut p)).unwrap();
            std::slice::from_raw_parts(p.cast::<u32>(), pixels)
        });
        let mut changed = 0;
        for i in 0..pixels {
            assert_eq!(a[i], b[i], "expanded HUD pixel {i}");
            changed += usize::from(a[i] != scene_pixel(i as u32));
        }
        assert!(changed > 100_000 && changed < pixels / 2);
        for r in &read {
            r.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        }
        drop(holds);
        let f = cached[0].1.Footprint;
        assert_eq!(heap(&cached[0].0), D3D12_HEAP_TYPE_UPLOAD);
        let used = heap(&cached[1].0);
        eprintln!(
            "4K frames matched bitwise for a {}x{} expanded HUD, {changed} changed pixels, heap {used:?}",
            f.Width, f.Height
        );
        if used == D3D12_HEAP_TYPE_GPU_UPLOAD {
            timings(h, &source, &back, &cached);
        } else {
            assert_eq!(used, D3D12_HEAP_TYPE_UPLOAD);
            eprintln!("System upload fallback, no GPU_UPLOAD timings");
        }
    }
}

// Alternate ABBA and BAAB on the same 4K texture and stabilized panel.
// Capture the entire copy, panel composition and target transitions. Reuse
// scratch only after a block completes, just as for retired presentations.
fn timings(h: &Host, source: &ID3D12Resource, back: &ID3D12Resource, cached: &[Cached]) {
    let (_, hz) = h.queue_clock(crate::queues::GRAPHICS).unwrap();
    let mut heap: Option<ID3D12QueryHeap> = None;
    let read = h.read_back_buffer(Pool::ReadBack, 5 * 8).unwrap();
    let kind = D3D12_QUERY_TYPE_TIMESTAMP;
    let dst = D3D12_RESOURCE_STATE_COPY_DEST;
    let present = D3D12_RESOURCE_STATE_PRESENT;
    let mut values = [Vec::new(), Vec::new()];
    // SAFETY: a fresh list each block. Five timestamps fit the query
    // heap and readback. All buffers stay live until the queue finishes.
    unsafe {
        h.device
            .CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: 5,
                    NodeMask: 0,
                },
                &mut heap,
            )
            .unwrap();
        let heap = heap.unwrap();
        for block in 0..18 {
            let order = if block % 2 == 0 {
                [0usize, 1, 1, 0]
            } else {
                [1, 0, 0, 1]
            };
            let copy = h.new_list().unwrap();
            let l = &copy.list;
            let mut holds = Vec::new();
            if block == 0 {
                l.ResourceBarrier(&[transition(back, dst, present)]);
            }
            l.EndQuery(&heap, kind, 0);
            for (i, arm) in order.into_iter().enumerate() {
                let slot = &DRAWN[Place::Corner as usize];
                slot.lock().unwrap().as_mut().unwrap().buffer = Some(cached[arm].clone());
                l.ResourceBarrier(&[transition(back, present, dst)]);
                l.CopyResource(back, source);
                let receipt =
                    record_present(h, &copy, back, RGBA, WIDTH, HEIGHT, Some(source)).unwrap();
                assert_eq!(receipt[0].0, cached[arm].0);
                assert!(receipt[0].1.is_some());
                holds.push(receipt);
                l.ResourceBarrier(&[transition(back, dst, present)]);
                l.EndQuery(&heap, kind, i as u32 + 1);
            }
            l.ResolveQueryData(&heap, kind, 0, 5, &read, 0);
            copy.close();
            assert_eq!(h.log_messages(), None);
            h.execute(&[&copy]);
            assert_eq!(h.log_messages(), None);
            h.device.GetDeviceRemovedReason().unwrap();
            let mut p = std::ptr::null_mut();
            read.Map(0, None, Some(&mut p)).unwrap();
            let t = std::slice::from_raw_parts(p.cast::<u64>(), 5);
            if block >= 2 {
                for (i, arm) in order.into_iter().enumerate() {
                    values[arm].push((t[i + 1] - t[i]) as f64 * 1000. / hz as f64);
                }
            }
            read.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        }
    }
    for (name, mut v) in ["system", "local"].into_iter().zip(values) {
        v.sort_by(f64::total_cmp);
        let n = v.len();
        eprintln!(
            "4K copy and HUD {name}, {n} samples, mean {:.5} ms, median {:.5} ms",
            v.iter().sum::<f64>() / n as f64,
            0.5 * (v[n / 2 - 1] + v[n / 2])
        );
    }
}
