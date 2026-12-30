//! The hang report's trail through the console list, on a real D3D12 device.
//! Each test registers the process's one trail buffer: run alone.

use super::tests::{as_this, drop_proven, live_list};
use super::*;
use crate::measure::gpu_trail::{self, TrailBlock, TRAIL_BYTES};
use crate::queue::DirectQueue;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

const VISIBLE: u32 = 0x7d71_34f2;

fn buffer(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, bytes: u64, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let mut out: Option<ID3D12Resource> = None;
    // SAFETY: plain creation arguments that outlive the call.
    unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out) }.unwrap();
    out.unwrap()
}

/// A mapped readback buffer: its resource, CPU base and GPU address.
fn mapped(device: &ID3D12Device, bytes: u64) -> (ID3D12Resource, u64, u64) {
    let resource = buffer(device, D3D12_HEAP_TYPE_READBACK, bytes, D3D12_RESOURCE_STATE_COPY_DEST);
    let mut cpu = std::ptr::null_mut();
    // SAFETY: a live readback buffer, mapped for its life.
    unsafe { resource.Map(0, None, Some(&mut cpu)) }.unwrap();
    // SAFETY: a live buffer.
    let va = unsafe { resource.GetGPUVirtualAddress() };
    (resource, cpu as u64, va)
}

fn finish(device: &ID3D12Device, queue: &DirectQueue) {
    // SAFETY: a live device and queue; a null event blocks until the value.
    unsafe {
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.raw().Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, Default::default()).unwrap();
    }
}

fn execute(queue: &DirectQueue, list: *mut ConsoleList) {
    // SAFETY: the live box of the test, on this thread only.
    let list = unsafe { &mut *list };
    list.close_native().unwrap();
    queue.execute(&[Some(list.part(0).unwrap().raw().cast().unwrap())]).unwrap();
}

/// The whole path on the software device: marker slot, close, execute,
/// report; and the cells still read after the device is removed.
#[test]
#[ignore = "registers the process's trail and marker blocks: run alone (WARP)"]
fn the_report_names_the_unfinished_pass_after_a_removal_on_warp() {
    let device = crate::texture::gpu_detile::tests::create_warp_device();
    let queue = DirectQueue::create(&device).unwrap();
    let (_trail, cpu, gpu_va) = mapped(&device, TRAIL_BYTES);
    gpu_trail::register(TrailBlock { cpu, gpu_va, bytes: TRAIL_BYTES }).unwrap();
    assert_eq!(gpu_trail::register(TrailBlock { cpu, gpu_va, bytes: TRAIL_BYTES }), Err(gpu_trail::TRAIL_SECOND));
    let (_markers, marks, marks_va) = mapped(&device, 216);
    register_marker_block(MarkerBlock { cpu: marks, gpu_va: marks_va, bytes: 216 }).unwrap();

    // A list that finishes: build work, then the pass marker.
    let (done, _a) = live_list(&device);
    trail::accel(as_this(done));
    // SAFETY: the live box, on this thread only.
    let first = unsafe { &*done }.trail.open();
    assert_eq!(write_32bit_value_bottom_of_pipe_x(as_this(done), marks, 55, 0, 0), S_OK);
    // SAFETY: as above.
    assert_eq!(unsafe { &*done }.trail.open(), first, "the frame value names no pass");
    assert_eq!(write_32bit_value_bottom_of_pipe_x(as_this(done), marks + 4, VISIBLE, 0, 0), S_OK);
    // SAFETY: as above.
    assert_eq!(unsafe { &*done }.trail.open(), first + 1);
    execute(&queue, done);
    // A list that starts a stretch and never ends it.
    let (stuck, _b) = live_list(&device);
    // SAFETY: as above.
    assert!(gpu_trail::present_begin(unsafe { &*stuck }.native().unwrap().raw()).is_some());
    execute(&queue, stuck);
    finish(&device, &queue);
    // A list the GPU never reaches.
    let (never, _c) = live_list(&device);
    trail::accel(as_this(never));
    // SAFETY: as above.
    unsafe { &mut *never }.close_native().unwrap();

    // SAFETY: a live device of the test's own.
    unsafe { device.cast::<ID3D12Device5>().unwrap().RemoveDevice() };
    let lines = gpu_trail::report();
    println!("{}", lines.join("\n"));
    assert!(lines[0].starts_with("queue=direct executing 1/1: pass=enginehook-present"), "{}", lines[0]);
    assert!(lines[1].starts_with("queue=direct executing=1 not-reached=1 last-finished: pass=\"dl_gbuf_visible\""), "{}", lines[1]);
    assert!(lines[2].starts_with("queue=compute executing=0"), "{}", lines[2]);
    assert_eq!(lines[3], "title markers (direct queue): frame 55 stopped here, last pass begun=\"dl_gbuf_visible\"(0x7d7134f2);");
    for list in [done, stuck, never] {
        drop_proven(list);
    }
}

