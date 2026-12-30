//! The cost of the list lifecycle and submission path, per frame of the in-city shape (~110 direct and ~105 compute lists).
//!
//! Two benches, both ignored by default (they print timings; the second
//! needs the GPU). Run alone, in release:
//! `cargo test --release -p enginehook-d3d12 --lib console::queue::tests_bench_submit -- --ignored --nocapture --test-threads=1`.
//!
//! - `list_books_per_frame`: this layer's own bookkeeping (the open and
//!   in-flight list tables the retirement reads), device-free.
//! - `host_calls_per_frame`: the host calls the same frame makes (list
//!   reset and close, execute, signal, queue wait, completed-value read), on
//!   the real adapter: the driver's floor this layer cannot go below.

use super::direct_lists::DirectLists;
use super::open_lists::OpenLists;
use std::hint::black_box;
use std::time::{Duration, Instant};

/// Direct and compute pool lists of one frame.
const DIRECT: usize = 110;
const COMPUTE: usize = 105;
const ROUNDS: usize = 2000;

/// A list box address: the boxes are 64-aligned and about 2 KiB apart.
fn key(index: usize) -> usize {
    0x0000_0210_4000_0000 + index * 0x7c0
}

fn best(mut run: impl FnMut() -> Duration) -> Duration {
    (0..12).map(|_| run()).min().unwrap()
}

#[test]
#[ignore = "prints timings; run alone in release"]
fn list_books_per_frame() {
    let lists: &'static OpenLists = Box::leak(Box::new(OpenLists::new()));
    let direct = lists.direct();
    let mut value = 0u64;
    let mut compute_value = [0u64; 4];
    let mut frame = |direct: &DirectLists, opens: &mut Duration, submits: &mut Duration, poll: &mut Duration| {
        let start = Instant::now();
        for index in 0..DIRECT {
            direct.opened(key(index)).unwrap();
        }
        for index in 0..COMPUTE {
            lists.opened(key(DIRECT + index)).unwrap();
        }
        *opens += start.elapsed();
        let start = Instant::now();
        // Three direct batches a frame.
        for batch in 0..3 {
            value += 1;
            direct.issue(value);
            for index in (0..DIRECT).filter(|i| i % 3 == batch) {
                direct.submitted(key(index), value);
            }
        }
        // Each compute list on its own submission, two queues in use.
        for index in 0..COMPUTE {
            let slot = index % 2;
            compute_value[slot] += 1;
            lists.issue(slot, compute_value[slot]);
            lists.submitted(key(DIRECT + index), slot, compute_value[slot]);
        }
        *submits += start.elapsed();
        let start = Instant::now();
        // The retirement's poll, once a frame: everything completed.
        black_box(direct.held(value));
        for slot in 0..4 {
            black_box(lists.compute(slot).unwrap().held(compute_value[slot]));
        }
        *poll += start.elapsed();
    };
    let mut report = (Duration::MAX, Duration::MAX, Duration::MAX);
    for _ in 0..12 {
        let (mut opens, mut submits, mut poll) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
        for _ in 0..ROUNDS {
            frame(direct, &mut opens, &mut submits, &mut poll);
        }
        report = (report.0.min(opens), report.1.min(submits), report.2.min(poll));
    }
    let per = |d: Duration| d.as_nanos() as f64 / ROUNDS as f64 / 1000.0;
    println!(
        "list books per frame ({DIRECT} direct + {COMPUTE} compute lists): opens {:.2} us, submits {:.2} us, retire poll {:.2} us, total {:.2} us",
        per(report.0),
        per(report.1),
        per(report.2),
        per(report.0 + report.1 + report.2),
    );
}

