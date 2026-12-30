//! GPU cost probes on the real adapter (no debug layer): what the measuring
//! build's own timestamps cost, what an `ExecuteCommandLists` boundary costs,
//! and what the depth UAV companion copies cost at the frame's sizes.
//! Ignored by default (they need the GPU and print timings):
//! `cargo test -p enginehook-d3d12 --lib gpu_time::tests_bench -- --ignored --nocapture --test-threads=1`.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

/// Lists per frame and work items per list.
const LISTS: usize = 200;
const PER_LIST: usize = 10;
const REPEATS: usize = 15;

const SHADER: &str = r"
RWStructuredBuffer<uint> o : register(u0);
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint v = id.x;
    [loop] for (uint i = 0; i < 400; i++) { v = v * 1664525u + 1013904223u; }
    o[id.x & 0xFFFF] = v;
}";

struct Gpu {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    value: u64,
    event: HANDLE,
    frequency: u64,
}

impl Gpu {
    fn new() -> Self {
        let device = enginehook_contract::test_card::card().device();
        let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&desc) }.unwrap();
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let event = unsafe { CreateEventW(None, false, false, None) }.unwrap();
        let frequency = unsafe { queue.GetTimestampFrequency() }.unwrap();
        Self { device, queue, fence, value: 0, event, frequency }
    }

    fn list(&self) -> ID3D12GraphicsCommandList {
        let allocator: ID3D12CommandAllocator =
            unsafe { self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
        let list: ID3D12GraphicsCommandList =
            unsafe { self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }.unwrap();
        // The allocator lives as long as the list (one recording, executed again and again).
        std::mem::forget(allocator);
        list
    }

    fn wait(&mut self) {
        self.value += 1;
        unsafe {
            self.queue.Signal(&self.fence, self.value).unwrap();
            self.fence.SetEventOnCompletion(self.value, self.event).unwrap();
            WaitForSingleObject(self.event, INFINITE);
        }
    }

    fn buffer(&self, heap: D3D12_HEAP_TYPE, bytes: u64, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        };
        let mut out: Option<ID3D12Resource> = None;
        unsafe {
            self.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                state,
                None,
                &mut out,
            )
        }
        .unwrap();
        out.unwrap()
    }

    fn texture(&self, format: DXGI_FORMAT, w: u64, h: u32, slices: u16, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: w,
            Height: h,
            DepthOrArraySize: slices,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: flags,
            ..Default::default()
        };
        let mut out: Option<ID3D12Resource> = None;
        unsafe {
            self.device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                state,
                None,
                &mut out,
            )
        }
        .unwrap();
        out.unwrap()
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.event) };
    }
}

/// A timestamp heap with a mapped readback copy; `[0]` begin, `[1]` end.
struct Stamps {
    _heap: ID3D12QueryHeap,
    readback: ID3D12Resource,
    begin: ID3D12GraphicsCommandList,
    end: ID3D12GraphicsCommandList,
}

impl Stamps {
    fn new(gpu: &Gpu, count: u32) -> Self {
        let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count, NodeMask: 0 };
        let mut heap: Option<ID3D12QueryHeap> = None;
        unsafe { gpu.device.CreateQueryHeap(&desc, &mut heap) }.unwrap();
        let heap = heap.unwrap();
        let readback = gpu.buffer(D3D12_HEAP_TYPE_READBACK, 8 * u64::from(count), D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        let begin = gpu.list();
        unsafe {
            begin.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            begin.Close().unwrap();
        }
        let end = gpu.list();
        unsafe {
            end.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            end.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &readback, 0);
            end.Close().unwrap();
        }
        Self { _heap: heap, readback, begin, end }
    }

    fn microseconds(&self, gpu: &Gpu) -> f64 {
        let mut mapped = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: 16 };
        unsafe { self.readback.Map(0, Some(&range), Some(&mut mapped)) }.unwrap();
        let values = unsafe { std::slice::from_raw_parts(mapped.cast::<u64>(), 2) };
        let ticks = values[1].saturating_sub(values[0]);
        unsafe { self.readback.Unmap(0, None) };
        ticks as f64 * 1e6 / gpu.frequency as f64
    }
}

fn compute_pipeline(gpu: &Gpu) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let code = crate::test_process::compiler::compile_hlsl(SHADER, "bench", "main", "cs_5_0", "bench-compiler", "bench-compile")
        .expect("d3dcompiler_47");
    let param = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 1, pParameters: &param, ..Default::default() };
    let mut blob: Option<ID3DBlob> = None;
    unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None) }.unwrap();
    let blob = blob.unwrap();
    let bytes = unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) };
    let root: ID3D12RootSignature = unsafe { gpu.device.CreateRootSignature(0, bytes) }.unwrap();
    let pso_desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
        ..Default::default()
    };
    let pso: ID3D12PipelineState = unsafe { gpu.device.CreateComputePipelineState(&pso_desc) }.unwrap();
    (root, pso)
}

