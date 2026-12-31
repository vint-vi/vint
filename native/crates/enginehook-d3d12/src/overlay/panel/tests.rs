// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The sentence, the frames' figures, the layout's bounds, the readers, and
//! the picture on a software device.

use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

use super::figures::{Figures, Frames, Memory, Pipelines, limit};
use super::times::{Minute, Ring};
use super::{canvas, draw, parts, samples_tests, show, system};

// Ink::lacks assumes Latin coverage. Check the actual embedded glyphs instead,
// including the uppercase and lowercase forms used by the display face.
#[test]
fn turkish_uses_the_bundled_faces_without_system_fallbacks() {
    for c in "ÇĞİÖŞÜçğıöşüâ".chars() {
        for (bold, display) in [(false, false), (true, false), (false, true)] {
            let ink = vint_osd::rasterize(c, 24, bold, display).expect("a Turkish glyph");
            assert!(ink.mask.iter().any(|&v| v > 0), "{c} bold={bold} display={display}");
        }
    }
}

#[test]
fn the_sentence_names_one_measured_limit() {
    let normal = || samples_tests::normal(10);
    let what = |f: &Figures| limit(f).what;
    assert_eq!(what(&normal()), "The GPU is the limit");
    assert_eq!(what(&samples_tests::slow(10)), "One CPU thread is the limit");
    assert_eq!(what(&Figures::default()), "Measuring", "nothing read yet is no advice");

    let mut f = samples_tests::short_of_memory(10);
    assert_eq!(what(&f), "Video memory is full");
    assert!(limit(&f).problem);
    f.memory.vram_budget = f.memory.vram;
    assert_eq!(what(&f), "The GPU reads from slow memory");
    f.memory.shared = 0;
    assert_eq!(what(&f), "Other programs slow the game");
    f.load.program = Some(90.0);
    assert_eq!(what(&f), "The CPU is the limit");
    f.memory.commit_left = 1 << 30;
    assert_eq!(what(&f), "Windows is running out of memory");

    let mut f = normal();
    f.holds.cap = Some(120.0);
    f.frames.mean = Some(8.4);
    assert_eq!(what(&f), "The frame cap is the limit");
    (f.holds.cap, f.holds.vsync) = (Some(240.0), Some(119.0));
    assert_eq!(what(&f), "V-sync is the limit");
    f.pipelines = Pipelines { compiling: 3, ..f.pipelines };
    assert_eq!(what(&f), "Compiling pipelines");
    f.holds.loading = true;
    assert_eq!(what(&f), "Loading screen");

    let mut f = normal();
    f.load.gpu = Some(70.0);
    assert_eq!(what(&f), "No part is at its limit");
    f.load.gpu = None;
    assert_eq!(what(&f), "GPU load is not known", "a refused reading is not taken for an idle GPU");
    f.load.thread = Some(97.0);
    assert_eq!(what(&f), "One CPU thread is the limit");
    assert!(!limit(&f).why.contains("GPU"));
    f.load.pc = Some(99.0);
    f.load.program = Some(95.0);
    assert_eq!(what(&f), "The CPU is the limit");
    assert_eq!(limit(&f).why, "Every processor is busy.");
    f.load.program = None;
    assert_eq!(what(&f), "Measuring");
}

#[test]
fn a_figure_the_system_refused_is_no_warning() {
    let m = Memory::default();
    assert!(!m.vram_over() && !m.shared_high() && !m.commit_low() && !m.ram_low());
}

#[test]
fn what_no_heap_of_ours_holds_is_other_and_never_negative() {
    let mut m = samples_tests::normal(1).memory;
    let held = m.held.textures + m.held.buffers + m.held.ray_tracing + m.held.targets;
    assert_eq!(m.other(), m.vram - held);
    m.vram = held - 1;
    assert_eq!(m.other(), 0, "a heap made between the two readings");
}

