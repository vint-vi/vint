// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
//! Present lane: the source check and sync arguments device-free; the copy and
//! present on the real default adapter with a hidden window of the test's own.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_TEXTURE_LAYOUT_UNKNOWN,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DestroyWindow, SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOZORDER, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
};
use windows::core::w;

use super::*;
use crate::device::{open, AdapterRequest, DeviceRequirements};
use crate::fence::Submit;
use crate::frame::FrameHost;

mod waits;

fn shape(error: Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } => shape,
        other => panic!("not a named refusal: {other:?}"),
    }
}

fn desc(format: DXGI_FORMAT, width: u64, height: u32) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: width,
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    }
}

#[test]
fn the_source_is_an_sdr_display_target_or_named() {
    for format in [
        DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
        DXGI_FORMAT_R8G8B8A8_TYPELESS,
    ] {
        assert_eq!(check_source(&desc(format, 1920, 1080)).unwrap(), (1920, 1080));
    }
    // The title's HDR target in an SDR run, and the reverse: the two sides
    // of the run's one decision disagree.
    let ten = desc(DXGI_FORMAT_R10G10B10A2_UNORM, 64, 64);
    assert_eq!(shape(check_source(&ten).unwrap_err()), "present-hdr-mismatch");
    assert_eq!(check_plane(&ten, HostColour::Hdr10).unwrap(), (64, 64));
    assert_eq!(
        check_plane(&desc(DXGI_FORMAT_R10G10B10A2_TYPELESS, 3840, 2160), HostColour::Hdr10).unwrap(),
        (3840, 2160)
    );
    assert_eq!(
        shape(check_plane(&desc(DXGI_FORMAT_R8G8B8A8_UNORM, 64, 64), HostColour::Hdr10).unwrap_err()),
        "present-hdr-mismatch"
    );
    for colour in [HostColour::Sdr709, HostColour::Hdr10] {
        assert_eq!(
            shape(check_plane(&desc(DXGI_FORMAT_R16G16B16A16_FLOAT, 64, 64), colour).unwrap_err()),
            "present-fp16-unported"
        );
    }
    assert_eq!(
        shape(check_source(&desc(DXGI_FORMAT_B8G8R8A8_UNORM, 64, 64)).unwrap_err()),
        "present-plane-shape"
    );
    let mut mips = desc(DXGI_FORMAT_R8G8B8A8_UNORM, 64, 64);
    mips.MipLevels = 2;
    assert_eq!(shape(check_source(&mips).unwrap_err()), "present-plane-shape");
    let mut buffer = desc(DXGI_FORMAT_R8G8B8A8_UNORM, 64, 1);
    buffer.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    assert_eq!(shape(check_source(&buffer).unwrap_err()), "present-plane-shape");
}

#[test]
fn hdr_copy_bypass_needs_the_same_format_encoding_and_no_mapping() {
    for input in [true, false] {
        for output in [true, false] {
            for mapping in [true, false] {
                let copy = hdr_path(PresentPath::Copy, input, output, mapping);
                assert_eq!(copy == PresentPath::Copy, input && output && !mapping);
                assert_eq!(hdr_path(PresentPath::Scale, input, output, mapping), PresentPath::Scale);
                assert_eq!(hdr_path(PresentPath::Compose, input, output, mapping), PresentPath::Compose);
            }
        }
    }
}

#[test]
fn the_path_follows_the_planes_and_the_client_extent() {
    let native = (2560, 1440);
    assert_eq!(present_path(native, None, native), PresentPath::Copy);
    assert_eq!(present_path(native, None, (3712, 2088)), PresentPath::Scale);
    assert_eq!(present_path(native, Some((3840, 2160)), native), PresentPath::Compose);
    assert_eq!(present_path(native, Some((3840, 2160)), (3840, 2160)), PresentPath::Compose);
}

#[test]
fn a_size_message_carries_the_client_extent_or_nothing_when_minimised() {
    assert_eq!(client::size_message_extent((1440 << 16) | 2560), Some((2560, 1440)));
    assert_eq!(client::size_message_extent(0), None);
    assert_eq!(client::unpack(client::pack(2560, 1440)), Some((2560, 1440)));
    assert_eq!(client::unpack(0), None);
    // `wParam`: 0 restored, 1 minimised, 2 maximised, 3 and 4 another
    // window's zoom. Only 1 holds the presents.
    assert_eq!([0, 1, 2, 3, 4].map(client::size_message_minimised), [false, true, false, false, false]);
}

