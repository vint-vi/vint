//! What a list notes of its work for `measure/first_trace.rs`: a dispatch
//! through the title's slots of a program with a ray query, with the
//! structures of its root view and of its table. WARP; nothing is executed.

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;

use super::super::tests::{as_this, drop_proven, live_list};
use super::structure_built;
use crate::measure::first_trace::{self, FirstBuild, Sent, Step, Structures, Table, Traced, Watch};
use crate::measure::gpu_trail::Programs;
use crate::pipeline::{
    ComputePipelinePlan, NO_MASK_PARAM, NO_WORDS_PARAM, Pipeline, PipelineObject, PixelForm, Reads, RootSignature, RootSignatureObject,
    RootSignaturePlan, ShaderBytecode, ShaderContainer, ShaderStage, TableCbvParams,
};

#[path = "../../../../build_replacements.rs"]
#[allow(dead_code)]
mod table;

/// Traces the structure of its root view and one it finds through its table's
/// base word, as a translated program does.
const TRACES: &str = "
RaytracingAccelerationStructure rooted : register(t0, space1);
cbuffer t : register(b1, space3) { uint base; };
RWByteAddressBuffer seen : register(u0);
[numthreads(1, 1, 1)] void main() {
  RaytracingAccelerationStructure tabled = ResourceDescriptorHeap[base / 32 + 5];
  RayDesc ray; ray.Origin = 0; ray.Direction = float3(0, 0, 1); ray.TMin = 0; ray.TMax = 1;
  RayQuery<RAY_FLAG_FORCE_OPAQUE> query;
  query.TraceRayInline(rooted, 0, 0xFF, ray); query.Proceed();
  uint hit = query.CommittedStatus();
  query.TraceRayInline(tabled, 0, 0xFF, ray); query.Proceed();
  seen.Store(0, hit + query.CommittedStatus());
}";
/// The same bindings, no ray.
const PLAIN: &str = "
ByteAddressBuffer rooted : register(t0, space1);
cbuffer t : register(b1, space3) { uint base; };
RWByteAddressBuffer seen : register(u0);
[numthreads(1, 1, 1)] void main() { seen.Store(0, rooted.Load(0) + base); }";

const ROOTED: u64 = 0x10_0000;
const TABLED: u64 = 0x20_0000;
const FIRST: u32 = 640;

/// A book of structures that says nothing: the list side alone is tested.
struct Silent;

impl Structures for Silent {
    fn frame(&self) -> u64 {
        0
    }
    fn first_build(&self, _: u64) -> Option<FirstBuild> {
        None
    }
    fn built(&self, _: u64, _: Sent) -> bool {
        false
    }
    fn traced(&self, _: u64, _: Programs, _: Sent) -> bool {
        false
    }
    fn ended(&self, _: u64) -> (Vec<(u64, Watch)>, bool) {
        (Vec::new(), true)
    }
}

fn root(device: &ID3D12Device) -> RootSignatureObject {
    let at = |kind, space, register| D3D12_ROOT_PARAMETER {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: space } },
        ..Default::default()
    };
    let word = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 1, RegisterSpace: 3, Num32BitValues: 1 },
        },
        ..Default::default()
    };
    let params = [at(D3D12_ROOT_PARAMETER_TYPE_SRV, 1, 0), word, at(D3D12_ROOT_PARAMETER_TYPE_UAV, 0, 0)];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
        ..Default::default()
    };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: a complete description; the blob is copied before it drops.
    let blob = unsafe {
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).unwrap();
        let blob = blob.unwrap();
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()).to_vec()
    };
    let made = RootSignature::create(device, &RootSignaturePlan { blob: &blob, node_mask: 0, console_pointer: None }).unwrap();
    RootSignatureObject::new(made, NO_MASK_PARAM, NO_WORDS_PARAM, TableCbvParams::with(&[]))
}

fn program(device: &ID3D12Device, root: &RootSignatureObject, source: &str, name: u64) -> PipelineObject {
    let dxc = table::find_dxc().expect("the pinned dxc (docs/building.md)");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("traced.hlsl");
    std::fs::write(&path, source).unwrap();
    let bytes = table::compile(&dxc, &path, 8, &dir.path().join("traced.dxil")).unwrap();
    let stage = ShaderBytecode { stage: ShaderStage::Compute, bytes: &bytes, container: ShaderContainer::HostDxil };
    let root = RootSignature::borrowed(root.host());
    let plan = ComputePipelinePlan { root_signature: &root, stage, node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAGS(0), cached_pso: None };
    PipelineObject::new(Pipeline::create_compute(device, &plan).expect("a pipeline"))
        .with_programs(Programs::compute(name))
        .with_reads(Reads::of(&[stage], PixelForm::default(), |_| name))
}

#[test]
fn a_dispatch_that_traces_notes_the_structures_it_reads() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let root = root(&device);
    let (traces, plain) = (program(&device, &root, TRACES, 0x7124), program(&device, &root, PLAIN, 0x7125));
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    // SAFETY: the box `live_list` answered, used on this thread only.
    let console = unsafe { &*list };
    let native = console.native().unwrap().raw();
    // SAFETY: an open list and a live signature.
    unsafe { native.SetComputeRootSignature(root.host()) };
    let bound = console.carry.get();
    bound.root_signature(true, &root);
    bound.root_view(true, 0, ROOTED, false);
    bound.root_word(true, 1, FIRST * 32);
    let dispatch = |object: &PipelineObject| {
        super::super::binds::set_pipeline_state(this, std::ptr::from_ref(object).cast_mut().cast());
        super::super::work::dispatch(this, 1, 1, 1);
    };

    first_trace::watch(&Silent);
    first_trace::filled(FIRST, &[(FIRST + 5, TABLED)]);
    dispatch(&plain);
    dispatch(&traces);
    structure_built(this, ROOTED);
    let traced = Traced {
        marker: 0,
        programs: Programs::compute(0x7124),
        work: "dispatch",
        tables: vec![Table { first: FIRST, entry: None }],
        structures: vec![ROOTED, TABLED],
    };
    let mut steps = console.take_structures();
    if let Some(Step::Traced(at)) = steps.first_mut() {
        at.structures.sort_unstable();
    }
    assert_eq!(steps, [Step::Traced(traced), Step::Built(ROOTED)], "in order, and not the program without a ray");
    assert_eq!(console.take_structures(), [], "taken once");
    drop_proven(list);
}
