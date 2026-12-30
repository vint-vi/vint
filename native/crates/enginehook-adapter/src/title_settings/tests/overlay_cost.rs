//! What the counter costs the present thread: [`overlay::record`] with the
//! real source, on the software device. Asked for by name, alone (it takes
//! the process's one overlay source and its settings):
//! `cargo test -p enginehook-adapter --lib overlay_cost -- --ignored --nocapture`.

use std::time::{Duration, Instant};

use enginehook_d3d12::overlay;
use enginehook_settings::hub;
use enginehook_settings::input::vk;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

const OUTPUT: (u32, u32) = (2560, 1440);
const BATCH: usize = 256;
const BATCHES: usize = 24;

/// Nanoseconds of one `record`: the median and the least of the batches.
fn cost(list: &ID3D12GraphicsCommandList, allocator: &ID3D12CommandAllocator, target: &ID3D12Resource) -> (u64, u64) {
    let mut batches = Vec::with_capacity(BATCHES);
    for _ in 0..BATCHES {
        let started = Instant::now();
        for _ in 0..BATCH {
            overlay::record(list, 0, target, OUTPUT).expect("recorded");
        }
        batches.push(started.elapsed().as_nanos() as u64 / BATCH as u64);
        // Never executed: the list's memory is taken back as it is.
        // SAFETY: a recording list and its own allocator, on this thread.
        unsafe {
            list.Close().expect("closed");
            allocator.Reset().expect("reset");
            list.Reset(allocator, None).expect("reset");
        }
    }
    batches.sort_unstable();
    (batches[BATCHES / 2], batches[0])
}

#[test]
#[ignore = "a measurement, run alone"]
fn overlay_cost() {
    let folder = tempfile::tempdir().expect("a folder");
    super::overlay::start(folder.path()).expect("the one source");
    let device = enginehook_contract::test_card::warp().device();
    let texture = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(OUTPUT.0),
        Height: OUTPUT.1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    // SAFETY: a live software device and complete descriptions; the list is
    // recorded on this thread and never executed.
    let (target, allocator, list) = unsafe {
        let mut target: Option<ID3D12Resource> = None;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &texture, D3D12_RESOURCE_STATE_PRESENT, None, &mut target).expect("a target");
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
        (target.expect("a target"), allocator, list)
    };
    // Every level from the file's default round to off, which is measured last.
    let mut seen = Vec::new();
    loop {
        let level = hub::settings().perf_overlay;
        if seen.contains(&level) {
            break;
        }
        seen.push(level);
        // Whatever is drawn apart has the time to be there.
        let until = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < until {
            overlay::record(&list, 0, &target, OUTPUT).expect("recorded");
            std::thread::sleep(Duration::from_millis(5));
        }
        // SAFETY: as in `cost`.
        unsafe {
            list.Close().expect("closed");
            allocator.Reset().expect("reset");
            list.Reset(&allocator, None).expect("reset");
        }
        let (median, least) = cost(&list, &allocator, &target);
        println!("overlay cost, {level:?}: {median} ns a present (least {least}); something shows: {}", hub::visible());
        assert!(hub::key(vk::F9, false, false), "F9 is the overlay's");
    }
    assert!(seen.len() >= 3, "{seen:?}");
}
