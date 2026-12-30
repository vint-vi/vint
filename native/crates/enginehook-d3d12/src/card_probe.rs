//! What this card does with a small known piece of work, once at the start of
//! the NVIDIA flavour, and the size of the driver's program heap
//! ([`shader_heap`]). The card's clocks are in every build's log
//! (`machine/card/card_clocks.rs`).
//!
//! The first scene on such a card ran at 6 to 11 frames a second with some
//! programs as fast as on AMD and others 10 to 40 times slower.
//! The slow ones read raw
//! buffers, and the engine's node arena lies in system memory the card reads
//! over PCIe. The probe times the same read of each kind of memory this program
//! uses, so that one log tells a slow card (arithmetic and copy low) from slow
//! memory (one kind of read low). It decides nothing: no path reads it.
//!
//! It runs on a thread and a queue of its own, on buffers of its own that are
//! gone when it ends. Nothing here runs in a frame.

#![cfg(feature = "nvidia")]

use std::ffi::c_void;
use std::fmt::Write as _;
use std::mem::ManuallyDrop;
use std::time::Duration;

use enginehook_contract::plan::{ArenaPlan, BufferFlags, Lifetime};
use windows::Win32::Foundation::{CloseHandle, E_FAIL, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Error, Interface, Result};

use crate::descriptor::arena_heap;

mod shader_heap;

/// The three programs of `shaders/card_probe.hlsl`, compiled by the build.
static ALU: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/card_probe_alu.dxil"));
static READ_RAW: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/card_probe_read_raw.dxil"));
static READ_CONSTANTS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/card_probe_read_constants.dxil"));

/// The buffer read in each kind of memory.
const READ_BYTES: u64 = 8 << 20;
/// Loads of 16 bytes each thread makes.
const LOADS: u32 = 16;
/// Multiply-adds of one thread per turn of its loop.
const MADS_PER_STEP: u64 = 64;
/// How long the card may take for one round before the probe gives up.
const ROUND_LIMIT_MS: u32 = 5_000;

/// How much work a round is. The full one is under a tenth of a second on any
/// card with ray tracing.
#[derive(Clone, Copy)]
struct Size {
    groups: u32,
    alu_steps: u32,
    copy_bytes: u64,
    rounds: u32,
}

const FULL: Size = Size { groups: 4096, alu_steps: 512, copy_bytes: 64 << 20, rounds: 5 };

/// The kinds of memory, in the order the line names them.
const KINDS: [&str; 4] = ["video", "gpu-upload", "upload", "arena"];
/// The three reads of each: raw words of one 4 KiB, raw words of 8 MiB, the
/// constants of one 4 KiB.
const READS: usize = 3;
/// Arithmetic, the copy, then the reads by kind.
const TIMES: usize = 2 + KINDS.len() * READS;
/// The seconds of each part; `None` for a kind of memory the card has not.
type Times = [Option<f64>; TIMES];

/// Starts the probe on a thread of its own.
pub(crate) fn start(device: &ID3D12Device) {
    /// The device over the thread's edge.
    struct Carried(ID3D12Device);
    // SAFETY: a free-threaded D3D12 interface.
    unsafe impl Send for Carried {}
    impl Carried {
        // Taken through a method, so that the closure captures the whole.
        fn take(self) -> ID3D12Device {
            self.0
        }
    }
    let device = Carried(device.clone());
    let thread = crate::pipeline::prepare::compile_stack::sized(std::thread::Builder::new().name("card-probe".into()));
    let spawned = thread.spawn(move || {
        let device = device.take();
        let heap = shader_heap::words();
        tracing::info!("driver's heap of compiled programs for this executable: {heap}");
        enginehook_contract::sink::add_start_fact("shader_heap", format!("({heap})"));
        match run(&device, FULL, has_gpu_upload(&device)) {
            Ok(times) => {
                let line = words(&times, FULL);
                tracing::info!("card probe, best of {}: {line}", FULL.rounds);
                enginehook_contract::sink::add_start_fact("probe", format!("({line})"));
            }
            Err(error) => tracing::warn!(%error, "card probe not finished"),
        }
    });
    if spawned.is_err() {
        tracing::warn!("card probe thread not started");
    }
}