#[test]
fn the_minute_keeps_sixty_seconds_and_the_slowest_frames() {
    let ring = Ring::new();
    let mut minute = Minute::default();
    // An old hitch leaves with its minute.
    minute.add(900.0);
    for n in 0..6_600 {
        ring.push(if n == 6_000 { 100.0 } else { 10.0 });
        if n % 100 == 0 {
            minute.take(&ring);
        }
    }
    minute.take(&ring);
    let mut f = Frames::default();
    minute.now(&mut f, 100);
    minute.lows(&mut f);
    assert!((f.mean.unwrap() - 10.0).abs() < 0.01);
    assert_eq!(f.longest, Some(100.0));
    assert!((59.0..=60.1).contains(&f.covered), "{}", f.covered);
    // 5991 frames: the slowest 60 and slowest 6 both include the one of 100 ms.
    assert!((f.low_1.unwrap() - 1000.0 / ((100.0 + 59.0 * 10.0) / 60.0)).abs() < 0.5);
    assert!((f.low_01.unwrap() - 1000.0 / ((100.0 + 5.0 * 10.0) / 6.0)).abs() < 0.5);
    // Six seconds ago, of ten shown: one slice holds the spike.
    assert_eq!(f.graph.iter().filter(|ms| **ms > 50.0).count(), 1);
    assert!(f.graph.iter().all(|ms| ms.is_finite()));

    minute.restart(&ring);
    minute.now(&mut f, 100);
    minute.lows(&mut f);
    assert_eq!((f.mean, f.longest, f.low_1), (None, None, None));
}

#[test]
fn long_frames_are_joined_by_a_straight_line() {
    let mut minute = Minute::default();
    for _ in 0..4 {
        minute.add(1_000.0);
    }
    let mut f = Frames::default();
    minute.now(&mut f, 100);
    assert!(f.graph[69..].iter().all(|ms| (*ms - 1_000.0).abs() < 0.01 || ms.is_nan()));
    assert!(f.graph[99].is_finite() && f.graph[75].is_finite() && f.graph[10].is_nan());
}

#[test]
fn the_panel_never_covers_the_height_and_grows_with_the_output() {
    for (output, windows, size) in [
        ((1920, 1080), 1.0, 1.0),
        ((1920, 1080), 1.5, 1.2),
        ((2560, 1440), 1.5, 1.0),
        ((3840, 2160), 1.5, 1.2),
        ((1280, 720), 2.0, 1.2),
        ((640, 360), 1.0, 1.0),
        ((5120, 1440), 1.0, 1.0),
    ] {
        let scale = draw::scale(output, wanted(output, windows) * size);
        let (w, h) = draw::extent(scale);
        assert!(h as f32 + 16.0 * scale <= output.1 as f32 * 0.9, "{output:?}: {h}");
        assert!(w * 2 < output.0 as usize || output.0 < 1000, "{output:?}: {w}");
    }
    assert!(draw::scale((1920, 1080), wanted((1920, 1080), 1.0)) > 0.95);
    assert_eq!(draw::scale((3840, 2160), 2.0), 2.0 * draw::scale((1920, 1080), 1.0));
    assert!(draw::scale((1920, 1080), 1.5) > draw::scale((1920, 1080), 0.85));
}

/// What the settings ask of the panel at the medium size.
fn wanted(output: (u32, u32), windows: f32) -> f32 {
    (output.1 as f32 / 1080.0).max(windows)
}

#[test]
fn the_guide_is_the_nearest_known_frame_time() {
    assert_eq!([8.9, 17.8, 36.6, 4.0, 400.0].map(draw::guide), [8.3, 16.7, 33.3, 4.2, 100.0]);
    assert_eq!(format!("{} {} {}", draw::Thousands(7), draw::Thousands(12_045), draw::Thousands(1_000_001)), "7 12,045 1,000,001");
}

/// Every state at every size, left in the system's folder for temporary
/// files to be looked at (`--nocapture` says where).
#[test]
fn the_pictures_are_drawn() {
    let folder = std::env::temp_dir().join("enginehook-panel");
    std::fs::create_dir_all(&folder).expect("a folder");
    samples_tests::write_all(&folder);
    println!("pictures: {}", folder.display());
    assert!(folder.join("panel-normal-1080p.png").exists());
}