/// How each recorded list is instrumented.
#[derive(Clone, Copy, PartialEq)]
enum Probe {
    /// The engine's work only (the product build).
    None,
    /// One timestamp per work item (program/pass run boundaries) and two
    /// resolves at the list's close (the pass and program blocks).
    PerListResolve,
    /// The same timestamps, no resolve in the list.
    StampsOnly,
}

fn record(gpu: &Gpu, root: &ID3D12RootSignature, pso: &ID3D12PipelineState, out: &ID3D12Resource, probe: Probe, q: &(ID3D12QueryHeap, ID3D12Resource), index: usize) -> ID3D12GraphicsCommandList {
    let list = gpu.list();
    let base = (index * (PER_LIST + 1) * 2) as u32;
    unsafe {
        list.SetComputeRootSignature(root);
        list.SetPipelineState(pso);
        list.SetComputeRootUnorderedAccessView(0, out.GetGPUVirtualAddress());
        for item in 0..PER_LIST {
            if probe != Probe::None {
                list.EndQuery(&q.0, D3D12_QUERY_TYPE_TIMESTAMP, base + item as u32);
                list.EndQuery(&q.0, D3D12_QUERY_TYPE_TIMESTAMP, base + (PER_LIST + 1 + item) as u32);
            }
            list.Dispatch(64, 1, 1);
        }
        if probe == Probe::PerListResolve {
            let n = (PER_LIST + 1) as u32;
            list.EndQuery(&q.0, D3D12_QUERY_TYPE_TIMESTAMP, base + PER_LIST as u32);
            list.ResolveQueryData(&q.0, D3D12_QUERY_TYPE_TIMESTAMP, base, n, &q.1, 8 * u64::from(base));
            list.EndQuery(&q.0, D3D12_QUERY_TYPE_TIMESTAMP, base + n + PER_LIST as u32);
            list.ResolveQueryData(&q.0, D3D12_QUERY_TYPE_TIMESTAMP, base + n, n, &q.1, 8 * u64::from(base + n));
        }
        list.Close().unwrap();
    }
    list
}