/// The probe's figures from the seconds of each part.
fn words(times: &Times, size: Size) -> String {
    let threads = u64::from(size.groups) * 64;
    let rate = |amount: u64, seconds: Option<f64>, digits: usize| {
        seconds.map_or_else(|| "none".to_owned(), |seconds| format!("{:.digits$}", amount as f64 / seconds.max(1e-9) / 1e9))
    };
    let mut out = format!(
        "alu {} Gmad/s, copy {} GB/s, reads in GB/s (raw 4 KiB / raw 8 MiB / constants)",
        rate(threads * u64::from(size.alu_steps) * MADS_PER_STEP, times[0], 0),
        rate(size.copy_bytes, times[1], 0),
    );
    let bytes = threads * u64::from(LOADS) * 16;
    for (kind, of_kind) in KINDS.iter().zip(times[2..].chunks(READS)) {
        let _ = write!(out, " {kind} {}", [0, 1, 2].map(|i| rate(bytes, of_kind[i], 1)).join("/"));
    }
    out
}

fn buffer(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> Result<ID3D12Resource> {
    let state = match heap {
        D3D12_HEAP_TYPE_UPLOAD => D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_HEAP_TYPE_READBACK => D3D12_RESOURCE_STATE_COPY_DEST,
        _ => D3D12_RESOURCE_STATE_COMMON,
    };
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
    // SAFETY: a live device, complete stack descriptions and a local out slot.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() },
            D3D12_HEAP_FLAG_NONE,
            &desc,
            state,
            None,
            &mut out,
        )?;
    }
    out.ok_or_else(|| Error::from(E_FAIL))
}

/// Words no memory compression makes smaller.
///
/// # Safety
/// `at` is writable for [`READ_BYTES`].
unsafe fn fill(at: *mut c_void) {
    let mut word = 0x9E37_79B9_7F4A_7C15_u64;
    for i in 0..READ_BYTES as usize / 8 {
        word ^= word << 13;
        word ^= word >> 7;
        word ^= word << 17;
        // SAFETY: inside the caller's range; aligned like every mapping.
        unsafe { at.cast::<u64>().add(i).write(word) };
    }
}

fn root_signature(device: &ID3D12Device) -> Result<ID3D12RootSignature> {
    let view = |kind| D3D12_ROOT_PARAMETER {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let parameters = [
        view(D3D12_ROOT_PARAMETER_TYPE_SRV),
        view(D3D12_ROOT_PARAMETER_TYPE_CBV),
        view(D3D12_ROOT_PARAMETER_TYPE_UAV),
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 1, RegisterSpace: 0, Num32BitValues: 2 },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: parameters.len() as u32,
        pParameters: parameters.as_ptr(),
        ..Default::default()
    };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: the description and its parameters live for the call.
    unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None) }?;
    let blob = blob.ok_or_else(|| Error::from(E_FAIL))?;
    // SAFETY: the blob owns the bytes for the call.
    unsafe {
        device.CreateRootSignature(0, std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()))
    }
}

fn pipeline(device: &ID3D12Device, root: &ID3D12RootSignature, code: &'static [u8]) -> Result<ID3D12PipelineState> {
    let mut desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
        ..Default::default()
    };
    // SAFETY: the description and its code live for the call.
    let made = unsafe { device.CreateComputePipelineState(&desc) };
    // SAFETY: the one reference taken above, dropped once.
    unsafe { ManuallyDrop::drop(&mut desc.pRootSignature) };
    made
}

/// Memory like the engine's node arena ([`arena_heap::make`]), filled.
fn arena(device: &ID3D12Device) -> Result<arena_heap::ArenaHost> {
    let plan = ArenaPlan::new(arena_heap::VIEW_LEAD, READ_BYTES, BufferFlags::default(), Lifetime::Process);
    let host = plan.and_then(|plan| arena_heap::make(device, &plan).ok()).ok_or_else(|| Error::from(E_FAIL))?;
    // SAFETY: `READ_BYTES` of mapped memory from R3 on.
    unsafe { fill(host.cpu as *mut c_void) };
    Ok(host)
}

/// Everything the card may still use: kept for ever when it does not finish.
struct Bench {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    root: ID3D12RootSignature,
    /// Arithmetic, raw reads, constant reads.
    pipelines: [ID3D12PipelineState; 3],
    queries: ID3D12QueryHeap,
    answers: ID3D12Resource,
    result: ID3D12Resource,
    copied: [ID3D12Resource; 2],
    /// Video, GPU-upload and upload memory, in the order of [`KINDS`]. A card
    /// whose memory the CPU does not see whole has no GPU-upload heap.
    video: ID3D12Resource,
    gpu_upload: Option<ID3D12Resource>,
    upload: ID3D12Resource,
    arena: arena_heap::ArenaHost,
}