/// A long pass is split every `SPLIT_DRAWS` draws, on the software device: the report
/// names the piece that did not finish, and the stop block repeats it.
#[test]
#[ignore = "registers the process's trail block: run alone (WARP)"]
fn a_pass_of_many_draws_is_split_and_the_stop_names_the_piece_on_warp() {
    let device = crate::texture::gpu_detile::tests::create_warp_device();
    let queue = DirectQueue::create(&device).unwrap();
    let (_trail, cpu, gpu_va) = mapped(&device, TRAIL_BYTES);
    gpu_trail::register(TrailBlock { cpu, gpu_va, bytes: TRAIL_BYTES }).unwrap();
    let (list, _a) = live_list(&device);
    trail::accel(as_this(list));
    // SAFETY: the live box, on this thread only.
    let open = || unsafe { &*list }.trail.open();
    let first = open();
    for n in 1..=300 {
        assert!(super::recording::count_draw(as_this(list)));
        assert_eq!(open(), first + n / trail::SPLIT_DRAWS);
    }
    // The last piece never ends: the close below is the host's.
    // SAFETY: as above; a live open host list.
    let native = unsafe { &*list }.native().unwrap().raw().clone();
    unsafe { native.Close() }.unwrap();
    queue.execute(&[Some(native.cast().unwrap())]).unwrap();
    finish(&device, &queue);
    let lines = gpu_trail::report();
    println!("{}", lines.join("\n"));
    assert!(lines[0].starts_with("queue=direct executing 1/1: ") && lines[0].ends_with(&format!("seq={}", first + 300 / trail::SPLIT_DRAWS)), "{}", lines[0]);
    assert!(lines[1].contains("last-finished: ") && lines[1].contains(&format!("work={} ", trail::SPLIT_DRAWS)), "{}", lines[1]);

    crate::removal::watch(&device);
    let mut live = String::new();
    crate::removal::stop_lines(&mut live);
    crate::removal::crash_lines(&mut live);
    assert_eq!(live, "", "nothing on a live device");
    // SAFETY: a live device of the test's own.
    unsafe { device.cast::<ID3D12Device5>().unwrap().RemoveDevice() };
    let mut out = String::new();
    crate::removal::stop_lines(&mut out);
    assert!(out.starts_with("device removed reason=0x"), "{out}");
    assert!(out.contains("gpu-trail queue=direct executing 1/1: "), "{out}");
    let mut crash = String::new();
    crate::removal::crash_lines(&mut crash);
    assert!(crash.starts_with(&out) && crash.contains("memory: "), "{crash}");
    std::mem::forget(native);
}

