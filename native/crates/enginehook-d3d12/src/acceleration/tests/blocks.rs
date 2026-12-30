//! Structures as ranges of one block's buffer: built, compacted, reused and
//! traced at offsets inside it.

use super::*;
use crate::command::{Allocator as CommandAllocator, List};
use crate::queue::{Direct, DirectQueue};
use crate::resource::alloc::Allocator;
use crate::resource::alloc::heaps::{PLACEMENT_ALIGN, STRUCTURE_ALIGN};
use enginehook_contract::accel::{
    ACCEL_FLAG_ALLOW_COMPACTION, ACCEL_FLAG_PREFER_FAST_TRACE, AccelBuild, AccelDecode, AccelGeometry,
    AccelGeometryFlags, AccelInputs, AccelPrebuild, AccelTriangles,
};
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

static TRACE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/structure_trace.dxil"));
const FLAGS: u32 = ACCEL_FLAG_ALLOW_COMPACTION | ACCEL_FLAG_PREFER_FAST_TRACE;

struct Rig {
    device: ID3D12Device,
    info: DeviceInfo,
    memory: Arc<Allocator>,
    queue: DirectQueue,
}

impl Rig {
    fn new((device, info): (ID3D12Device, DeviceInfo)) -> Self {
        let memory = Arc::new(Allocator::new(device.clone(), &info, Default::default()).expect("the allocator"));
        let queue = DirectQueue::create(&device).expect("the queue");
        Self { device, info, memory, queue }
    }

    /// Records one list, submits it and waits for its end.
    fn run(&self, record: impl FnOnce(&ID3D12GraphicsCommandList4)) {
        let allocator = CommandAllocator::<Direct>::create(&self.device).expect("the command allocator");
        let mut list = List::<Direct>::create(&self.device, &allocator).expect("the list");
        list.reset(&allocator).expect("the list opens");
        record(&list.raw().cast().expect("a DXR list"));
        list.close().expect("the list closes");
        let submitted: ID3D12CommandList = list.raw().cast().expect("the list cast");
        self.queue.execute(&[Some(submitted)]).expect("the list submits");
        let mut fence = self.queue.create_fence(&self.device).expect("the fence");
        fence.signal(1).expect("the signal");
        fence.wait_for(1, 30_000).expect("the fence is reached");
    }

    fn structure(&self, bytes: u64) -> Acceleration {
        let bytes = bytes.next_multiple_of(STRUCTURE_ALIGN);
        Acceleration::create_destination(&self.memory, &self.info, bytes, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE)
            .expect("the structure")
    }