#[test]
fn the_pads_battery_is_said_in_words_and_fits_beside_the_rate() {
    use super::figures::{Battery, Charge, pad_line};
    let line = |percent, charge| pad_line(Battery { percent, charge });
    assert_eq!(line(45, Charge::Discharging), ("Pad 45%".to_owned(), false));
    assert_eq!(line(15, Charge::Discharging), ("Pad 15%".to_owned(), true));
    assert_eq!(line(5, Charge::Charging), ("Pad 5%, charging".to_owned(), false));
    assert_eq!(line(100, Charge::Full), ("Pad full".to_owned(), false));
    // The longest line, right of a rate of four digits and its unit.
    let mut ink = canvas::Ink::new().expect("a drawing context");
    let mut wide = |(px, strong): (f32, bool), text: &str| ink.width(canvas::Face { px: px as u16, strong, display: false }, text);
    let rate = wide((50.0, true), "1000") + 8.0 + wide(draw::TITLE, "FPS");
    let pad = wide(draw::SMALL, &line(100, Charge::Charging).0);
    assert!(rate + 8.0 + pad <= draw::WIDTH - 2.0 * 16.0, "{rate} + {pad}");
}

#[test]
fn letters_have_ink_and_their_own_widths() {
    let mut ink = canvas::Ink::new().expect("a drawing context");
    let face = canvas::Face { px: 14, strong: false, display: false };
    assert!(ink.width(face, "W") > ink.width(face, "i"));
    let digits: Vec<f32> = ('0'..='9').map(|c| ink.width(face, &c.to_string())).collect();
    assert!(digits.iter().all(|w| (w - digits[0]).abs() < 0.01), "values do not jump: {digits:?}");
}

#[test]
fn the_shares_come_from_two_readings() {
    let at = |program, busy, all| system::Times { program, busy, all };
    assert_eq!(system::shares(at(10, 100, 1_000), at(110, 600, 2_000)), Some((10.0, 50.0)));
    assert_eq!(system::shares(at(0, 0, 5), at(0, 0, 5)), None);
}

#[test]
fn a_part_is_named_without_what_its_maker_adds() {
    for (full, name) in [
        ("AMD Ryzen 7 7800X3D 8-Core Processor           ", "AMD Ryzen 7 7800X3D"),
        ("AMD Ryzen 9 7940HS w/ Radeon 780M Graphics", "AMD Ryzen 9 7940HS"),
        ("AMD Ryzen 5 5600G with Radeon Graphics", "AMD Ryzen 5 5600G"),
        ("Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz", "Intel Core i7-9700K"),
        ("13th Gen Intel(R) Core(TM) i7-13700KF", "13th Gen Intel Core i7-13700KF"),
        ("NVIDIA GeForce RTX 4070", "NVIDIA GeForce RTX 4070"),
        ("AMD Radeon(TM) Graphics", "AMD Radeon Graphics"),
    ] {
        assert_eq!(parts::short(full), name);
    }
}

#[test]
fn the_disk_is_told_by_its_bus_and_its_head() {
    use windows::Win32::Storage::FileSystem::{BusTypeNvme, BusTypeRAID, BusTypeSata, BusTypeUsb};
    let kind = |bus: windows::Win32::Storage::FileSystem::STORAGE_BUS_TYPE, seeks| parts::kind(Some(bus.0), seeks);
    assert_eq!(kind(BusTypeNvme, None), Some("NVMe SSD"));
    assert_eq!(kind(BusTypeSata, Some(false)), Some("SSD"));
    assert_eq!(kind(BusTypeRAID, Some(false)), Some("SSD"));
    assert_eq!(kind(BusTypeSata, Some(true)), Some("HDD"));
    assert_eq!(kind(BusTypeUsb, None), Some("USB disk"));
    assert_eq!(kind(BusTypeSata, None), None, "a disk that does not say is not guessed");
    assert_eq!(parts::kind(None, Some(true)), Some("HDD"));
}

