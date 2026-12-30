//! Per-call cost of the descriptor paths the title runs most often (CBV and
//! node SRV creates, view copies, table fills), each beside the bare D3D12
//! calls it issues: the difference is this layer's own cost.
//!
//! Ignored by default (it needs a device and publishes the process-wide
//! identity heap and arena); run it alone, in release:
//! `cargo test --release -p enginehook-d3d12 --lib descriptor::tests_bench_hot -- --ignored --nocapture --test-threads=1`.
//! Hot: the same 64 destinations again and again; cold: destinations spread
//! over the whole identity heap and the source heap.

use std::hint::black_box;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAGS, D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER, ID3D12DescriptorHeap,
    ID3D12Device,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::arena::{self, ArenaPlan};
use super::fill::FillBatch;
use super::heaps::{self, HeapRange};
use super::node_view::{self, NodeSrvDesc};
use super::view_word::WordTable;
use super::{arena_heap, identity, write};

/// Calls per round and rounds (the best round is reported).
const OPS: usize = 200_000;
const ROUNDS: usize = 7;
/// The identity heap's slots and its fake engine base (never dereferenced).
const VIEWS: u32 = 1 << 16;
const ENGINE_BASE: u64 = 0x7000_0000_0000;
/// A plain CPU heap's slots (the title's two 3128-entry heaps).
const PLAIN: u32 = 3128;
/// The arena's engine and native bytes.
const ENGINE: u64 = 4 << 20;
const NATIVE: u64 = ENGINE + 0x1_0000;

struct Rig {
    device: ID3D12Device,
    /// The last of six plain CPU heaps (the longest registry scan).
    source: usize,
    _heaps: Vec<ID3D12DescriptorHeap>,
    arena_cpu: usize,
    arena_gpu: u64,
    _host: arena_heap::ArenaHost,
}

fn rig() -> Rig {
    rig_on(crate::resource::tests::ring_test_device())
}

fn rig_on(device: ID3D12Device) -> Rig {
    identity::create(&device, ENGINE_BASE, u64::from(VIEWS) * 32, VIEWS).expect("identity heap");
    let mut kept = Vec::new();
    let mut source = 0;
    for _ in 0..6 {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: PLAIN,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        };
        // SAFETY: a live device and a complete description.
        let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&desc) }.expect("heap");
        // SAFETY: a live heap.
        source = unsafe { heap.GetCPUDescriptorHandleForHeapStart().ptr };
        let range = HeapRange { cpu_start: source, count: PLAIN, increment: 32, heap_type: 0, gpu_start: None, words: WordTable::NONE };
        heaps::register(range).expect("registered");
        kept.push(heap);
    }
    let flags = enginehook_contract::plan::BufferFlags { unordered_access: true, deny_shader_resource: false };
    let plan = enginehook_contract::plan::ArenaPlan::new(arena::VIEW_LEAD, NATIVE, flags, enginehook_contract::plan::Lifetime::Process);
    let host = arena_heap::make(&device, &plan.unwrap()).expect("arena");
    let base = host.cpu;
    arena::expect(ArenaPlan::new(base, ENGINE, NATIVE).unwrap()).unwrap();
    arena::register(host.gpu_va, NATIVE).unwrap();
    arena::register_resources(host.resources()).unwrap();
    // Source descriptors with a word each, so the fill reads real words.
    for i in 0..PLAIN {
        let at = source + i as usize * 32;
        write::create_cbv(&device, host.gpu_va + u64::from(i % 64) * 256, 256, at).expect("source cbv");
    }
    Rig { device, source, _heaps: kept, arena_cpu: base, arena_gpu: host.gpu_va, _host: host }
}

/// The best round's ns per call of `op(i)`.
fn time(name: &str, ops: usize, mut op: impl FnMut(usize)) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..ROUNDS {
        let start = Instant::now();
        for i in 0..ops {
            op(black_box(i));
        }
        best = best.min(start.elapsed().as_nanos() as f64 / ops as f64);
    }
    eprintln!("{name:<52} {best:>8.2} ns");
    best
}