    /// Bytes the CPU writes for the GPU, and their address.
    fn upload(&self, bytes: &[u8]) -> (ID3D12Resource, u64) {
        let (heap, state) = (D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
        let buffer = create_buffer(&self.device, heap, state, D3D12_RESOURCE_FLAG_NONE, bytes.len() as u64).expect("the upload");
        upload_bytes(&buffer, bytes).expect("the bytes land");
        let va = unsafe { buffer.GetGPUVirtualAddress() };
        (buffer, va)
    }

    /// A buffer the GPU writes, and its address.
    fn written(&self, bytes: u64) -> (ID3D12Resource, u64) {
        let (heap, uav) = (D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let buffer = create_buffer(&self.device, heap, D3D12_RESOURCE_STATE_COMMON, uav, bytes).expect("the written buffer");
        let va = unsafe { buffer.GetGPUVirtualAddress() };
        (buffer, va)
    }

    /// The first `N` words of `source`.
    fn read<const N: usize>(&self, source: &ID3D12Resource) -> [u32; N] {
        let bytes = (N * 4) as u64;
        let (heap, state) = (D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
        let back = create_buffer(&self.device, heap, state, D3D12_RESOURCE_FLAG_NONE, bytes).expect("the readback");
        self.run(|list| unsafe { list.CopyBufferRegion(&back, 0, source, 0, bytes) });
        let mut at = std::ptr::null_mut();
        let mut words = [0; N];
        unsafe {
            back.Map(0, None, Some(&mut at)).expect("the readback maps");
            std::ptr::copy_nonoverlapping(at.cast::<u32>(), words.as_mut_ptr(), N);
            back.Unmap(0, Some(&D3D12_RANGE::default()));
        }
        words
    }

    /// One triangle with its right angle at (`x`, 0, 0), and its vertices.
    fn triangle(&self, x: f32) -> (ID3D12Resource, [AccelGeometry; 1]) {
        let corners = [x, 0.0, 0.0, x + 1.0, 0.0, 0.0, x, 1.0, 0.0f32];
        let (buffer, vertex_buffer) = self.upload(&corners.map(f32::to_le_bytes).concat());
        let triangles = AccelTriangles {
            vertex_buffer,
            vertex_stride: 12,
            vertex_count: 3,
            vertex_format: 6,
            index: None,
            transform: None,
            flags: AccelGeometryFlags { opaque: true, no_duplicate_any_hit: false },
            decode: AccelDecode::default(),
        };
        (buffer, [AccelGeometry::Triangles(triangles)])
    }

    fn prebuild(&self, inputs: &AccelInputs<'_>) -> AccelPrebuild {
        NativeDescs::new().prebuild(&self.device.cast().expect("a DXR device"), inputs, FLAGS).expect("the prebuild")
    }

    /// Builds `inputs` into `dest`; `compacted_size` as [`AccelBuild`]'s.
    fn build(&self, dest: &Acceleration, inputs: AccelInputs<'_>, compacted_size: Option<u64>) {
        let (_kept, scratch) = self.written(self.prebuild(&inputs).scratch.max(256));
        let build = AccelBuild { dest: dest.gpu_va(), inputs, flags: FLAGS, source: 0, scratch, compacted_size };
        self.run(|list| NativeDescs::new().record_build(list, &build).expect("the build records"));
    }

    /// The top-level structure of `parts`, each at its own place.
    fn scene(&self, parts: &[&Acceleration]) -> Acceleration {
        let mut bytes = Vec::new();
        for part in parts {
            let rows = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0f32];
            bytes.extend(rows.map(f32::to_le_bytes).concat());
            bytes.extend(0xFF00_0000u32.to_le_bytes());
            bytes.extend(0u32.to_le_bytes());
            bytes.extend(part.gpu_va().to_le_bytes());
        }
        let (_kept, instance_descs) = self.upload(&bytes);
        let inputs = AccelInputs::TopLevel { instance_descs, count: parts.len() as u32 };
        let scene = self.structure(self.prebuild(&inputs).result);
        self.build(&scene, inputs, None);
        scene
    }

    /// What the six rays of `trace.hlsl` hit in `scene`.
    fn trace(&self, scene: &Acceleration) -> [u32; 6] {
        let root: ID3D12RootSignature = unsafe { self.device.CreateRootSignature(0, TRACE) }.expect("the root signature");
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: TRACE.as_ptr().cast(), BytecodeLength: TRACE.len() },
            ..Default::default()
        };
        let pipeline: ID3D12PipelineState = unsafe { self.device.CreateComputePipelineState(&desc) }.expect("the pipeline");
        let (hits, hits_va) = self.written(24);
        self.run(|list| unsafe {
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pipeline);
            list.SetComputeRootShaderResourceView(0, scene.gpu_va());
            list.SetComputeRootUnorderedAccessView(1, hits_va);
            list.Dispatch(1, 1, 1);
        });
        self.read(&hits)
    }
}