/// The usual names whole, a longer one without its last words.
#[test]
fn a_parts_name_fits_beside_its_label() {
    let mut ink = canvas::Ink::new().expect("a drawing context");
    let mut wide = |text: &str| ink.width(canvas::Face { px: 12, strong: false, display: false }, text);
    let room = draw::WIDTH - 2.0 * 16.0 - 8.0 - wide("Game disk");
    for name in ["NVIDIA GeForce RTX 4070 Laptop GPU", "NVIDIA GeForce RTX 4070 Ti SUPER", "AMD Ryzen Threadripper PRO 7995WX"] {
        assert_eq!(draw::fitting(name, room, &mut wide), name);
    }
    let long = draw::fitting("NVIDIA RTX PRO 6000 Blackwell Max-Q Workstation Edition", room, &mut wide);
    assert!(long.starts_with("NVIDIA RTX PRO 6000") && wide(long) <= room, "{long}");
    assert_eq!(draw::fitting("one", 1.0, &mut wide), "one");
}

/// The parts of the PC the test runs on: the processor always has a name.
#[test]
fn this_pc_names_its_parts() {
    use std::os::windows::ffi::OsStrExt;
    let device = crate::texture::gpu_detile::tests::warp_device();
    let folder: Vec<u16> = std::env::current_dir().unwrap().as_os_str().encode_wide().collect();
    let parts = system::System::open(&device).parts(&folder);
    println!("{parts:?}");
    assert!(!parts.cpu.is_empty() && !parts.gpu.is_empty());
}

/// The readers against the running system, and what a round costs.
#[test]
fn the_system_answers_the_worker() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let mut system = system::System::open(&device);
    // Both run before the first reading: a thread has a share from its second.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let threads = ["panel-spin", "panel-look"].map(|name| {
        let stop = stop.clone();
        let run = move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let start = std::time::Instant::now();
                for _ in 0..1000 {
                    std::hint::spin_loop();
                }
                if name == "panel-look" {
                    crate::machine::idle_looks::add(0, start.elapsed());
                }
            }
        };
        std::thread::Builder::new().name(name.into()).spawn(run).unwrap()
    });
    let first = system.load();
    assert_eq!((first.program, first.thread), (None, None), "one reading is no share");
    std::thread::sleep(std::time::Duration::from_millis(600));
    let started = std::time::Instant::now();
    let load = system.load();
    let read = started.elapsed();
    let memory = system.memory();
    println!("load {read:?}, memory {:?}: {load:?} {memory:?}", started.elapsed() - read);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    threads.into_iter().for_each(|thread| thread.join().unwrap());
    assert!(load.program.is_some_and(|v| v > 0.0) && load.pc.is_some_and(|v| v > 0.0));
    assert!(load.thread.is_some_and(|v| v > 0.0));
    assert_ne!(load.thread_name, "panel-look", "looking for work is not work");
    assert!(memory.ram > 0 && memory.commit > 0 && memory.ram_free > 0);
}