enginehook_contract::test_card::card_test! {
because "it times the card's driver";
fn host_calls_per_frame() {
    use windows::Win32::Graphics::Direct3D12::*;
    let device = enginehook_contract::test_card::card().device();
    const LISTS: usize = DIRECT + COMPUTE;
    const EXECUTES: usize = 35;
    let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
    // SAFETY: a live device; every call below takes live objects this test owns.
    unsafe {
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&desc).unwrap();
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let other: ID3D12Fence = device.CreateFence(u64::MAX - 1, D3D12_FENCE_FLAG_NONE).unwrap();
        let mut allocators = Vec::new();
        let mut lists = Vec::new();
        for _ in 0..LISTS {
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
            list.Close().unwrap();
            allocators.push(allocator);
            lists.push(list);
        }
        // One small copy per list: a list with no command costs the host
        // nothing to execute and would hide the execute's own cost.
        let buffer = |state| {
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: 4096,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut out: Option<ID3D12Resource> = None;
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out).unwrap();
            out.unwrap()
        };
        let (source, target) = (buffer(D3D12_RESOURCE_STATE_COPY_SOURCE), buffer(D3D12_RESOURCE_STATE_COPY_DEST));
        let handles: Vec<Option<ID3D12CommandList>> = lists.iter().map(|l| Some(l.clone().into())).collect();
        let mut value = 0u64;
        let drain = |queue: &ID3D12CommandQueue, value: &mut u64| {
            *value += 1;
            queue.Signal(&fence, *value).unwrap();
            crate::fence::block_until(&fence, *value).unwrap();
        };
        let round = |executes: usize, value: &mut u64| {
            let start = Instant::now();
            for allocator in &allocators {
                allocator.Reset().unwrap();
            }
            let allocator_reset = start.elapsed();
            let start = Instant::now();
            for (list, allocator) in lists.iter().zip(&allocators) {
                list.Reset(allocator, None).unwrap();
            }
            let reset = start.elapsed();
            for list in &lists {
                list.CopyBufferRegion(&target, 0, &source, 0, 64);
            }
            let start = Instant::now();
            for list in &lists {
                list.Close().unwrap();
            }
            let close = start.elapsed();
            let start = Instant::now();
            for chunk in handles.chunks(LISTS.div_ceil(executes)) {
                queue.ExecuteCommandLists(chunk);
            }
            let execute = start.elapsed();
            drain(&queue, value);
            (allocator_reset, reset, close, execute)
        };
        for executes in [EXECUTES, 8, 1] {
            let mut out = (Duration::MAX, Duration::MAX, Duration::MAX, Duration::MAX);
            for _ in 0..40 {
                let (a, r, c, e) = round(executes, &mut value);
                out = (out.0.min(a), out.1.min(r), out.2.min(c), out.3.min(e));
            }
            let us = |d: Duration| d.as_nanos() as f64 / 1000.0;
            println!(
                "host calls per frame, {LISTS} one-copy lists in {executes} executes: allocator resets {:.1} us, list resets {:.1} us, closes {:.1} us, executes {:.1} us ({:.1} us each)",
                us(out.0),
                us(out.1),
                us(out.2),
                us(out.3),
                us(out.3) / executes as f64,
            );
        }
        let signals = best(|| {
            let start = Instant::now();
            for _ in 0..EXECUTES {
                value += 1;
                queue.Signal(&fence, value).unwrap();
            }
            start.elapsed()
        });
        let waits = best(|| {
            let start = Instant::now();
            for _ in 0..EXECUTES {
                queue.Wait(&other, 1).unwrap();
            }
            start.elapsed()
        });
        let reads = best(|| {
            let start = Instant::now();
            for _ in 0..1000 {
                black_box(fence.GetCompletedValue());
            }
            start.elapsed()
        });
        let references = best(|| {
            let start = Instant::now();
            for handle in &handles {
                black_box(handle.clone());
            }
            start.elapsed()
        });
        println!(
            "host calls: Signal {:.2} us each, Wait (completed fence) {:.2} us each, GetCompletedValue {:.0} ns each, list AddRef+Release {:.0} ns each",
            signals.as_nanos() as f64 / 1000.0 / EXECUTES as f64,
            waits.as_nanos() as f64 / 1000.0 / EXECUTES as f64,
            reads.as_nanos() as f64 / 1000.0,
            references.as_nanos() as f64 / LISTS as f64,
        );
        value += 1;
        queue.Signal(&fence, value).unwrap();
        crate::fence::block_until(&fence, value).unwrap();
    }
}
}