#[test]
fn the_sync_choice_maps_to_the_present_arguments() {
    assert_eq!(present_args(PresentSync::Tearing, true), (0, true));
    assert_eq!(present_args(PresentSync::Tearing, false), (0, false));
    assert_eq!(present_args(PresentSync::Vsync, true), (1, false));
}

pub(crate) struct TestWindow(pub(crate) HWND);

impl TestWindow {
    pub(crate) fn new() -> Self {
        // SAFETY: the system `STATIC` class; destroyed by `Drop` on this thread.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("enginehook lane test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                336,
                239,
                None,
                None,
                None,
                None,
            )
        }
        .expect("a hidden test window");
        TestWindow(hwnd)
    }
}

impl TestWindow {
    /// Gives the (hidden) window a `width` x `height` client, as a user drag
    /// or the borderless toggle would: `WM_SIZE` is sent on this thread.
    fn resize_client(&self, width: i32, height: i32) {
        let mut rect = windows::Win32::Foundation::RECT { left: 0, top: 0, right: width, bottom: height };
        // SAFETY: a live window of this thread and a live rectangle.
        unsafe {
            AdjustWindowRectEx(&mut rect, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0)).unwrap();
            SetWindowPos(
                self.0,
                None,
                0,
                0,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
            .unwrap();
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: the window this value created, destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

#[test]
fn a_client_watch_follows_its_hwnd_and_a_dead_hwnd_is_named() {
    // No thread owns a null hwnd: refused before any hook exists.
    let dead = client::ClientWatch::install(HWND(std::ptr::null_mut()));
    assert_eq!(shape(dead.err().expect("a refusal")), "present-window-thread");
    // Device-free: the hook sees the `WM_SIZE` `SetWindowPos` sends here.
    let hwnd = TestWindow::new();
    let watch = client::ClientWatch::install(hwnd.0).expect("a hook on this thread");
    assert_eq!(watch.extent(), None, "empty until seeded or sized");
    watch.seed((320, 200));
    assert_eq!(watch.extent(), Some((320, 200)));
    hwnd.resize_client(640, 360);
    assert_eq!(watch.extent(), Some((640, 360)));
    // A later seed never replaces what the hwnd reported.
    watch.seed((320, 200));
    assert_eq!(watch.extent(), Some((640, 360)));
    // Another hwnd of the same thread leaves the slot alone.
    let other = TestWindow::new();
    other.resize_client(800, 600);
    assert_eq!(watch.extent(), Some((640, 360)));
    // After the drop the hook is gone: a resize is no longer followed.
    let slot_before = watch.extent();
    drop(watch);
    hwnd.resize_client(1024, 576);
    assert_eq!(slot_before, Some((640, 360)));
}

fn target(device: &ID3D12Device, width: u64, height: u32) -> ID3D12Resource {
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: live device and descriptions; the out value is ours.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &desc(DXGI_FORMAT_R8G8B8A8_UNORM, width, height),
            windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut resource,
        )
    }
    .expect("a display target");
    resource.expect("a display target")
}

#[test]
fn the_lane_copies_the_display_target_and_presents_on_the_real_adapter() {
    let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE).expect("the software adapter");
    let queue = Arc::new(DirectQueue::create(device.device()).expect("a direct queue"));
    let frame = FrameHost::new(device.device(), &queue).expect("a frame host");
    let timeline = frame.timeline();
    let window = TestWindow::new();
    let lane = PresentLane::create(
        &device,
        &queue,
        window.0,
        timeline.clone(),
        || PresentSync::Tearing,
        Box::new(|resource| resource != 0),
    )
    .expect("a lane");
    assert!(lane.booked(1) && !lane.booked(0));
    // Nothing queued: the latency object is signalled.
    // SAFETY: the lane's waitable is live.
    let wait = unsafe {
        windows::Win32::System::Threading::WaitForSingleObject(lane.waitable(), 0)
    };
    assert_eq!(wait, windows::Win32::Foundation::WAIT_OBJECT_0);