/// A run of builds is one stretch, apart from the work around it, on the
/// software device.
#[test]
#[ignore = "registers the process's trail block: run alone (WARP)"]
fn a_run_of_builds_has_a_stretch_of_its_own_on_warp() {
    let device = crate::texture::gpu_detile::tests::create_warp_device();
    let (_trail, cpu, gpu_va) = mapped(&device, TRAIL_BYTES);
    gpu_trail::register(TrailBlock { cpu, gpu_va, bytes: TRAIL_BYTES }).unwrap();
    let (list, _a) = live_list(&device);
    // SAFETY: the live box, on this thread only.
    let open = || unsafe { &*list }.trail.open();
    trail::bound(as_this(list));
    let work = open();
    assert_ne!(work, 0);
    trail::accel(as_this(list));
    trail::accel(as_this(list));
    assert_eq!(open(), work + 1, "two builds in a row are one run");
    trail::bound(as_this(list));
    assert_eq!(open(), work + 2, "the next bind ends the run");
    trail::bound(as_this(list));
    assert_eq!(open(), work + 2);
    trail::accel(as_this(list));
    assert_eq!(open(), work + 3, "a second run");
    // SAFETY: as above.
    unsafe { &mut *list }.close_native().unwrap();
    drop_proven(list);
}

/// A compute list's dispatches in the report, on the software device: one
/// step finished, one started and never ended.
#[test]
#[ignore = "registers the process's trail blocks: run alone (WARP)"]
fn the_report_names_the_dispatch_of_an_unfinished_compute_list_on_warp() {
    use crate::command::Allocator;
    use crate::queue::Compute;
    use crate::measure::gpu_trail::steps::{self, Work, STEP_BYTES};
    let device = crate::texture::gpu_detile::tests::create_warp_device();
    let queue = crate::queue::ComputeQueue::create(&device).unwrap();
    let (_trail, cpu, gpu_va) = mapped(&device, TRAIL_BYTES);
    gpu_trail::register(TrailBlock { cpu, gpu_va, bytes: TRAIL_BYTES }).unwrap();
    let (_steps, cpu, gpu_va) = mapped(&device, STEP_BYTES);
    steps::register(TrailBlock { cpu, gpu_va, bytes: STEP_BYTES }).unwrap();

    let allocator = Allocator::<Compute>::create(&device).unwrap();
    // SAFETY: the allocator outlives the list.
    let borrowed = unsafe { AllocatorRef::from_raw(allocator.raw().as_raw()) };
    let list = try_create(std::ptr::from_ref(&device), ListKind::Compute, Some(borrowed)).unwrap();
    trail::accel(as_this(list));
    // SAFETY: the live box, on this thread only.
    let one = unsafe { &mut *list };
    let native = one.native().unwrap();
    trail::step(as_this(list), native, Work::Dispatch([3, 2, 1]), None, || {});
    // The indirect record as the title leaves it: in a buffer of its own, at
    // an offset.
    let records = buffer(&device, D3D12_HEAP_TYPE_UPLOAD, 256, D3D12_RESOURCE_STATE_GENERIC_READ);
    // SAFETY: a live upload buffer of 256 bytes, mapped for this write only.
    unsafe {
        let mut at = std::ptr::null_mut();
        records.Map(0, None, Some(&mut at)).unwrap();
        at.cast::<u32>().add(16).cast::<[u32; 3]>().write_volatile([642, 1, 1]);
        records.Unmap(0, None);
    }
    assert!(trail::step_begin(as_this(list), native, Work::Indirect(0x40), Some((&records, 64))).is_some());
    // The stretch itself never ends either: the close below is the host's.
    // SAFETY: a live open host list.
    unsafe { native.raw().Close() }.unwrap();
    queue.execute(&[Some(native.raw().cast().unwrap())]).unwrap();
    // SAFETY: a live device and queue; a null event blocks until the value.
    unsafe {
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.raw().Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, Default::default()).unwrap();
    }
    let lines = gpu_trail::report();
    println!("{}", lines.join("\n"));
    assert!(lines[1].starts_with("queue=compute executing 1/1: "), "{}", lines[1]);
    assert!(
        lines[3].ends_with("(2): 1:done cs:0000000000000000 3x2x1; 2:RUNNING cs:0000000000000000 indirect@0x40=642x1x1;"),
        "{}",
        lines[3]
    );
    std::mem::forget(allocator);
}