impl Bench {
    fn new(device: &ID3D12Device, size: Size, gpu_upload: bool) -> Result<Self> {
        let none = D3D12_RESOURCE_FLAG_NONE;
        let root = root_signature(device)?;
        let pipelines =
            [pipeline(device, &root, ALU)?, pipeline(device, &root, READ_RAW)?, pipeline(device, &root, READ_CONSTANTS)?];
        let make = |heap| buffer(device, heap, READ_BYTES, none);
        let video = make(D3D12_HEAP_TYPE_DEFAULT)?;
        let gpu_upload = gpu_upload.then(|| make(D3D12_HEAP_TYPE_GPU_UPLOAD)).transpose()?;
        let upload = make(D3D12_HEAP_TYPE_UPLOAD)?;
        for mapped in gpu_upload.iter().chain([&upload]) {
            let mut at = std::ptr::null_mut();
            // SAFETY: a CPU-visible buffer of READ_BYTES, written only.
            unsafe {
                mapped.Map(0, Some(&D3D12_RANGE::default()), Some(&mut at))?;
                fill(at);
                mapped.Unmap(0, None);
            }
        }
        let mut queries: Option<ID3D12QueryHeap> = None;
        let heap = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2 * TIMES as u32, NodeMask: 0 };
        // SAFETY: a live device, complete descriptions and local out slots.
        unsafe {
            device.CreateQueryHeap(&heap, &mut queries)?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            list.Close()?;
            Ok(Self {
                queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?,
                allocator,
                list,
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                root,
                pipelines,
                queries: queries.ok_or_else(|| Error::from(E_FAIL))?,
                answers: buffer(device, D3D12_HEAP_TYPE_READBACK, 16 * TIMES as u64, none)?,
                result: buffer(device, D3D12_HEAP_TYPE_DEFAULT, 256, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)?,
                copied: [buffer(device, D3D12_HEAP_TYPE_DEFAULT, size.copy_bytes, none)?, buffer(device, D3D12_HEAP_TYPE_DEFAULT, size.copy_bytes, none)?],
                video,
                gpu_upload,
                upload,
                arena: arena(device)?,
            })
        }
    }

    /// Records with `record`, runs the list and waits for it; `false` when the
    /// card does not finish in time.
    fn submit(&self, value: u64, record: impl FnOnce(&ID3D12GraphicsCommandList)) -> Result<bool> {
        // SAFETY: the allocator's earlier list has finished (every `submit` is
        // waited for, and one that was not ends the probe); the objects are
        // live and the event is closed after its one wait.
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
            record(&self.list);
            self.list.Close()?;
            self.queue.ExecuteCommandLists(&[Some(self.list.cast()?)]);
            self.queue.Signal(&self.fence, value)?;
            let event = CreateEventW(None, false, false, None)?;
            let armed = self.fence.SetEventOnCompletion(value, event);
            let done = armed.is_ok() && WaitForSingleObject(event, ROUND_LIMIT_MS) == WAIT_OBJECT_0;
            let _ = CloseHandle(event);
            // A removed device ends every wait.
            Ok(done && self.fence.GetCompletedValue() == value)
        }
    }

    /// Ends every use of a buffer before the next part starts.
    fn settle(list: &ID3D12GraphicsCommandList) {
        let barrier = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
        // SAFETY: a recording list; a null resource means every one.
        unsafe { list.ResourceBarrier(&[barrier]) };
    }

    /// One round: every part between two time stamps.
    fn record(&self, list: &ID3D12GraphicsCommandList, size: Size) {
        let mut part = 0;
        let mut timed = |work: &dyn Fn()| {
            // SAFETY: a recording list and a query heap of 2 * TIMES stamps.
            unsafe {
                list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, part);
                work();
                Self::settle(list);
                list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, part + 1);
            }
            part += 2;
        };
        // SAFETY: a recording list; every address is of a buffer this holds, at
        // least as long as the program reads (`mask` keeps it inside).
        unsafe {
            list.SetComputeRootSignature(&self.root);
            let video = self.video.GetGPUVirtualAddress();
            let bind = |pipeline: usize, at: u64, mask: u32, steps: u32| {
                list.SetPipelineState(&self.pipelines[pipeline]);
                list.SetComputeRootShaderResourceView(0, at);
                list.SetComputeRootConstantBufferView(1, at);
                list.SetComputeRootUnorderedAccessView(2, self.result.GetGPUVirtualAddress());
                list.SetComputeRoot32BitConstants(3, 2, [mask, steps].as_ptr().cast(), 0);
                list.Dispatch(size.groups, 1, 1);
            };
            timed(&|| bind(0, video, 0, size.alu_steps));
            timed(&|| list.CopyBufferRegion(&self.copied[1], 0, &self.copied[0], 0, size.copy_bytes));
            for at in self.kinds() {
                // Without the kind the stamps stand around nothing: every
                // stamp is written before it is resolved, and [`run`] leaves
                // the part out.
                let read = |pipeline, mask| at.into_iter().for_each(|at| bind(pipeline, at, mask, LOADS));
                timed(&|| read(1, 255));
                timed(&|| read(1, (READ_BYTES / 16) as u32 - 1));
                timed(&|| read(2, 255));
            }
            list.ResolveQueryData(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2 * TIMES as u32, &self.answers, 0);
        }
    }

    /// The address of each kind of memory, in the order of [`KINDS`].
    fn kinds(&self) -> [Option<u64>; KINDS.len()] {
        // SAFETY: live buffers of this.
        let at = |buffer: &ID3D12Resource| unsafe { buffer.GetGPUVirtualAddress() };
        [Some(at(&self.video)), self.gpu_upload.as_ref().map(at), Some(at(&self.upload)), Some(self.arena.gpu_va)]
    }

    /// The seconds of each part of the round just finished.
    fn read(&self, frequency: u64) -> Result<[f64; TIMES]> {
        let mut at = std::ptr::null_mut();
        // SAFETY: the readback buffer holds 2 * TIMES stamps, resolved by a
        // list that has finished.
        unsafe {
            self.answers.Map(0, None, Some(&mut at))?;
            let stamps = std::slice::from_raw_parts(at.cast::<u64>(), 2 * TIMES);
            let times = std::array::from_fn(|i| stamps[2 * i + 1].saturating_sub(stamps[2 * i]) as f64 / frequency.max(1) as f64);
            self.answers.Unmap(0, Some(&D3D12_RANGE::default()));
            Ok(times)
        }
    }
}