/// Median GPU microseconds of `LISTS` lists submitted `per_execute` per
/// `ExecuteCommandLists`, bracketed by the stamp lists.
fn frame(gpu: &mut Gpu, stamps: &Stamps, lists: &[ID3D12GraphicsCommandList], per_execute: usize) -> f64 {
    let lists: Vec<Option<ID3D12CommandList>> = lists.iter().map(|l| Some(windows::core::Interface::cast(l).unwrap())).collect();
    let begin: Option<ID3D12CommandList> = Some(windows::core::Interface::cast(&stamps.begin).unwrap());
    let end: Option<ID3D12CommandList> = Some(windows::core::Interface::cast(&stamps.end).unwrap());
    let mut samples = Vec::with_capacity(REPEATS);
    let gate: ID3D12Fence = unsafe { gpu.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let _release = crate::test_gpu_release::GpuWaitRelease::new(&gpu.device).wait(&gate, REPEATS as u64).queue(&gpu.queue);
    for round in 1..=REPEATS as u64 {
        // The queue holds every execute before the GPU starts: the CPU's
        // submission rate is not measured.
        unsafe { gpu.queue.Wait(&gate, round) }.unwrap();
        unsafe { gpu.queue.ExecuteCommandLists(std::slice::from_ref(&begin)) };
        for chunk in lists.chunks(per_execute) {
            unsafe { gpu.queue.ExecuteCommandLists(chunk) };
        }
        unsafe { gpu.queue.ExecuteCommandLists(std::slice::from_ref(&end)) };
        unsafe { gate.Signal(round) }.unwrap();
        gpu.wait();
        samples.push(stamps.microseconds(gpu));
    }
    samples.sort_by(f64::total_cmp);
    samples[REPEATS / 2]
}

enginehook_contract::test_card::card_test! {
because "it times the card";
fn timestamp_resolves_and_execute_boundaries_cost() {
    let mut gpu = Gpu::new();
    let (root, pso) = compute_pipeline(&gpu);
    let out = gpu.buffer(D3D12_HEAP_TYPE_DEFAULT, 4 * 65536, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
    let count = (LISTS * (PER_LIST + 1) * 2) as u32;
    let q = {
        let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count, NodeMask: 0 };
        let mut heap: Option<ID3D12QueryHeap> = None;
        unsafe { gpu.device.CreateQueryHeap(&desc, &mut heap) }.unwrap();
        (heap.unwrap(), gpu.buffer(D3D12_HEAP_TYPE_READBACK, 8 * u64::from(count), D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST))
    };
    let stamps = Stamps::new(&gpu, 2);
    let make = |probe| (0..LISTS).map(|i| record(&gpu, &root, &pso, &out, probe, &q, i)).collect::<Vec<_>>();
    let (plain, resolved, stamped) = (make(Probe::None), make(Probe::PerListResolve), make(Probe::StampsOnly));
    // Warm up (clocks, residency).
    for _ in 0..3 {
        frame(&mut gpu, &stamps, &plain, LISTS);
    }
    let rows = [
        ("plain, 1 execute", frame(&mut gpu, &stamps, &plain, LISTS)),
        ("plain, execute per 4 lists", frame(&mut gpu, &stamps, &plain, 4)),
        ("plain, execute per list", frame(&mut gpu, &stamps, &plain, 1)),
        ("stamps only, 1 execute", frame(&mut gpu, &stamps, &stamped, LISTS)),
        ("stamps + 2 resolves/list, 1 execute", frame(&mut gpu, &stamps, &resolved, LISTS)),
        ("stamps + 2 resolves/list, execute per 4", frame(&mut gpu, &stamps, &resolved, 4)),
    ];
    for (name, us) in rows {
        println!("bench {LISTS} lists x {PER_LIST} dispatches: {name:<42} {us:>9.1} us");
    }
}
}

fn barrier(resource: &ID3D12Resource, sub: u32, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: sub,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

fn location(resource: &ID3D12Resource, sub: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: unsafe { std::mem::transmute_copy(resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
    }
}

/// One companion enter (`copy_in`) and leave at the frame's shapes: the
/// target's planes/slices copied into the companions and back.
fn companion_us(gpu: &mut Gpu, stamps: &Stamps, target: &ID3D12Resource, companions: &[(&ID3D12Resource, u32)], slices: u32, copy_in: bool) -> f64 {
    let list = gpu.list();
    let ds = D3D12_RESOURCE_STATE_DEPTH_WRITE;
    let all = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
    unsafe {
        if copy_in {
            list.ResourceBarrier(&[barrier(target, all, ds, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            for (companion, plane) in companions {
                list.ResourceBarrier(&[barrier(companion, all, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST)]);
                for s in 0..slices {
                    list.CopyTextureRegion(&location(companion, s), 0, 0, 0, &location(target, plane * slices + s), None);
                }
                list.ResourceBarrier(&[barrier(companion, all, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            }
            list.ResourceBarrier(&[barrier(target, all, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST)]);
        } else {
            list.ResourceBarrier(&[barrier(target, all, ds, D3D12_RESOURCE_STATE_COPY_DEST)]);
        }
        for (companion, plane) in companions {
            list.ResourceBarrier(&[barrier(companion, all, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            for s in 0..slices {
                list.CopyTextureRegion(&location(target, plane * slices + s), 0, 0, 0, &location(companion, s), None);
            }
            list.ResourceBarrier(&[barrier(companion, all, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
        }
        list.ResourceBarrier(&[barrier(target, all, D3D12_RESOURCE_STATE_COPY_DEST, ds)]);
        list.Close().unwrap();
    }
    let lists = [list];
    for _ in 0..3 {
        frame(gpu, stamps, &lists, 1);
    }
    frame(gpu, stamps, &lists, 1)
}

enginehook_contract::test_card::card_test! {
because "it times the card";
fn depth_companion_copies_cost() {
    let mut gpu = Gpu::new();
    let stamps = Stamps::new(&gpu, 2);
    let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let ua = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let ds_flags = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
    // The display-size D16S8 target (host D32S8) and its two companions.
    let target = gpu.texture(DXGI_FORMAT_R32G8X24_TYPELESS, 2560, 1440, 1, ds_flags, D3D12_RESOURCE_STATE_DEPTH_WRITE);
    let depth = gpu.texture(DXGI_FORMAT_R32_FLOAT, 2560, 1440, 1, uav, ua);
    let stencil = gpu.texture(DXGI_FORMAT_R8_UINT, 2560, 1440, 1, uav, ua);
    let both = [(&depth, 0), (&stencil, 1)];
    let full_load = companion_us(&mut gpu, &stamps, &target, &both, 1, true);
    let full_over = companion_us(&mut gpu, &stamps, &target, &both, 1, false);
    // The 768 light-depth slot array (D16, 6 slices) and its companion.
    let light = gpu.texture(DXGI_FORMAT_R16_TYPELESS, 768, 768, 6, ds_flags, D3D12_RESOURCE_STATE_DEPTH_WRITE);
    let light_uav = gpu.texture(DXGI_FORMAT_R16_UNORM, 768, 768, 6, uav, ua);
    let one = [(&light_uav, 0)];
    let light_load = companion_us(&mut gpu, &stamps, &light, &one, 6, true);
    let light_over = companion_us(&mut gpu, &stamps, &light, &one, 6, false);
    println!("bench companion 2560x1440 D32S8 both planes: enter(load)+leave {full_load:>8.1} us, leave only {full_over:>8.1} us");
    println!("bench companion 768x768x6 D16: enter(load)+leave {light_load:>8.1} us, leave only {light_over:>8.1} us");
}
}