/// A placed destination: hot cycles 64 slots, cold strides the heap.
fn placed(i: usize, cold: bool) -> usize {
    let slot = if cold { (i * 2_654_435_761) % VIEWS as usize } else { i % 64 };
    ENGINE_BASE as usize + slot * 32
}

fn raw_view(count: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(39),
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: 0x1688,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: count, StructureByteStride: 0, Flags: D3D12_BUFFER_SRV_FLAGS(1) },
        },
    }
}

#[test]
#[ignore = "benchmark"]
fn bench_hot_descriptor_paths() {
    hot_paths(rig());
}

/// The same with a device whose descriptor calls do nothing
/// ([`super::tests_bench_stub`]): no real GPU touched, this layer's time alone.
#[test]
#[ignore = "benchmark"]
fn bench_hot_descriptor_paths_on_warp() {
    hot_paths(rig_on(crate::descriptor::tests_bench_stub::device()));
}

fn hot_paths(r: Rig) {
    let device = &r.device;
    let heap = identity::get().unwrap();
    for cold in [false, true] {
        let tag = if cold { "cold" } else { "hot" };
        eprintln!("-- {tag}");
        // CBV create into the placed range.
        let cbv = time(&format!("create_cbv placed ({tag})"), OPS, |i| {
            let location = r.arena_gpu + (i as u64 % 1024) * 256;
            write::create_cbv(device, location, 0x90, placed(i, cold)).unwrap();
        });
        let floor = time(&format!("  floor: CreateCBV + CopySimple ({tag})"), OPS, |i| {
            let index = ((placed(i, cold) - ENGINE_BASE as usize) / 32) as u32;
            let desc = D3D12_CONSTANT_BUFFER_VIEW_DESC { BufferLocation: r.arena_gpu + (i as u64 % 1024) * 256, SizeInBytes: 256 };
            let staging = heap.staging_cpu(index);
            // SAFETY: a slot inside both identity heaps and a live buffer range.
            unsafe {
                device.CreateConstantBufferView(Some(&desc), staging);
                device.CopyDescriptorsSimple(1, heap.visible_cpu(index), staging, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            }
        });
        eprintln!("  layer: {:.2} ns", cbv - floor);
        // Node SRV (raw R32, the node builders' shape) into the placed range.
        let srv = time(&format!("create_node_srv raw placed ({tag})"), OPS, |i| {
            let desc = NodeSrvDesc { view: raw_view(32), node: (r.arena_cpu + (i % 1024) * 256) as u64 };
            assert!(node_view::create_node_srv(device, &desc, placed(i, cold)).unwrap());
        });
        let resource = node_view::view_resource(&(arena::resource().unwrap() as *mut core::ffi::c_void)).unwrap().clone();
        let floor = time(&format!("  floor: CreateSRV + CopySimple ({tag})"), OPS, |i| {
            let index = ((placed(i, cold) - ENGINE_BASE as usize) / 32) as u32;
            let mut desc = raw_view(32);
            desc.Anonymous.Buffer.FirstElement = (i as u64 % 1024) * 64;
            let staging = heap.staging_cpu(index);
            // SAFETY: as above.
            unsafe {
                device.CreateShaderResourceView(&resource, Some(&desc), staging);
                device.CopyDescriptorsSimple(1, heap.visible_cpu(index), staging, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            }
        });
        eprintln!("  layer: {:.2} ns", srv - floor);
        // A one-descriptor copy, plain CPU heap to the placed range.
        let copy = time(&format!("copy_simple plain->placed n=1 ({tag})"), OPS, |i| {
            let src = r.source + (i % PLAIN as usize) * 32;
            write::copy_simple(device, 1, placed(i, cold), src, 0).unwrap();
        });
        let floor = time(&format!("  floor: 2x CopySimple ({tag})"), OPS, |i| {
            let index = ((placed(i, cold) - ENGINE_BASE as usize) / 32) as u32;
            let src = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: r.source + (i % PLAIN as usize) * 32 };
            // SAFETY: as above.
            unsafe {
                device.CopyDescriptorsSimple(1, heap.staging_cpu(index), src, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
                device.CopyDescriptorsSimple(1, heap.visible_cpu(index), src, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            }
        });
        eprintln!("  layer: {:.2} ns", copy - floor);
        // A table fill of 16 records (two runs) from the plain heap.
        const RECORDS: usize = 16;
        let tables = OPS / RECORDS;
        let fill = time(&format!("fill 16 records, per table ({tag})"), tables, |t| {
            let table = placed(t * 1024, cold) & !(1024 * 32 - 1);
            let table = table.max(ENGINE_BASE as usize).min(ENGINE_BASE as usize + (VIEWS as usize - 1024) * 32);
            let mut batch = FillBatch::new(table).unwrap();
            for k in 0..RECORDS {
                let slot = if k < 8 { k } else { k + 4 } as u32;
                batch.push(slot, r.source + ((t * 37 + k * 11) % PLAIN as usize) * 32).unwrap();
            }
            batch.submit().unwrap();
        }) / RECORDS as f64;
        let mut dst = [D3D12_CPU_DESCRIPTOR_HANDLE::default(); 2];
        let sizes = [8u32, 8];
        let mut src = [D3D12_CPU_DESCRIPTOR_HANDLE::default(); RECORDS];
        let floor = time(&format!("  floor: CopyDescriptors 16, per table ({tag})"), tables, |t| {
            let table = placed(t * 1024, cold) & !(1024 * 32 - 1);
            let table = table.max(ENGINE_BASE as usize).min(ENGINE_BASE as usize + (VIEWS as usize - 1024) * 32);
            let index = ((table - ENGINE_BASE as usize) / 32) as u32;
            dst[0] = heap.visible_cpu(index);
            dst[1] = heap.visible_cpu(index + 12);
            for (k, s) in src.iter_mut().enumerate() {
                s.ptr = r.source + ((t * 37 + k * 11) % PLAIN as usize) * 32;
            }
            // SAFETY: two runs inside the visible heap, sixteen CPU sources.
            unsafe {
                device.CopyDescriptors(2, dst.as_ptr(), Some(sizes.as_ptr()), 16, src.as_ptr(), None, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            };
        }) / RECORDS as f64;
        eprintln!("  layer per record: {:.2} ns", fill - floor);
    }
    // The resource desc reads on the hot paths (node SRV check, host mesh range).
    time("GetDesc (arena buffer)", OPS, |_| {
        // SAFETY: a live buffer.
        black_box(unsafe { resource_desc(&r) });
    });
}

/// # Safety
/// The rig's arena buffer is live.
unsafe fn resource_desc(r: &Rig) -> u64 {
    let raw = arena::resource().unwrap() as *mut core::ffi::c_void;
    let resource = node_view::view_resource(&raw).unwrap();
    // SAFETY: a live buffer.
    let _ = r;
    unsafe { resource.GetDesc() }.Width
}

/// The table fill's one `CopyDescriptors` beside the same copies issued as
/// `CopyDescriptorsSimple` calls (one per record, one per contiguous run).
#[test]
#[ignore = "benchmark"]
fn bench_fill_copy_forms() {
    let r = rig();
    let device = &r.device;
    let heap = identity::get().unwrap();
    const N: usize = 16;
    let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
    for table in [0u32, 4096, 30_000] {
        eprintln!("-- table {table}");
        let src: Vec<_> = (0..N).map(|k| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: r.source + ((k * 11) % PLAIN as usize) * 32 }).collect();
        let dst_runs = [heap.visible_cpu(table), heap.visible_cpu(table + 12)];
        let sizes = [8u32, 8];
        time("CopyDescriptors 2 dst runs, 16 src singles (per record)", 20_000, |_| unsafe {
            device.CopyDescriptors(2, dst_runs.as_ptr(), Some(sizes.as_ptr()), N as u32, src.as_ptr(), None, kind)
        }) ;
        let dst1: Vec<_> = (0..N as u32).map(|k| heap.visible_cpu(table + if k < 8 { k } else { k + 4 })).collect();
        time("CopyDescriptors 16 dst singles, 16 src singles", 20_000, |_| unsafe {
            device.CopyDescriptors(N as u32, dst1.as_ptr(), None, N as u32, src.as_ptr(), None, kind)
        });
        time("16x CopyDescriptorsSimple(1)", 20_000, |_| unsafe {
            for k in 0..N {
                device.CopyDescriptorsSimple(1, dst1[k], src[k], kind);
            }
        });
        let one = [heap.visible_cpu(table)];
        let n16 = [16u32];
        let contiguous = [D3D12_CPU_DESCRIPTOR_HANDLE { ptr: r.source }];
        time("CopyDescriptors 1 run of 16 from 1 run of 16", 20_000, |_| unsafe {
            device.CopyDescriptors(1, one.as_ptr(), Some(n16.as_ptr()), 1, contiguous.as_ptr(), Some(n16.as_ptr()), kind)
        });
        time("CopyDescriptorsSimple(16)", 20_000, |_| unsafe { device.CopyDescriptorsSimple(16, one[0], contiguous[0], kind) });
        time("CopyDescriptors 1 dst, 1 src (n=1)", 20_000, |_| unsafe {
            device.CopyDescriptors(1, one.as_ptr(), None, 1, contiguous.as_ptr(), None, kind)
        });
    }
}

/// The node SRV create taken apart: each step's ns per call.
#[test]
#[ignore = "benchmark"]
fn bench_node_srv_steps() {
    use super::{compat, shape, view_word};
    let r = rig();
    let view = raw_view(32);
    let node = |i: usize| r.arena_cpu + (i % 1024) * 256;
    time("arena::node(node, 1)", OPS, |i| {
        black_box(arena::node(node(i), 1));
    });
    time("view_bytes", OPS, |_| {
        black_box(node_view::view_bytes(black_box(&view)).unwrap());
    });
    time("native_arm", OPS, |i| {
        black_box(node_view::native_arm(black_box(&view), (i % 1024) as u64 * 256).unwrap());
    });
    time("native_desc (desc form)", OPS, |i| {
        black_box(node_view::native_desc(black_box(&view), (i % 1024) as u64 * 256).unwrap());
    });
    time("element_start", OPS, |i| {
        black_box(arena::element_start(black_box((i % 1024) as u64 * 256), black_box(4)));
    });
    let raw = arena::view_resource(0).unwrap() as *mut core::ffi::c_void;
    let resource = node_view::view_resource(&raw).unwrap();
    time("GetDesc + check (before: per create)", OPS, |_| {
        // SAFETY: a live buffer.
        let desc = unsafe { resource.GetDesc() };
        black_box(compat::check(&desc, &shape::span(black_box(&view)).unwrap()).unwrap());
    });
    time("srv_word_at + srv_plan", OPS, |_| {
        let mut desc = *black_box(&view);
        let word = view_word::srv_word_at(&mut desc, false, 0).unwrap();
        black_box((word, view_word::srv_plan(&mut desc, Some(NATIVE)).unwrap()));
    });
    time("removal::view", OPS, |i| crate::removal::view(crate::removal::ViewKind::Srv, i, 39, 1));
    time("write::target placed", OPS, |i| {
        black_box(write::target(placed(i, false), 1).unwrap());
    });
    time("write::target plain (6th heap)", OPS, |i| {
        black_box(write::target(r.source + (i % 64) * 32, 1).unwrap());
    });
    let device = &r.device;
    let mut desc = raw_view(32);
    time("view::place (CreateSRV + copy + word)", OPS, |i| {
        desc.Anonymous.Buffer.FirstElement = (i as u64 % 1024) * 64;
        // SAFETY: a live buffer, a raw view inside it.
        super::view::place(device, placed(i, false), 1, |at| unsafe { device.CreateShaderResourceView(resource, Some(&desc), at) }).unwrap();
    });
    let heap = identity::get().unwrap();
    time("  floor: CreateSRV + CopySimple", OPS, |i| {
        desc.Anonymous.Buffer.FirstElement = (i as u64 % 1024) * 64;
        let index = ((placed(i, false) - ENGINE_BASE as usize) / 32) as u32;
        let staging = heap.staging_cpu(index);
        // SAFETY: as above.
        unsafe {
            device.CreateShaderResourceView(resource, Some(&desc), staging);
            device.CopyDescriptorsSimple(1, heap.visible_cpu(index), staging, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        }
    });
    time("create_node_srv", OPS, |i| {
        let desc = NodeSrvDesc { view: raw_view(32), node: (r.arena_cpu + (i % 1024) * 256) as u64 };
        node_view::create_node_srv(device, &desc, placed(i, false)).unwrap();
    });
    time("view::place_srv (decoded node view)", OPS, |i| {
        let native = node_view::NativeArm { format: 39, first: (i as u64 % 1024) * 64, count: 32, stride: 0, flags: 1 };
        super::view::place_srv(device, (resource, NATIVE), 0x1688, native, 0, placed(i, false)).unwrap();
    });
    // The slot's entry: the engine writes its desc one field per store right
    // before the call (this loop does the same through an opaque pointer);
    // a whole-struct copy then waits on those stores, field reads do not.
    let mut engine = core::mem::MaybeUninit::<NodeSrvDesc>::uninit();
    let at = black_box(engine.as_mut_ptr());
    let fill = |i: usize| {
        // SAFETY: `at` is this frame's 0x30-byte slot.
        unsafe {
            (*at).view.Format = DXGI_FORMAT(39);
            (*at).view.ViewDimension = D3D12_SRV_DIMENSION_BUFFER;
            (*at).view.Shader4ComponentMapping = 0x1688;
            (*at).view.Anonymous.Buffer.FirstElement = 0;
            (*at).view.Anonymous.Buffer.NumElements = 32;
            (*at).view.Anonymous.Buffer.StructureByteStride = 0;
            (*at).view.Anonymous.Buffer.Flags = D3D12_BUFFER_SRV_FLAGS(1);
            (*at).node = (r.arena_cpu + (i % 1024) * 256) as u64;
        }
    };
    time("engine desc: whole copy + create_node_srv (before)", OPS, |i| {
        fill(i);
        // SAFETY: as above.
        let desc = unsafe { black_box(at).cast_const().read_unaligned() };
        node_view::create_node_srv(device, &desc, placed(i, false)).unwrap();
    });
    time("engine desc: field reads + create_node_srv (now)", OPS, |i| {
        fill(i);
        // SAFETY: as above.
        let desc = unsafe { NodeSrvDesc::read(black_box(at).cast_const()) };
        node_view::create_node_srv(device, &desc, placed(i, false)).unwrap();
    });
    time("write_word placed", OPS, |i| {
        let at = placed(i, false);
        view_word::write_word(super::resolve::Target::Placed(((at - ENGINE_BASE as usize) / 32) as u32), at, 0, 1);
    });
}


enginehook_contract::test_card::card_test! {
because "it times the card's driver and the write-combined memory of its heap";
/// The table fill on the card: the driver's copy in its forms, what a locked
/// instruction after it costs, and this layer's fill beside them. Nothing is
/// submitted. Alone, in release:
/// `ENGINEHOOK_CARD_TEST=descriptor::tests_bench_hot::fill_cost_on_the_card`,
/// `cargo test --release -p enginehook-d3d12 --lib -- --exact --ignored --nocapture descriptor::tests_bench_hot::fill_cost_on_the_card`.
fn fill_cost_on_the_card() {
    fill_cost(rig_on(enginehook_contract::test_card::card().device()));
}
}

/// The same with a device whose descriptor calls do nothing: this layer's
/// time alone, in plain memory.
#[test]
#[ignore = "benchmark"]
fn fill_cost_on_warp() {
    fill_cost(rig_on(crate::descriptor::tests_bench_stub::device()));
}

fn fill_cost(r: Rig) {
    use std::sync::atomic::{AtomicU32, Ordering};
    let device = &r.device;
    let heap = identity::get().unwrap();
    let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
    // A table of the title: 13 records in two runs (slots 0..8 and 12..17).
    const N: usize = 13;
    const TABLES: usize = 20_000;
    let slot = |k: usize| if k < 8 { k } else { k + 4 } as u32;
    // Tables spread over the heap, as the title's blocks are.
    let table = |t: usize| ((t * 2_654_435_761) % (VIEWS as usize / 1024 - 1) * 1024) as u32;
    let source = |t: usize, k: usize| r.source + ((t * 37 + k * 11) % PLAIN as usize) * 32;
    let locked = AtomicU32::new(0);
    let lock = || {
        locked.fetch_add(1, Ordering::SeqCst);
    };
    let words = heap.visible_words();
    let mut src = [D3D12_CPU_DESCRIPTOR_HANDLE::default(); 64];
    let mut dst = [D3D12_CPU_DESCRIPTOR_HANDLE::default(); 64];
    eprintln!("-- the driver's copy, per table of {N} records");
    let mut copy = |name: &str, form: u32, before: bool, after: bool| {
        time(name, TABLES, |t| {
            let at = table(t);
            for k in 0..64 {
                src[k].ptr = source(t, k);
            }
            if before {
                lock();
            }
            // SAFETY: destinations inside the visible heap, CPU-only sources.
            unsafe {
                match form {
                    // Two runs, ascending: the fill's form.
                    0 => {
                        dst[0] = heap.visible_cpu(at);
                        dst[1] = heap.visible_cpu(at + 12);
                        device.CopyDescriptors(2, dst.as_ptr(), Some([8u32, 5].as_ptr()), N as u32, src.as_ptr(), None, kind);
                    }
                    // Two runs, the higher one first.
                    1 => {
                        dst[0] = heap.visible_cpu(at + 12);
                        dst[1] = heap.visible_cpu(at);
                        device.CopyDescriptors(2, dst.as_ptr(), Some([5u32, 8].as_ptr()), N as u32, src.as_ptr(), None, kind);
                    }
                    // Thirteen destinations of one.
                    2 => {
                        for k in 0..N {
                            dst[k] = heap.visible_cpu(at + slot(k));
                        }
                        device.CopyDescriptors(N as u32, dst.as_ptr(), None, N as u32, src.as_ptr(), None, kind);
                    }
                    // One simple copy a record.
                    3 => {
                        for k in 0..N {
                            device.CopyDescriptorsSimple(1, heap.visible_cpu(at + slot(k)), src[k], kind);
                        }
                    }
                    // One simple copy a record, the last slot first.
                    4 => {
                        for k in (0..N).rev() {
                            device.CopyDescriptorsSimple(1, heap.visible_cpu(at + slot(k)), src[k], kind);
                        }
                    }
                    // Sixteen records in one run.
                    5 => {
                        dst[0] = heap.visible_cpu(at);
                        device.CopyDescriptors(1, dst.as_ptr(), Some([16u32].as_ptr()), 16, src.as_ptr(), None, kind);
                    }
                    // Sixteen or sixty-four following slots, one destination a record.
                    6 | 8 => {
                        let n = if form == 6 { 16 } else { 64 };
                        for k in 0..n {
                            dst[k] = heap.visible_cpu(at + k as u32);
                        }
                        device.CopyDescriptors(n as u32, dst.as_ptr(), None, n as u32, src.as_ptr(), None, kind);
                    }
                    // Sixty-four records in one run.
                    7 => {
                        dst[0] = heap.visible_cpu(at);
                        device.CopyDescriptors(1, dst.as_ptr(), Some([64u32].as_ptr()), 64, src.as_ptr(), None, kind);
                    }
                    // Thirteen records in runs of 1, 2, 4 and 6 with gaps between.
                    9 => {
                        for (run, first) in [0u32, 3, 8, 20].into_iter().enumerate() {
                            dst[run] = heap.visible_cpu(at + first);
                        }
                        device.CopyDescriptors(4, dst.as_ptr(), Some([1u32, 2, 4, 6].as_ptr()), N as u32, src.as_ptr(), None, kind);
                    }
                    // The same thirteen slots, one destination a record.
                    _ => {
                        for (k, slot) in [0u32, 3, 4, 8, 9, 10, 11, 20, 21, 22, 23, 24, 25].into_iter().enumerate() {
                            dst[k] = heap.visible_cpu(at + slot);
                        }
                        device.CopyDescriptors(N as u32, dst.as_ptr(), None, N as u32, src.as_ptr(), None, kind);
                    }
                }
            }
            if after {
                lock();
            }
        })
    };
    let runs = copy("CopyDescriptors, 2 runs", 0, false, false);
    let runs_locked = copy("  then a locked instruction", 0, false, true);
    copy("  a locked instruction before", 0, true, false);
    copy("CopyDescriptors, 2 runs, higher first", 1, false, false);
    copy("CopyDescriptors, 13 destinations of one", 2, false, false);
    let simple = copy("13x CopyDescriptorsSimple(1)", 3, false, false);
    copy("  then a locked instruction", 3, false, true);
    copy("13x CopyDescriptorsSimple(1), last slot first", 4, false, false);
    copy("CopyDescriptors, one run of 16", 5, false, false);
    copy("  then a locked instruction", 5, false, true);
    eprintln!("  a locked instruction after the copy costs {:.1} ns; simple copies cost {:+.1} ns", runs_locked - runs, simple - runs);
    eprintln!("-- runs against one destination a record, by the length of the runs");
    let run16 = copy("16 records: one run", 5, false, false);
    let each16 = copy("16 records: 16 destinations of one", 6, false, false);
    let run64 = copy("64 records: one run", 7, false, false);
    let each64 = copy("64 records: 64 destinations of one", 8, false, false);
    let mixed = copy("13 records: runs of 1, 2, 4 and 6", 9, false, false);
    let mixed_each = copy("13 records, the same slots: 13 destinations of one", 10, false, false);
    eprintln!(
        "  one destination a record against runs: {:+.1} ns at 16, {:+.1} at 64, {:+.1} at mixed runs",
        each16 - run16,
        each64 - run64,
        mixed_each - mixed
    );
    eprintln!("-- the view words (VRAM), per table of {N}");
    let put = |t: usize| {
        let at = table(t);
        for k in 0..N {
            words.set(at + slot(k), 1 + k as u32);
        }
    };
    let alone = time("13 words", TABLES, |t| put(t));
    let then = time("  then a locked instruction", TABLES, |t| {
        put(t);
        lock();
    });
    eprintln!("  a locked instruction after the words costs {:.1} ns", then - alone);
    eprintln!("-- words and copy together, per table");
    let mut both = |name: &str, first: bool, between: bool, after: bool| {
        time(name, TABLES, |t| {
            let at = table(t);
            for k in 0..N {
                src[k].ptr = source(t, k);
            }
            if first {
                lock();
            }
            put(t);
            if between {
                lock();
            }
            dst[0] = heap.visible_cpu(at);
            dst[1] = heap.visible_cpu(at + 12);
            // SAFETY: as above.
            unsafe { device.CopyDescriptors(2, dst.as_ptr(), Some([8u32, 5].as_ptr()), N as u32, src.as_ptr(), None, kind) };
            if after {
                lock();
            }
        })
    };
    let bare = both("words, copy", false, false, false);
    let old = both("words, locked, copy, locked (the order before)", false, true, true);
    let around = both("locked, words, copy, locked", true, false, true);
    let entry = both("locked, words, copy (the order now)", true, false, false);
    eprintln!("  before {old:.1}, lock around {around:.1}, now {entry:.1}, no lock {bare:.1} ns");
    eprintln!("-- this layer's fill, per table of {N}");
    let fill = |t: usize, submit: bool| {
        let at = ENGINE_BASE as usize + table(t) as usize * 32;
        let mut batch = FillBatch::new(at).unwrap();
        for k in 0..N {
            batch.push(slot(k), source(t, k)).unwrap();
        }
        if submit {
            batch.submit().unwrap();
        }
    };
    time("a batch taken and given back, no record", TABLES, |t| {
        black_box(FillBatch::new(ENGINE_BASE as usize + table(t) as usize * 32).unwrap());
    });
    let planned = time("13 records planned, no copy", TABLES, |t| fill(t, false));
    let whole = time("the whole fill", TABLES, |t| fill(t, true));
    let whole_locked = time("  then a locked instruction", TABLES, |t| {
        fill(t, true);
        lock();
    });
    eprintln!("  plan {planned:.1}, words and copy {:.1}, a locked instruction after the fill {:.1} ns", whole - planned, whole_locked - whole);
    // In the loops above the next table's own entry (a locked exchange) comes
    // some 100 ns after this table's stores and pays their wait. In the game
    // the title's bind and draw come between: plain work is put between the
    // tables here, and its own time taken off.
    let work = |n: u32, i: usize| {
        let mut x = i as u32;
        for _ in 0..n {
            x = black_box(x.wrapping_mul(31).wrapping_add(7));
        }
        black_box(x);
    };
    for n in [300u32, 3000] {
        let alone = time(&format!("{n} plain instructions"), TABLES, |t| work(n, t));
        let spaced = time("  the whole fill before them", TABLES, |t| {
            fill(t, true);
            work(n, t);
        });
        let spaced_locked = time("  the whole fill and a locked instruction before them", TABLES, |t| {
            fill(t, true);
            lock();
            work(n, t);
        });
        eprintln!(
            "  the fill with {n} instructions to the next table: {:.1} ns, with a locked instruction at its end (as before) {:.1} ns",
            spaced - alone,
            spaced_locked - alone
        );
    }
    eprintln!("-- one record copied to the placed range (the title's 0xC0 copy)");
    let one = time("copy_simple", OPS, |i| {
        write::copy_simple(device, 1, placed(i, true), r.source + (i % PLAIN as usize) * 32, 0).unwrap();
    });
    let one_locked = time("  then a locked instruction", OPS, |i| {
        write::copy_simple(device, 1, placed(i, true), r.source + (i % PLAIN as usize) * 32, 0).unwrap();
        lock();
    });
    eprintln!("  a locked instruction after it costs {:.1} ns", one_locked - one);
    const SHARED: usize = 64;
    eprintln!("-- a table recording threads share, {SHARED} records");
    let place = |t: usize| ENGINE_BASE as usize + table(t) as usize * 32;
    let singles = time("one copy a record (before)", 2_000, |t| {
        for k in 0..SHARED {
            write::copy_simple(device, 1, place(t) + k * 32, source(t, k), 0).unwrap();
        }
    });
    let written = |t: usize| (0..SHARED as u32).map(|k| heap.staging_words().get(table(t) + k)).collect::<Vec<_>>();
    let before = written(7);
    let batch = |t: usize| {
        let mut batch = FillBatch::new(place(t)).unwrap();
        for k in 0..SHARED {
            batch.push(k as u32, source(t, k)).unwrap();
        }
        batch.submit_shared().unwrap();
    };
    (0..SHARED as u32).for_each(|k| heap.set_word(table(7) + k, 0xDEAD));
    batch(7);
    assert_eq!(written(7), before, "a batch writes the words the single copies wrote");
    let one_batch = time("one batch under the same locks", 2_000, batch);
    eprintln!("  a record: {:.1} ns before, {:.1} ns in the batch", singles / SHARED as f64, one_batch / SHARED as f64);
}