/// Neighbours in one buffer, none at a 64 KiB step: two builds, a compact copy
/// of one at its measured size, a third build into the range the source left,
/// and a top-level structure over the three. The rays find each where it is.
fn built_compacted_and_reused(rig: &Rig) {
    let ((_v0, left_in), (_v1, right_in), (_v2, third_in)) = (rig.triangle(0.0), rig.triangle(10.0), rig.triangle(20.0));
    let bytes = rig.prebuild(&AccelInputs::BottomLevel(&left_in)).result;
    let pad = rig.structure(STRUCTURE_ALIGN);
    let (left, right) = (rig.structure(bytes), rig.structure(bytes));
    rig.build(&left, AccelInputs::BottomLevel(&left_in), None);
    let (size, size_va) = rig.written(8);
    rig.build(&right, AccelInputs::BottomLevel(&right_in), Some(size_va));
    let [compacted, high] = rig.read::<2>(&size);
    assert!(compacted != 0 && high == 0 && u64::from(compacted) <= right.size(), "{compacted} of {}", right.size());

    let small = rig.structure(u64::from(compacted));
    rig.run(|list| record_copy(list, small.gpu_va(), right.gpu_va(), CopyMode::Compact).expect("the copy records"));
    for one in [&left, &right, &small] {
        assert_eq!(one.resource().as_raw(), pad.resource().as_raw(), "one buffer");
        assert_eq!(one.gpu_va() % STRUCTURE_ALIGN, 0);
        assert_ne!((one.gpu_va() - pad.gpu_va()) % PLACEMENT_ALIGN, 0, "inside the block");
    }
    let place = right.gpu_va();
    drop(right);
    let third = rig.structure(bytes);
    assert_eq!(third.gpu_va(), place, "the range is given again");
    rig.build(&third, AccelInputs::BottomLevel(&third_in), None);

    let scene = rig.scene(&[&left, &small, &third]);
    assert_eq!(rig.trace(&scene), [1, 0, 2, 0, 3, 0]);
}

#[test]
fn structures_in_one_block_are_built_compacted_reused_and_traced() {
    built_compacted_and_reused(&Rig::new(ray_device()));
}

#[test]
#[ignore = "makes its own device factory with the debug layer: run alone"]
fn structures_in_one_block_are_clean_on_the_warp_debug_layer() {
    use crate::texture::tests_first_use::{debug_warp, problems};
    let (device, messages) = debug_warp();
    let rig = Rig::new(with_facts(device));
    problems(&messages);
    built_compacted_and_reused(&rig);
    assert_eq!(problems(&messages), Vec::<String>::new());
    // The layer is on: a copy onto its own source is reported.
    let one = rig.structure(4096);
    rig.run(|list| unsafe {
        list.CopyRaytracingAccelerationStructure(one.gpu_va() + 1, one.gpu_va(), CopyMode::Compact.d3d12());
    });
    assert!(!problems(&messages).is_empty(), "the debug layer reports a wrong copy");
}

/// Neighbours lie a structure apart, a range given back serves the next one,
/// and a big structure has a buffer of its own.
#[test]
fn a_block_packs_its_structures_and_a_big_one_has_its_own() {
    let rig = Rig::new(ray_device());
    let (a, b) = (rig.structure(300_000), rig.structure(300_000));
    assert_eq!(b.gpu_va() - a.gpu_va(), 300_000u64.next_multiple_of(STRUCTURE_ALIGN));
    let heap = |s: &Acceleration| s.allocation().expect("a range").heap().as_raw();
    assert_eq!(heap(&a), heap(&b));
    drop(a);
    assert_eq!(rig.structure(300_000).resource().as_raw(), b.resource().as_raw());
    let big = rig.structure(40 << 20);
    assert!(big.allocation().expect("a range").is_dedicated());
    assert_ne!(heap(&big), heap(&b));
    assert_eq!(big.gpu_va(), unsafe { big.resource().GetGPUVirtualAddress() });
}

/// The diagnostics build's address report tells a live structure, one given
/// back, and the space of the block that no structure holds.
#[test]
#[cfg(feature = "diagnostics")]
fn an_address_in_a_block_is_named_by_its_structure() {
    use crate::resource::HostResource;
    use crate::measure::va_check::{host_created, host_destroyed, is_live, outside};
    let rig = Rig::new(ray_device());
    let booked = |bytes| {
        let host = HostResource::Acceleration(rig.structure(bytes));
        host_created(&host);
        let HostResource::Acceleration(s) = &host else { unreachable!() };
        let va = s.gpu_va();
        (host, va)
    };
    let ((a, a_va), (b, b_va)) = (booked(4096), booked(4096));
    assert!(is_live(a_va) && is_live(a_va + 4095) && is_live(b_va));
    host_destroyed(&a);
    drop(a);
    assert!(!is_live(a_va) && is_live(b_va), "only the structure that went");
    let report = outside(a_va + 256, "test", true).expect("a stop");
    assert!(report.contains("place=destroyed-resource") && report.contains("now_inside=host-structure-block"), "{report}");
    let free = outside(b_va + 4096, "test", true).expect("a stop");
    assert!(free.contains("now_inside=host-structure-block"), "{free}");
    host_destroyed(&b);
}