enginehook_contract::test_card::card_test! {
because "it times the card";
/// GPU and CPU time of one frame's stretches on the card: the same small
/// copies bare, with the title's own marker write alone (cell 0) and with a
/// stretch boundary added to it (cell 1).
fn bench_a_frame_of_stretches() {
    bench(&enginehook_contract::test_card::card().device());
}
}

/// The same on the software device: only its CPU column says something (the
/// layer's bookkeeping; the driver's part is WARP's).
#[test]
#[ignore = "registers the trail and prints timings: run alone in release (WARP)"]
fn bench_a_frame_of_stretches_on_warp() {
    bench(&crate::texture::gpu_detile::tests::create_warp_device());
}

fn bench(device: &ID3D12Device) {
    const FRAME: u32 = 120;
    const ROUNDS: usize = 200;
    let queue = DirectQueue::create(device).unwrap();
    let (_trail, cpu, gpu_va) = mapped(device, TRAIL_BYTES);
    gpu_trail::register(TrailBlock { cpu, gpu_va, bytes: TRAIL_BYTES }).unwrap();
    let (_markers, marks, marks_va) = mapped(device, 216);
    register_marker_block(MarkerBlock { cpu: marks, gpu_va: marks_va, bytes: 216 }).unwrap();
    let source = buffer(device, D3D12_HEAP_TYPE_DEFAULT, 1 << 16, D3D12_RESOURCE_STATE_COMMON);
    let target = buffer(device, D3D12_HEAP_TYPE_DEFAULT, 1 << 16, D3D12_RESOURCE_STATE_COMMON);
    let (stamps, ticks, _) = mapped(device, 16);
    let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 };
    let mut heap: Option<ID3D12QueryHeap> = None;
    // SAFETY: a live device and the out slot.
    unsafe { device.CreateQueryHeap(&desc, &mut heap) }.unwrap();
    let heap = heap.unwrap();
    // SAFETY: a live queue.
    let hz = unsafe { queue.raw().GetTimestampFrequency() }.unwrap() as f64;
    let round = |cell: Option<u64>| {
        let (list, _allocator) = live_list(device);
        // SAFETY: the live box, on this thread only.
        let native = unsafe { &*list }.native().unwrap();
        // SAFETY: a recording list and live resources throughout.
        unsafe { native.raw().EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
        let cpu = std::time::Instant::now();
        for i in 0..FRAME {
            if let Some(cell) = cell {
                assert_eq!(write_32bit_value_bottom_of_pipe_x(as_this(list), marks + 4 * cell, i + 1, 0, 0), S_OK);
            }
            // SAFETY: as above.
            unsafe { native.raw().CopyBufferRegion(&target, 0, &source, 0, 1 << 16) };
        }
        let cpu = cpu.elapsed().as_secs_f64() * 1e6;
        // SAFETY: as above.
        unsafe {
            native.raw().EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            native.raw().ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &stamps, 0);
        }
        execute(&queue, list);
        finish(device, &queue);
        drop_proven(list);
        // SAFETY: the mapped 16 bytes, final after the fence.
        let [begin, end] = unsafe { (ticks as *const [u64; 2]).read_volatile() };
        ((end - begin) as f64 / hz * 1e6, cpu)
    };
    let mut best = [(f64::MAX, f64::MAX); 3];
    for _ in 0..ROUNDS {
        for (best, cell) in best.iter_mut().zip([None, Some(0), Some(1)]) {
            let (gpu, cpu) = round(cell);
            *best = (best.0.min(gpu), best.1.min(cpu));
        }
    }
    println!("{FRAME} boundaries, best of {ROUNDS}, us per frame:");
    for (name, (gpu, cpu)) in ["bare", "title marker", "title marker + stretch"].into_iter().zip(best) {
        println!("  {name:<24} gpu {gpu:>8.2} cpu {cpu:>8.2}");
    }
}