/// Whether the device has GPU-upload heaps (`GPUUploadHeapSupported`); a
/// runtime that does not know the question has none.
fn has_gpu_upload(device: &ID3D12Device) -> bool {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
    // SAFETY: the feature's own structure and its size.
    unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS16, (&raw mut options).cast(), size_of_val(&options) as u32) }.is_ok()
        && options.GPUUploadHeapSupported.as_bool()
}

/// The shortest seconds of each part over the rounds.
fn run(device: &ID3D12Device, size: Size, gpu_upload: bool) -> Result<Times> {
    let bench = ManuallyDrop::new(Bench::new(device, size, gpu_upload)?);
    let mut best = [f64::INFINITY; TIMES];
    // SAFETY: a live queue; reads only.
    let frequency = unsafe { bench.queue.GetTimestampFrequency() }?;
    // Video memory takes what the CPU wrote into upload memory.
    let filled = bench.submit(1, |list| {
        // SAFETY: a recording list and two buffers of READ_BYTES.
        unsafe { list.CopyBufferRegion(&bench.video, 0, &bench.upload, 0, READ_BYTES) };
    });
    let mut finished = filled?;
    for round in 0..size.rounds {
        // An unfinished list keeps its buffers: they are never released.
        finished = finished && bench.submit(2 + u64::from(round), |list| bench.record(list, size))?;
        if !finished {
            return Err(Error::new(E_FAIL, "the card did not finish the round"));
        }
        for (best, time) in best.iter_mut().zip(bench.read(frequency)?) {
            *best = best.min(time);
        }
        // The next round finds the clocks up.
        std::thread::sleep(Duration::from_millis(1));
    }
    let kinds = bench.kinds();
    drop(ManuallyDrop::into_inner(bench));
    Ok(std::array::from_fn(|i| (i < 2 || kinds[(i - 2) / READS].is_some()).then_some(best[i])))
}

#[cfg(test)]
#[path = "card_probe_tests.rs"]
mod tests;