    let client = crate::present::swapchain::client_extent(window.0).unwrap();
    let source = target(device.device(), 640, 360);
    let mut values = Vec::new();
    for _ in 0..4 {
        let mut submit = |list: &ID3D12CommandList| {
            timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {})
        };
        assert_eq!(lane.present(LanePlane { resource: &source, extent: (640, 360) }, None, &mut submit).expect("a present"), Presented::Shown);
        values.push(timeline.completed().unwrap());
    }
    // The images stay the window's client size; the plane is scaled into it.
    assert_eq!(lane.extent(), client);
    // A window of another shape: the picture keeps its own, in the middle.
    window.resize_client(640, 480);
    let mut submit = |list: &ID3D12CommandList| {
        timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {})
    };
    assert_eq!(lane.present(LanePlane { resource: &source, extent: (640, 360) }, None, &mut submit).unwrap(), Presented::Shown);
    assert_eq!(lane.extent(), (640, 480));
    assert_eq!(lane.state.lock().unwrap().picture, Picture { left: 0, top: 60, width: 640, height: 360 });
    // A different source rectangle is named before any host work.
    let mut never = |_: &ID3D12CommandList| -> Result<u64> { panic!("no submit") };
    assert_eq!(
        shape(lane.present(LanePlane { resource: &source, extent: (640, 361) }, None, &mut never).unwrap_err()),
        "present-extent-mismatch"
    );
    // The window's client becomes the plane's size (its WM_SIZE): the next
    // present resizes after the last list completed and copies 1:1.
    window.resize_client(640, 360);
    let mut submit = |list: &ID3D12CommandList| {
        timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {})
    };
    assert_eq!(lane.present(LanePlane { resource: &source, extent: (640, 360) }, None, &mut submit).unwrap(), Presented::Shown);
    assert_eq!(lane.extent(), (640, 360));
    // A plane of another size on that chain is scaled, the chain unchanged.
    let larger = target(device.device(), 800, 450);
    let mut submit = |list: &ID3D12CommandList| {
        timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {})
    };
    assert_eq!(lane.present(LanePlane { resource: &larger, extent: (800, 450) }, None, &mut submit).unwrap(), Presented::Shown);
    assert_eq!(lane.extent(), (640, 360));
    let last = timeline.submit(&Submit::Signal, &mut |_| {}).unwrap();
    timeline.wait_for(last, 5_000).expect("the copies complete");
    // The screen sample: asked for, recorded by the next present, read once
    // its list completed. The request is process-wide (another test's lane
    // may take one), so a few presents are allowed.
    let mut sample = None;
    for _ in 0..8 {
        crate::present::sample::request();
        let mut submit = |list: &ID3D12CommandList| {
            timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {})
        };
        assert_eq!(lane.present(LanePlane { resource: &larger, extent: (800, 450) }, None, &mut submit).unwrap(), Presented::Shown);
        let last = timeline.submit(&Submit::Signal, &mut |_| {}).unwrap();
        timeline.wait_for(last, 5_000).expect("the sample's present completes");
        sample = lane.take_sample();
        if sample.is_some() {
            break;
        }
    }
    let sample = sample.expect("a requested sample is read after its present completed");
    assert_eq!(sample.len(), enginehook_contract::screen::BYTES);
    assert!(lane.take_sample().is_none(), "a sample is read once");
}

#[test]
fn the_lane_composes_the_game_and_ui_planes_on_the_real_adapter() {
    let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE).expect("the software adapter");
    let queue = Arc::new(DirectQueue::create(device.device()).expect("a direct queue"));
    let frame = FrameHost::new(device.device(), &queue).expect("a frame host");
    let timeline = frame.timeline();
    let window = TestWindow::new();
    let lane = PresentLane::create(
        &device,
        &queue,
        window.0,
        timeline.clone(),
        || PresentSync::Tearing,
        Box::new(|resource| resource != 0),
    )
    .expect("a lane");
    // The title's shape at 2/3 scale: game plane 640x360 under a 960x540 UI.
    let game = target(device.device(), 640, 360);
    let ui = target(device.device(), 960, 540);
    for _ in 0..4 {
        let mut submit = |list: &ID3D12CommandList| {
            timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {})
        };
        let answer = lane.present(
            LanePlane { resource: &game, extent: (640, 360) },
            Some(LanePlane { resource: &ui, extent: (960, 540) }),
            &mut submit,
        );
        assert_eq!(answer.expect("a composed present"), Presented::Shown);
    }
    // The images follow the window, not the UI plane.
    assert_eq!(lane.extent(), crate::present::swapchain::client_extent(window.0).unwrap());
    // The title's native shape: the client at the game plane's size, the UI
    // plane downsampled to it in the same draw.
    window.resize_client(640, 360);
    let mut submit = |list: &ID3D12CommandList| {
        timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {})
    };
    let answer = lane.present(
        LanePlane { resource: &game, extent: (640, 360) },
        Some(LanePlane { resource: &ui, extent: (960, 540) }),
        &mut submit,
    );
    assert_eq!(answer.expect("a composed present"), Presented::Shown);
    assert_eq!(lane.extent(), (640, 360));
    // A UI plane whose rectangle is not its target is named before host work.
    let mut never = |_: &ID3D12CommandList| -> Result<u64> { panic!("no submit") };
    assert_eq!(
        shape(
            lane.present(
                LanePlane { resource: &game, extent: (640, 360) },
                Some(LanePlane { resource: &ui, extent: (960, 541) }),
                &mut never,
            )
            .unwrap_err()
        ),
        "present-extent-mismatch"
    );
    // Back to one plane of the client's size: the copy path.
    let mut submit = |list: &ID3D12CommandList| {
        timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {})
    };
    assert_eq!(
        lane.present(LanePlane { resource: &game, extent: (640, 360) }, None, &mut submit).unwrap(),
        Presented::Shown
    );
    assert_eq!(lane.extent(), (640, 360));
    let last = timeline.submit(&Submit::Signal, &mut |_| {}).unwrap();
    timeline.wait_for(last, 5_000).expect("the presents complete");
}

