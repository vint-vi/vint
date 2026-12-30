use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12Device, ID3D12GraphicsCommandList,
    D3D12_COMMAND_LIST_TYPE_DIRECT,
};
use windows::core::Interface;

use crate::measure::gpu_time::{Lane, GPU_OTHER};
use crate::queue::DirectQueue;

#[test]
fn timed_executes_are_read_on_a_later_execute_without_waiting() {
    let device = enginehook_contract::test_card::warp().device();
    let queue = DirectQueue::create(&device).unwrap();
    queue.time_gpu(&device, Lane::Other);
    // SAFETY: a live device.
    let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    // SAFETY: a live device and allocator.
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }.unwrap();
    // SAFETY: the open list.
    unsafe { list.Close() }.unwrap();
    let lists = [Some(list.cast::<ID3D12CommandList>().unwrap())];
    let before = GPU_OTHER.totals().events;
    for _ in 0..3 {
        queue.execute(&lists).unwrap();
    }
    let mut fence = queue.create_fence(&device).unwrap();
    fence.signal(1).unwrap();
    fence.wait_for(1, 5_000).unwrap();
    // The next execute reads the three finished pairs.
    queue.execute(&lists).unwrap();
    assert!(GPU_OTHER.totals().events >= before + 3);
    fence.signal(2).unwrap();
    fence.wait_for(2, 5_000).unwrap();
}

/// A direct list holding one native part (its open and close timestamps).
#[cfg(not(feature = "telemetry-full"))]
fn part_list(device: &ID3D12Device) -> (ID3D12CommandAllocator, ID3D12CommandList) {
    // SAFETY: a live device.
    let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    // SAFETY: a live device and allocator.
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }.unwrap();
    let id = crate::measure::gpu_time::frame_on::open(&list, false);
    assert_ne!(id, 0, "the part rings exist after init");
    crate::measure::gpu_time::frame_on::close(&list, false, id, Some(crate::measure::gpu_time::unmarked::Head::default()), 0);
    // SAFETY: the open list.
    unsafe { list.Close() }.unwrap();
    (allocator, list.cast().unwrap())
}

#[cfg(not(feature = "telemetry-full"))]
#[test]
fn frame_timed_executes_are_read_after_their_frame_resolve_completed() {
    use crate::measure::gpu_time::GPU_DIRECT;
    let device = enginehook_contract::test_card::warp().device();
    let queue = DirectQueue::create(&device).unwrap();
    crate::measure::gpu_time::init(&device, queue.raw());
    queue.time_gpu(&device, Lane::Direct);
    let mut fence = queue.create_fence(&device).unwrap();
    // The prime list ran on this queue at init.
    fence.signal(1).unwrap();
    fence.wait_for(1, 5_000).unwrap();
    let before = GPU_DIRECT.totals().events;
    let first = part_list(&device);
    queue.execute(&[Some(first.1.clone())]).unwrap();
    // A new frame: the next execute carries the resolve of the first.
    crate::measure::gpu_time::frame_presented();
    let second = part_list(&device);
    queue.execute(&[Some(second.1.clone())]).unwrap();
    fence.signal(2).unwrap();
    fence.wait_for(2, 5_000).unwrap();
    assert_eq!(GPU_DIRECT.totals().events, before, "nothing is read before its resolve completed");
    let third = part_list(&device);
    queue.execute(&[Some(third.1.clone())]).unwrap();
    assert!(GPU_DIRECT.totals().events > before);
    // The first list has no marker: its whole time is an unmarked stretch.
    assert!(crate::measure::gpu_time::program_on::unmarked_direct() > 0);
    fence.signal(3).unwrap();
    fence.wait_for(3, 5_000).unwrap();
}

/// The marker write of a list, closed, executed and resolved, is in the
/// reader thread's next report; the recording side only stamps and closes.
#[test]
fn a_marked_pass_reaches_the_reader_threads_report() {
    use crate::measure::gpu_time::marker::Marker;
    use crate::measure::gpu_time::program::Cursor;
    use crate::measure::gpu_time::{marker_on, program_on};
    let device = enginehook_contract::test_card::warp().device();
    let queue = DirectQueue::create(&device).unwrap();
    crate::measure::gpu_time::init(&device, queue.raw());
    queue.time_gpu(&device, Lane::Direct);
    let mut fence = queue.create_fence(&device).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gpu-passes.tsv");
    marker_on::set_file(file.clone());
    let mut cursor = Cursor::for_list(false);
    let mut rows = String::new();
    for round in 1..=40 {
        // SAFETY: a live device.
        let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
        // SAFETY: a live device and allocator.
        let list: ID3D12GraphicsCommandList =
            unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }.unwrap();
        program_on::reserve(&mut cursor);
        assert!(cursor.block.is_some());
        let at = cursor.marker(Marker { cell: 3, value: 0xBEEF }).unwrap();
        program_on::stamp(&list, &cursor, at);
        program_on::close(&list, &mut cursor);
        assert!(cursor.block.is_none());
        // SAFETY: the open list.
        unsafe { list.Close() }.unwrap();
        queue.execute(&[Some(list.cast::<ID3D12CommandList>().unwrap())]).unwrap();
        fence.signal(round).unwrap();
        fence.wait_for(round, 5_000).unwrap();
        crate::measure::gpu_time::frame_presented();
        std::thread::sleep(std::time::Duration::from_millis(100));
        rows = std::fs::read_to_string(&file).unwrap();
        if rows.to_ascii_lowercase().contains("beef") {
            return;
        }
    }
    panic!("no row of the pass in {rows:?}");
}