/// The worker's buffer and the present's quad: the pixels on the target are
/// the picture's, at its place, over what was there.
#[test]
fn the_picture_lands_pixel_for_pixel() {
    const SIZE: (u32, u32) = (64, 48);
    let device = crate::texture::gpu_detile::tests::warp_device();
    static FRONT: show::Front = show::Front::new();
    let mut shelf = show::Shelf::open(&FRONT, &device, DXGI_FORMAT_R8G8B8A8_UNORM).expect("the panel's pipeline");
    assert_eq!(FRONT.take(0), None, "nothing shown yet");
    let mut picture = canvas::Canvas::default();
    picture.start(16, 8);
    for (i, pixel) in picture.pixels.iter_mut().enumerate() {
        *pixel = 0xFF00_0000 | i as u32 * 0x0001_0201;
    }
    picture.pixels[0] = 0;
    assert!(shelf.show(&picture, (10, 20), 7).expect("written"));
    let slot = FRONT.take(0).expect("shown");
    assert_eq!(FRONT.tag(slot), 7, "whose it is");
    let bytes = draw_alone(&device, SIZE, &FRONT, slot, false);
    for y in 0..SIZE.1 as usize {
        for x in 0..SIZE.0 as usize {
            let got = bytes[y * 64 + x];
            let inside = (10..26).contains(&x) && (20..28).contains(&y) && (x, y) != (10, 20);
            let want = if inside { picture.pixels[(y - 20) * 16 + x - 10] } else { 0xFF00_00FF };
            assert_eq!(got, want, "at {x}, {y}");
        }
    }
    // A buffer a back buffer's list reads is not written again: three
    // buffers, one named by each of two images, one shown.
    assert!(shelf.show(&picture, (0, 0), 7).unwrap());
    let second = FRONT.take(1).unwrap();
    assert_ne!(second, slot);
    assert!(shelf.show(&picture, (0, 0), 7).unwrap());
    assert!(!shelf.show(&picture, (0, 0), 7).unwrap(), "all three are in use");
    let third = FRONT.take(0).unwrap();
    assert!(third != slot && third != second);
    assert!(shelf.show(&picture, (0, 0), 7).unwrap(), "the first is free again");
    FRONT.hide();
    assert_eq!((FRONT.take(0), FRONT.take(1)), (None, None));

    // VINT, 2026-12-30. WARP: half-opacity black over a red/blue edge.
    // At x=13 the binomial kernel reads 11/16 red and 5/16 blue.
    picture.pixels.fill(0x8000_0000);
    picture.pixels[0] = 0;
    picture.pixels[1] = 0xff00_ff00;
    assert!(shelf.show(&picture, (10, 20), 7).unwrap());
    let slot = FRONT.take(0).unwrap();
    let bytes = draw_alone(&device, SIZE, &FRONT, slot, true);
    assert_eq!(bytes[20 * 64 + 10], 0xff00_00ff);
    assert_eq!(bytes[20 * 64 + 11], 0xff00_ff00);
    let edge = bytes[22 * 64 + 13];
    assert!((edge & 255).abs_diff(87) <= 1, "expected softened red, got {edge:#x}");
    assert!(((edge >> 16) & 255).abs_diff(40) <= 1, "expected softened blue, got {edge:#x}");
}

/// Picture `slot` over a red target of `size` (64 wide: rows of 256 bytes).
fn draw_alone(device: &ID3D12Device, size: (u32, u32), front: &show::Front, slot: usize, blur: bool) -> Vec<u32> {
    let texture = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size.0),
        Height: size.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let bytes = u64::from(size.0 * size.1 * 4);
    let buffer = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    // SAFETY: a live software device, complete descriptions, and objects that
    // outlive the fence wait of the one list that names them.
    unsafe {
        let make = |heap, desc: &D3D12_RESOURCE_DESC, state| {
            let mut out: Option<ID3D12Resource> = None;
            let heap = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut out).expect("a resource");
            out.expect("a resource")
        };
        let target = make(D3D12_HEAP_TYPE_DEFAULT, &texture, D3D12_RESOURCE_STATE_RENDER_TARGET);
        let back = make(D3D12_HEAP_TYPE_READBACK, &buffer, D3D12_RESOURCE_STATE_COPY_DEST);
        let heap: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
            .expect("a heap");
        let rtv = heap.GetCPUDescriptorHandleForHeapStart();
        device.CreateRenderTargetView(&target, None, rtv);
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
        list.ClearRenderTargetView(rtv, &[1.0, 0.0, 0.0, 1.0], None);
        list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
        list.RSSetViewports(&[D3D12_VIEWPORT { Width: size.0 as f32, Height: size.1 as f32, MaxDepth: 1.0, ..Default::default() }]);
        list.RSSetScissorRects(&[windows::Win32::Foundation::RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 }]);
        let mut scratch = None;
        let bg = if blur {
            let right = windows::Win32::Foundation::RECT { left: 14, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
            list.ClearRenderTargetView(rtv, &[0.0, 0.0, 1.0, 1.0], Some(&[right]));
            crate::overlay::blur::capture(&mut scratch, device, &list, &target, size, front.bounds(slot)).unwrap()
        } else {
            Default::default()
        };
        list.OMSetRenderTargets(1, Some(&rtv), false, None);
        front.draw(&list, slot, [2.0 / size.0 as f32, 2.0 / size.1 as f32], bg, [1.0, 0.0]);
        list.ResourceBarrier(&[crate::present::transition(&target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&target),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        device.GetCopyableFootprints(&texture, 0, 1, 0, Some(&mut footprint), None, None, None);
        assert_eq!(footprint.Footprint.RowPitch, size.0 * 4);
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        list.Close().expect("closed");
        queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).expect("a list"))]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        queue.Signal(&fence, 1).expect("signalled");
        // A null event returns once the value is reached.
        fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("done");
        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
        back.Map(0, None, Some(&mut data)).expect("mapped");
        std::slice::from_raw_parts(data.cast::<u32>(), bytes as usize / 4).to_vec()
    }
}