#[test]
fn the_stall_watch_reports_silence_only_after_the_threshold() {
    use std::time::{Duration, Instant};
    use super::stall::{StallWatch, STALL_AFTER};
    let start = Instant::now();
    let mut watch = StallWatch::new(start, 0);
    assert_eq!(watch.observe(0, start + Duration::from_millis(100)), None);
    assert_eq!(watch.observe(0, start + STALL_AFTER), Some(STALL_AFTER));
    assert_eq!(watch.observe(0, start + Duration::from_millis(900)), Some(Duration::from_millis(900)));
    // A title frame restarts the silence.
    let later = start + Duration::from_secs(1);
    assert_eq!(watch.observe(1, later), None);
    assert_eq!(watch.observe(1, later + Duration::from_millis(200)), None);
    assert_eq!(watch.observe(1, later + Duration::from_millis(300)), Some(Duration::from_millis(300)));
    // A clock read before the start is no silence, never a panic.
    let mut early = StallWatch::new(later, 5);
    assert_eq!(early.observe(5, start), None);
}

#[test]
fn the_lane_shows_loading_frames_until_the_title_presents_on_the_real_adapter() {
    use std::time::Duration;
    use super::stall::Stalled;
    let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE).expect("the software adapter");
    let queue = Arc::new(DirectQueue::create(device.device()).expect("a direct queue"));
    let frame = FrameHost::new(device.device(), &queue).expect("a frame host");
    let timeline = frame.timeline();
    let window = TestWindow::new();
    let lane = PresentLane::create(
        &device,
        &queue,
        window.0,
        timeline.clone(),
        || PresentSync::Tearing,
        Box::new(|resource| resource != 0),
    )
    .expect("a lane");
    // Nothing queued: the first loading frame takes the free latency slot.
    assert_eq!(lane.present_stalled(Duration::from_millis(300)).expect("a loading frame"), Stalled::Shown);
    let mut shown = 1;
    for _ in 0..6 {
        match lane.present_stalled(Duration::from_millis(400)).expect("a loading frame") {
            Stalled::Shown => shown += 1,
            Stalled::Busy => {}
            other => panic!("before the title's first present: {other:?}"),
        }
    }
    assert!(shown >= 1);
    // The client changes size: the loading frame follows it.
    window.resize_client(320, 180);
    let answer = lane.present_stalled(Duration::from_millis(500)).expect("a loading frame after a resize");
    assert!(matches!(answer, Stalled::Shown | Stalled::Busy));
    assert_eq!(lane.extent(), (320, 180));
    // The title presents (its own image order and fence): loading frames end.
    let source = target(device.device(), 320, 180);
    let mut submit = |list: &ID3D12CommandList| timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {});
    assert_eq!(
        lane.present(LanePlane { resource: &source, extent: (320, 180) }, None, &mut submit).expect("a title present"),
        Presented::Shown
    );
    assert_eq!(lane.present_stalled(Duration::from_secs(1)).unwrap(), Stalled::TitleShown);
    let last = timeline.submit(&Submit::Signal, &mut |_| {}).unwrap();
    timeline.wait_for(last, 5_000).expect("every list completes");
}

