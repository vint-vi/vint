//! Micro-benchmarks of the descriptor copy path (ignored: run with
//! `cargo test -p enginehook-d3d12 --release -- --ignored --test-threads=1 bench_`).
//! They register six plain CPU view heaps (the title's count) in the global
//! registry and time 1M operations against the last one (the longest scan).

use std::hint::black_box;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    ID3D12DescriptorHeap,
};

use super::heaps::{self, HeapRange};
use super::view_word::WordTable;
use super::write;

const OPS: u32 = 1_000_000;
const COUNT: u32 = 3128;

fn heaps_for_bench() -> (windows::Win32::Graphics::Direct3D12::ID3D12Device, Vec<(ID3D12DescriptorHeap, usize, usize)>) {
    let device = crate::resource::tests::ring_test_device();
    let heaps = (0..6)
        .map(|_| {
            let desc = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: COUNT,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                NodeMask: 0,
            };
            // SAFETY: a live device and a complete description.
            let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&desc) }.expect("heap");
            // SAFETY: a live heap.
            let cpu = unsafe { heap.GetCPUDescriptorHandleForHeapStart().ptr };
            let range = HeapRange { cpu_start: cpu, count: COUNT, increment: 32, heap_type: 0, gpu_start: None, words: WordTable::NONE };
            let index = heaps::register(range).expect("registered");
            (heap, cpu, index)
        })
        .collect();
    (device, heaps)
}

fn report(name: &str, start: Instant) {
    let ns = start.elapsed().as_nanos() as f64 / f64::from(OPS);
    eprintln!("{name}: {ns:.2} ns/op");
}

#[test]
#[ignore = "benchmark"]
fn bench_copy_path() {
    let (device, heaps) = heaps_for_bench();
    let (src, dst) = (heaps[5].1, heaps[4].1);
    let start = Instant::now();
    for i in 0..OPS {
        black_box(write::target(black_box(src + (i % 1024) as usize * 32), 1).expect("target"));
    }
    report("classify (last of 6 heaps)", start);
    let start = Instant::now();
    for i in 0..OPS {
        let at = (i % 1024) as usize * 32;
        write::copy_simple(&device, 1, black_box(dst + at), black_box(src + at), 0).expect("copy");
    }
    report("copy_simple count=1 native->native", start);
    let start = Instant::now();
    for i in 0..OPS / 8 {
        let at = (i % 256) as usize * 8 * 32;
        write::copy_simple(&device, 8, black_box(dst + at), black_box(src + at), 0).expect("copy");
    }
    let ns = start.elapsed().as_nanos() as f64 / f64::from(OPS / 8);
    eprintln!("copy_simple count=8 native->native: {ns:.2} ns/op");
    for (_, _, index) in &heaps {
        heaps::retire(*index);
    }
}