#[test]
fn vint_uses_the_rate_window_for_variance_and_the_minute_for_hitches() {
    let mut minute = Minute::default();
    let mut f = Frames::default();
    minute.add(1_200.0);
    minute.now(&mut f, 50);
    assert_eq!(f.variance, None);
    minute.add(10.0);
    minute.add(14.0);
    minute.now(&mut f, 50);
    assert_eq!(f.recent, [10.0, 14.0]);
    assert_eq!((f.mean, f.variance), (Some(12.0), Some(4.0)));
    for _ in 0..96 {
        minute.add(10.0);
    }
    minute.lows(&mut f);
    assert_eq!((f.stutters, f.low_1, f.low_01), (None, None, None));
    minute.add(20.0); // Twice the median exactly is not a hitch.
    minute.lows(&mut f);
    assert_eq!(f.stutters, Some((1, 1.0)));
    assert_eq!((f.low_1, f.low_01), (Some(1000.0 / 1200.0), Some(1000.0 / 1200.0)));
}

#[test]
fn expanded_keeps_every_compact_pixel_and_appends_details() {
    let mut ink = canvas::Ink::new().unwrap();
    for scale in [0.66, 1.0, 1.33, 2.0] {
        let mut f = samples_tests::normal(draw::graph_slices(scale));
        let (mut compact, mut expanded) = (canvas::Canvas::default(), canvas::Canvas::default());
        f.about.compact = true;
        draw::draw(&mut compact, &mut ink, &f, "test", scale);
        f.about.compact = false;
        draw::draw(&mut expanded, &mut ink, &f, "test", scale);
        assert_eq!(expanded.width, compact.width);
        assert!(expanded.height > compact.height);
        assert!(expanded.pixels.starts_with(&compact.pixels), "shared prefix at {scale}");
        assert!((202..=205).contains(&(compact.pixels[0] >> 24)));
        f.about.opacity = 0.0;
        draw::draw(&mut expanded, &mut ink, &f, "test", scale);
        assert_eq!(expanded.pixels[0], 0);
        assert!(expanded.pixels.iter().any(|&p| p == 0xffffffff));
    }
}

#[test]
fn both_generation_labels_fit_the_compact_footer_beside_the_battery() {
    use super::figures::{Battery, Charge};
    let mut ink = canvas::Ink::new().unwrap();
    for scale in [0.66, 1.0, 1.33, 2.0] {
        let mut f = samples_tests::normal(draw::graph_slices(scale));
        f.pad = Some(Battery { percent: 100, charge: Charge::Charging });
        f.about.compact = true;
        let mut canvas = canvas::Canvas::default();
        draw::draw(&mut canvas, &mut ink, &f, "test", scale);
        let plain = canvas.pixels.clone();
        for label in ["FSR 3.1.6 FG", "FSR 4.0.2 FG"] {
            f.frames.generation_provider = Some(label.into());
            draw::draw(&mut canvas, &mut ink, &f, "test", scale);
            assert!(canvas.pixels != plain, "missing {label} at {scale}");
        }
    }
}

#[test]
fn extra_presents_are_counted_independently_and_reset_when_inactive() {
    use std::time::{Duration, Instant};
    let start = Instant::now();
    let mut counter = super::Generated::default();
    assert_eq!(counter.observe(start, true, 100), None);
    assert_eq!(counter.observe(start + Duration::from_secs(1), true, 126), Some(26.0));
    assert_eq!(counter.observe(start + Duration::from_secs(3), true, 154), Some(14.0));
    assert_eq!(counter.observe(start + Duration::from_secs(4), false, 160), None);
    assert_eq!(counter.observe(start + Duration::from_secs(5), true, 184), None);
}