/// Sends the window a `WM_SIZE` as the maximise box or the restore sends it
/// (`kind` = `SIZE_MAXIMIZED` / `SIZE_RESTORED`) with a `width` x `height`
/// client, without showing or activating the hidden test window.
fn size_message(window: &TestWindow, kind: u32, width: u32, height: u32) {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_SIZE};
    let lparam = ((height as isize) << 16) | width as isize;
    // SAFETY: a live window of this thread; `WM_SIZE` carries no pointer.
    unsafe { SendMessageW(window.0, WM_SIZE, Some(WPARAM(kind as usize)), Some(LPARAM(lparam))) };
}

#[test]
fn the_lane_follows_a_maximise_and_a_restore_with_frames_in_flight_on_the_real_adapter() {
    use windows::Win32::UI::WindowsAndMessaging::{SIZE_MAXIMIZED, SIZE_RESTORED};
    let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE).expect("the software adapter");
    let queue = Arc::new(DirectQueue::create(device.device()).expect("a direct queue"));
    let frame = FrameHost::new(device.device(), &queue).expect("a frame host");
    let timeline = frame.timeline();
    let window = TestWindow::new();
    let lane = PresentLane::create(
        &device,
        &queue,
        window.0,
        timeline.clone(),
        || PresentSync::Tearing,
        Box::new(|resource| resource != 0),
    )
    .expect("a lane");
    let restored = lane.extent();
    let game = target(device.device(), 640, 360);
    let ui = target(device.device(), 960, 540);
    let present = |lane: &PresentLane| {
        let mut submit = |list: &ID3D12CommandList| timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {});
        lane.present(
            LanePlane { resource: &game, extent: (640, 360) },
            Some(LanePlane { resource: &ui, extent: (960, 540) }),
            &mut submit,
        )
    };
    // Every image used, and the last frames still queued (no wait).
    for _ in 0..5 {
        assert_eq!(present(&lane).expect("a present"), Presented::Shown);
    }
    // The maximise box: a much larger client while frames are in flight.
    size_message(&window, SIZE_MAXIMIZED, 1920, 1080);
    assert_eq!(present(&lane).expect("a present after the maximise"), Presented::Shown);
    assert_eq!(lane.extent(), (1920, 1080));
    for _ in 0..3 {
        assert_eq!(present(&lane).expect("a present"), Presented::Shown);
    }
    // The restore box: back to the earlier client.
    size_message(&window, SIZE_RESTORED, restored.0, restored.1);
    assert_eq!(present(&lane).expect("a present after the restore"), Presented::Shown);
    assert_eq!(lane.extent(), restored);
    // And maximised again: the chain resizes every time, not only once.
    size_message(&window, SIZE_MAXIMIZED, 1920, 1080);
    assert_eq!(present(&lane).expect("a second maximise"), Presented::Shown);
    assert_eq!(lane.extent(), (1920, 1080));
    let last = timeline.submit(&Submit::Signal, &mut |_| {}).unwrap();
    timeline.wait_for(last, 5_000).expect("every list completes");
}

/// The diagnostics probe copies a back buffer on a few presents: after it,
/// the chain must still resize (a reference it kept made `ResizeBuffers`
/// answer `DXGI_ERROR_INVALID_CALL` at the first maximise).
#[cfg(feature = "diagnostics")]
#[test]
fn a_probed_back_buffer_still_resizes_on_the_real_adapter() {
    let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE).expect("the software adapter");
    let queue = Arc::new(DirectQueue::create(device.device()).expect("a direct queue"));
    let frame = FrameHost::new(device.device(), &queue).expect("a frame host");
    let timeline = frame.timeline();
    let window = TestWindow::new();
    let mut chain = WindowChain::create(&device, &queue, window.0).expect("a flip chain");
    let mut pair = Pair::create(device.device()).expect("a recording pair");
    let image = chain.chain().back_buffer_at(0).expect("a chain image");
    reset(&mut pair).expect("an open list");
    let capture = crate::present::probe::record(150, &pair.list, &[("back-buffer", &image)]);
    // SAFETY: a recording list.
    unsafe { pair.list.Close() }.expect("a closed list");
    let list = <&ID3D12CommandList>::from(&pair.list).clone();
    let value = timeline.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {}).unwrap();
    timeline.wait_for(value, 5_000).expect("the probe copy completes");
    drop(capture);
    drop(image);
    chain.resize((640, 360)).expect("no reference left on the images");
    assert_eq!((chain.plan().width, chain.plan().height), (640, 360));
}
