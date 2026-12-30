//! End to end on the software device: a call of a small program is captured
//! through the same path the queue uses, written, read back and replayed.
//! The refusals beside it.

use std::collections::BTreeSet;
use std::sync::Arc;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::bound::{Call, Raster, RootSet, State};
use super::copies::{full_barrier, move_layouts, staged, subresource};
use super::dxc::Dxc;
use super::file::{self, Capture, Stage, Work};
use super::programs::{Instrumented, Learned, Program, Pso, build};
use super::registry::{self, raw};
use super::replay::{Limits, NOT_CAPTURED, Replay, Variant};
use super::run::{Heaps, Outcome, Shot, UNPREDICTED, buffer, upload};
use crate::device::{AdapterRequest, DeviceRequirements, open};
use crate::pipeline::measure::captured;

const VIEWS: D3D12_DESCRIPTOR_HEAP_TYPE = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
const SIDE: u32 = 8;
/// The title's own heap size: persistent slots below, dynamic tables at the
/// top, past the first million.
const HEAP: u32 = 1_572_864;
const INPUT: u32 = 3;
const OUTPUT: u32 = 40;
const PICTURE: u32 = 1_050_000;
const PAINTED: u32 = 1_400_077;
const TABLE: u32 = HEAP - 1;
const SAMPLER: u32 = 5;

/// Reads through the heap, a table, a root view and a sampler; writes a
/// buffer it also reads, and a texture.
const COMPUTE: &str = "
cbuffer C : register(b0) { uint src, dst, tex, painted, samp; };
Buffer<uint> table : register(t0, space5);
ByteAddressBuffer rooted : register(t1, space5);
[numthreads(8, 8, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    ByteAddressBuffer a = ResourceDescriptorHeap[src];
    RWByteAddressBuffer d = ResourceDescriptorHeap[dst];
    Texture2D<float4> t = ResourceDescriptorHeap[tex];
    RWTexture2D<float4> o = ResourceDescriptorHeap[painted];
    SamplerState s = SamplerDescriptorHeap[samp];
    uint at = (id.y * 8 + id.x) * 4;
    uint sum = 0;
    // Values that meet after the reads: the record splits these blocks.
    for (uint i = 0; id.y == 7 && i < id.x; i++) {
        if (a.Load(i * 4) & 1) { sum += table[i]; } else { sum ^= rooted.Load(i * 4); }
    }
    d.Store(at, d.Load(at) + a.Load(at) * 3 + table[id.x] + rooted.Load(id.y * 4) + sum + EXTRA);
    o[id.xy] = t.SampleLevel(s, (id.xy + 0.5) / 8, 0) * 0.5;
}";

struct Rig {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    heaps: Heaps,
    root: Vec<u8>,
    input: ID3D12Resource,
    output: ID3D12Resource,
    _textures: [ID3D12Resource; 2],
    program: Arc<Program>,
}

fn at(heap: &ID3D12DescriptorHeap, step: u32, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
    D3D12_CPU_DESCRIPTOR_HANDLE { ptr: unsafe { heap.GetCPUDescriptorHandleForHeapStart() }.ptr + (slot * step) as usize }
}

fn words(count: u32, f: impl Fn(u32) -> u32) -> Vec<u8> {
    (0..count).flat_map(|i| f(i).to_le_bytes()).collect()
}

fn root_blob() -> Vec<u8> {
    let range = D3D12_DESCRIPTOR_RANGE1 { RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV, NumDescriptors: 1, RegisterSpace: 5, Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE, ..Default::default() };
    let param = |kind, body| D3D12_ROOT_PARAMETER1 { ParameterType: kind, Anonymous: body, ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL };
    let params = [
        param(D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_PARAMETER1_0 { Constants: D3D12_ROOT_CONSTANTS { Num32BitValues: 5, ..Default::default() } }),
        param(D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_PARAMETER1_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: &range } }),
        param(D3D12_ROOT_PARAMETER_TYPE_SRV, D3D12_ROOT_PARAMETER1_0 { Descriptor: D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: 1, RegisterSpace: 5, Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE } }),
    ];
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: 3,
                pParameters: params.as_ptr(),
                Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED,
                ..Default::default()
            },
        },
    };
    crate::pipeline::serialize_versioned_root_signature(&desc).expect("root signature")
}

/// Runs a few commands of the test's own and waits.
fn now(device: &ID3D12Device, queue: &ID3D12CommandQueue, record: impl FnOnce(&ID3D12GraphicsCommandList7)) {
    unsafe {
        let kind = queue.GetDesc().Type;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
        let list: ID3D12GraphicsCommandList7 = device.CreateCommandList(0, kind, &allocator, None).unwrap();
        record(&list);
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        // A null event makes this call wait.
        fence.SetEventOnCompletion(1, Default::default()).unwrap();
    }
}

fn picture(device: &ID3D12Device, flags: D3D12_RESOURCE_FLAGS, layout: D3D12_BARRIER_LAYOUT) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC1 {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(SIDE),
        Height: SIDE,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: flags,
        ..Default::default()
    };
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut out: Option<ID3D12Resource> = None;
    let device: ID3D12Device10 = device.cast().unwrap();
    unsafe { device.CreateCommittedResource3(&props, D3D12_HEAP_FLAG_NONE, &desc, layout, None, None, None, &mut out) }.unwrap();
    let out = out.unwrap();
    registry::note_resource(&out, None, layout, 0);
    out
}

impl Rig {
    fn new(kind: D3D12_COMMAND_LIST_TYPE) -> Self {
        let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE).expect("software device").into_parts().0;
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }) }.unwrap();
        let heap = |kind, count| -> ID3D12DescriptorHeap {
            unsafe { device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: count, Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, NodeMask: 0 }) }.unwrap()
        };
        let (views, samplers) = (heap(VIEWS, HEAP), heap(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, 16));
        let sampler_cpu = unsafe { samplers.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let heaps = Heaps::of(&views, &samplers, sampler_cpu).unwrap();
        let input = upload(&device, &words(256, |i| i * i + 7)).unwrap();
        let output = buffer(&device, D3D12_HEAP_TYPE_DEFAULT, 1024, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS).unwrap();
        for b in [&input, &output] {
            registry::note_resource(b, None, D3D12_BARRIER_LAYOUT_UNDEFINED, 0);
        }
        let read = picture(&device, D3D12_RESOURCE_FLAG_NONE, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE);
        let painted = picture(&device, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS);
        // First contents, as the title's uploads leave them.
        let print = super::copies::Print::of(&device, &unsafe { read.GetDesc() }, 0);
        let texels = upload(&device, &words((print.bytes as u32).div_ceil(4), |i| i.wrapping_mul(0x0123_4567))).unwrap();
        let start = upload(&device, &words(256, |i| i * 1000)).unwrap();
        now(&device, &queue, |list| unsafe {
            list.CopyBufferRegion(&output, 0, &start, 0, 1024);
            for (texture, rest) in [(&read, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE), (&painted, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS)] {
                move_layouts(list, &[(texture, 0, rest, D3D12_BARRIER_LAYOUT_COPY_DEST)]);
                list.CopyTextureRegion(&subresource(texture, 0), 0, 0, 0, &staged(&texels, &print, 0), None);
                move_layouts(list, &[(texture, 0, D3D12_BARRIER_LAYOUT_COPY_DEST, rest)]);
            }
            full_barrier(list);
        });
        let rig = Self {
            root: root_blob(),
            program: Arc::new(Program::new(vec![1], 1, 0)),
            _textures: [read.clone(), painted.clone()],
            input,
            output,
            heaps,
            queue,
            device,
        };
        rig.raw_view(INPUT, &rig.input, 0, 64);
        let table = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_UINT,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D12_BUFFER_SRV { FirstElement: 100, NumElements: 8, ..Default::default() } },
        };
        let texture = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        let written = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { FirstElement: 64, NumElements: 64, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() } },
        };
        let paint = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV::default() },
        };
        let sampler = D3D12_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
            ..Default::default()
        };
        unsafe {
            for (slot, resource, desc) in [(TABLE, &rig.input, &table), (PICTURE, &read, &texture)] {
                rig.device.CreateShaderResourceView(resource, Some(desc), rig.slot(slot));
                registry::note_srv(rig.slot(slot).ptr, Some(resource), desc);
            }
            for (slot, resource, desc) in [(OUTPUT, &rig.output, &written), (PAINTED, &painted, &paint)] {
                rig.device.CreateUnorderedAccessView(resource, None::<&ID3D12Resource>, Some(desc), rig.slot(slot));
                registry::note_uav(rig.slot(slot).ptr, Some(resource), desc);
            }
            let to = at(&rig.heaps.samplers, rig.heaps.sampler_step, SAMPLER);
            rig.device.CreateSampler(&sampler, to);
            registry::note_sampler(to.ptr, &sampler);
        }
        rig
    }

    fn slot(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        at(&self.heaps.views, self.heaps.view_step, slot)
    }

    fn raw_view(&self, slot: u32, resource: &ID3D12Resource, first: u64, count: u32) {
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV { FirstElement: first, NumElements: count, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() },
            },
        };
        unsafe { self.device.CreateShaderResourceView(resource, Some(&desc), self.slot(slot)) };
        registry::note_srv(self.slot(slot).ptr, Some(resource), &desc);
    }

    fn pso(&self, fixed: Option<file::Fixed>, stages: &[(&str, &str)]) -> (Pso, Instrumented) {
        self.pso_for(HEAP, fixed, stages)
    }

    /// As [`Self::pso`], the program told its view heap has `views` slots.
    fn pso_for(&self, views: u32, fixed: Option<file::Fixed>, stages: &[(&str, &str)]) -> (Pso, Instrumented) {
        let stages: Vec<Stage> = stages
            .iter()
            .map(|(kind, hlsl)| Stage { kind: (*kind).to_owned(), id: 1, console: Vec::new(), dxil: compile(kind, hlsl) })
            .collect();
        let view: Vec<(&str, &[u8])> = stages.iter().map(|s| (s.kind.as_str(), s.dxil.as_slice())).collect();
        let root: ID3D12RootSignature = unsafe { self.device.CreateRootSignature(0, &self.root) }.unwrap();
        let object = captured::create(&self.device, &root, fixed.as_ref(), &view).expect("pipeline");
        let form = build(&self.device, &self.root, fixed.as_ref(), &view, (views, 16)).expect("instrumented");
        (Pso::new(object, self.program.clone(), self.root.clone(), stages, fixed), form)
    }

    fn root_state(&self) -> Vec<RootSet> {
        vec![
            RootSet::Constants { param: 0, offset: 0, words: vec![INPUT, OUTPUT, PICTURE, PAINTED, SAMPLER] },
            RootSet::Table { param: 1, handle: self.heaps.view_gpu + u64::from(TABLE * self.heaps.view_step) },
            RootSet::View { param: 2, uav: false, va: unsafe { self.input.GetGPUVirtualAddress() } + 512 },
        ]
    }

    /// Takes the call as the queue does: until its writes are known.
    fn take(&self, pso: &Pso, form: &Instrumented, state: &State, call: &Call) -> Result<(Capture, u32), String> {
        let mut learned = BTreeSet::new();
        for tries in 1..5 {
            let shot = Shot { queue: &self.queue, heaps: &self.heaps, pso, form, state, call };
            match shot.take(&learned) {
                Outcome::Taken(c) => return Ok((*c, tries)),
                Outcome::Learned(more) => learned.extend(more),
                Outcome::Refused(why) | Outcome::NotRun(why) => return Err(why),
            }
        }
        Err(UNPREDICTED.to_owned())
    }
}

fn compile(kind: &str, hlsl: &str) -> Vec<u8> {
    Dxc::load().unwrap().compile(hlsl, &format!("{kind}_6_6")).unwrap_or_else(|e| panic!("{e}"))
}

fn compute(extra: &str) -> String {
    COMPUTE.replace("EXTRA", extra)
}

fn round_trip(c: &Capture) -> Capture {
    let dir = tempfile::tempdir().unwrap();
    c.save(&dir.path().join("a/1")).unwrap();
    let back = Capture::load(&dir.path().join("a/1")).unwrap();
    assert_eq!(&back, c);
    back
}

/// A capture replays to its own reference; an equal program is equal, one
/// that writes other bytes is told, wherever they are.
fn check_replay(device: &ID3D12Device, c: &Capture, stage: &str, equal: &str, wrong: &str) {
    let variants = [
        Variant::captured(c),
        Variant::given(c, "equal", vec![(stage.to_owned(), compile(stage, equal))]).unwrap(),
        Variant::given(c, "wrong", vec![(stage.to_owned(), compile(stage, wrong))]).unwrap(),
    ];
    let limits = Limits { rounds: 3, ..Limits::WARP };
    let report = Replay::new(device, c, &variants, &limits).unwrap().run(&limits).unwrap();
    assert!(report.repeatable);
    assert_eq!(report.lanes[0].against_reference, []);
    assert_eq!(report.lanes[1].against_reference, []);
    assert_eq!(report.lanes[1].against_first, []);
    assert!(!report.lanes[2].against_first.is_empty());
    assert_eq!(report.verdict(2), "OUTPUT DIFFERS");
    assert!(report.lanes.iter().all(|l| l.us > 0.0));
}

#[test]
fn compute_is_captured_and_replayed() {
    for kind in [D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_LIST_TYPE_COMPUTE] {
        let rig = Rig::new(kind);
        let (pso, form) = rig.pso(None, &[("cs", &compute("0"))]);
        let state = State { pipeline: 0, root: rig.root_state(), raster: None };
        let (c, tries) = rig.take(&pso, &form, &state, &Call::Dispatch([1, 1, 1])).unwrap();
        // The first call only shows which writable slots there are.
        assert_eq!(tries, 2);
        let slots: Vec<u32> = c.views.iter().map(|v| v.slot).collect();
        assert_eq!(slots, [INPUT, OUTPUT, PICTURE, PAINTED, TABLE]);
        assert_eq!(c.samplers.iter().map(|s| s.0).collect::<Vec<_>>(), [SAMPLER]);
        // The program ran once before the captured call: before and after
        // are one run apart, in the memory the title's program writes.
        let (offset, after) = c.buffers.iter().flat_map(|b| b.after.first()).next().unwrap();
        let held = c.buffers.iter().find(|b| !b.after.is_empty()).unwrap();
        let word = |d: &[u8], i: usize| u32::from_le_bytes(d[i * 4..i * 4 + 4].try_into().unwrap());
        let input = |i: u32| i * i + 7;
        let added = input(9) * 3 + input(100 + 1) + input(128 + 1);
        assert_eq!(word(after, 9), word(&held.before[*offset as usize..], 9) + added);
        assert_eq!(word(after, 9), (64 + 9) * 1000 + 2 * added);
        let back = round_trip(&c);
        check_replay(&rig.device, &back, "cs", &compute("0 * id.x"), &compute("(id.x == 7 ? 1 : 0)"));
    }
}

/// The descriptor arena is reserved buffers over heaps: most lighting programs
/// read through it, and D3D12 answers no heap properties for it.
#[test]
fn a_program_that_reads_the_arena_is_captured() {
    use crate::descriptor::arena_heap;
    let rig = Rig::new(D3D12_COMMAND_LIST_TYPE_COMPUTE);
    let plan = enginehook_contract::plan::ArenaPlan::new(arena_heap::VIEW_LEAD, 1 << 20, Default::default(), enginehook_contract::plan::Lifetime::Process).unwrap();
    let host = arena_heap::make(&rig.device, &plan).unwrap();
    let held = words(256, |i| i * i + 7);
    // SAFETY: the arena's own mapped memory, longer than `held`.
    unsafe { std::ptr::copy_nonoverlapping(held.as_ptr(), host.cpu as *mut u8, held.len()) };
    for (buffer, lead) in [&host.resource, &host.offset_views[0], &host.offset_views[1]].into_iter().zip(arena_heap::VIEW_BASES) {
        rig.raw_view(INPUT, buffer, lead / 4, 64);
        let (pso, form) = rig.pso(None, &[("cs", &compute("0"))]);
        let state = State { pipeline: 0, root: rig.root_state(), raster: None };
        let (c, _) = rig.take(&pso, &form, &state, &Call::Dispatch([1, 1, 1])).unwrap();
        assert!(c.buffers.iter().any(|b| b.before.windows(256).any(|bytes| bytes == &held[..256])));
        check_replay(&rig.device, &round_trip(&c), "cs", &compute("0 * id.x"), &compute("(id.x == 7 ? 1 : 0)"));
    }
}

#[test]
fn indirect_compute_keeps_its_records() {
    let rig = Rig::new(D3D12_COMMAND_LIST_TYPE_DIRECT);
    let (pso, form) = rig.pso(None, &[("cs", &compute("0"))]);
    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
    let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
    let mut signature: Option<ID3D12CommandSignature> = None;
    unsafe { rig.device.CreateCommandSignature(&desc, None, &mut signature) }.unwrap();
    let signature = signature.unwrap();
    super::note_signature(signature.as_raw() as usize, &[argument], 12);
    assert_eq!(super::signature(&signature), Some((Work::Dispatch, 12)));
    let records = upload(&rig.device, &[0u32, 1, 1, 1].iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>()).unwrap();
    let call = Call::Indirect { signature, work: Work::Dispatch, stride: 12, max: 1, arguments: (records, 4), count: None, first_word: false };
    let state = State { pipeline: 0, root: rig.root_state(), raster: None };
    let (c, _) = rig.take(&pso, &form, &state, &call).unwrap();
    let file::Call::Indirect { count, records, .. } = &c.call else { panic!("{:?}", c.call) };
    assert_eq!((*count, records.len()), (1, 12));
    check_replay(&rig.device, &round_trip(&c), "cs", &compute("0 * id.y"), &compute("1"));
}

fn fixed() -> file::Fixed {
    let target = D3D12_RENDER_TARGET_BLEND_DESC { RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8, ..Default::default() };
    let blend = D3D12_BLEND_DESC { RenderTarget: [target; 8], ..Default::default() };
    let mut formats = [0; 8];
    formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM.0;
    file::Fixed {
        blend: unsafe { std::slice::from_raw_parts(std::ptr::from_ref(&blend).cast::<u8>(), size_of_val(&blend)) }.to_vec(),
        rasterizer: raw(&D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, ..Default::default() }),
        depth: raw(&D3D12_DEPTH_STENCIL_DESC::default()),
        depth_bounds: false,
        sample_mask: u32::MAX,
        strip_cut: 0,
        topology_type: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE.0,
        targets: 1,
        target_formats: formats,
        depth_format: 0,
        samples: [1, 0],
        flags: 0,
        pixel_form: 0,
        elements: Vec::new(),
    }
}

const PIXEL: &str = "
cbuffer C : register(b0) { uint src, dst, tex, painted, samp; };
float4 main(float4 at : SV_Position) : SV_Target {
    ByteAddressBuffer a = ResourceDescriptorHeap[src];
    return float4((a.Load((uint)at.x * 4) & 255) / 255.0 EXTRA, at.y / 8, 0, 1);
}";

#[test]
fn a_draw_keeps_its_target() {
    let vertex = "float4 main(uint id : SV_VertexID) : SV_Position { return float4(id == 1 ? 3 : -1, id == 2 ? 3 : -1, 0, 1); }";
    let rig = Rig::new(D3D12_COMMAND_LIST_TYPE_DIRECT);
    check_draw(&rig, ("vs", vertex), &Call::Draw([3, 1, 0, 0]));
}

/// An indirect mesh dispatch whose record has one count and two foreign
/// words, as the title's have.
#[test]
fn an_indirect_mesh_dispatch_keeps_its_target() {
    let mesh = "struct V { float4 at : SV_Position; };
        [outputtopology(\"triangle\")] [numthreads(1, 1, 1)]
        void main(out vertices V v[3], out indices uint3 t[1]) {
            SetMeshOutputCounts(3, 1);
            v[0].at = float4(-1, -1, 0, 1); v[1].at = float4(3, -1, 0, 1); v[2].at = float4(-1, 3, 0, 1);
            t[0] = uint3(0, 1, 2);
        }";
    let rig = Rig::new(D3D12_COMMAND_LIST_TYPE_DIRECT);
    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH, ..Default::default() };
    let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
    let mut signature: Option<ID3D12CommandSignature> = None;
    unsafe { rig.device.CreateCommandSignature(&desc, None, &mut signature) }.unwrap();
    let records = upload(&rig.device, &words(3, |i| if i == 0 { 1 } else { 0xDEAD_BEEF })).unwrap();
    let call = Call::Indirect { signature: signature.unwrap(), work: Work::DispatchMesh, stride: 12, max: 1, arguments: (records, 0), count: None, first_word: true };
    check_draw(&rig, ("ms", mesh), &call);
}

fn check_draw(rig: &Rig, first: (&str, &str), call: &Call) {
    let (pso, form) = rig.pso(Some(fixed()), &[first, ("ps", &PIXEL.replace("EXTRA", ""))]);
    let target = picture(&rig.device, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_BARRIER_LAYOUT_RENDER_TARGET);
    let targets: ID3D12DescriptorHeap = unsafe {
        rig.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
    }
    .unwrap();
    let rtv = at(&targets, 0, 0);
    let desc = D3D12_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT_R8G8B8A8_UNORM, ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D, ..Default::default() };
    unsafe { rig.device.CreateRenderTargetView(&target, Some(&desc), rtv) };
    registry::note_rtv(rtv.ptr, Some(&target), &desc);
    now(&rig.device, &rig.queue, |list| unsafe { list.ClearRenderTargetView(rtv, &[1.0; 4], None) });
    let raster = Raster {
        topology: D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST.0,
        viewports: vec![D3D12_VIEWPORT { Width: 8.0, Height: 8.0, MaxDepth: 1.0, ..Default::default() }],
        // Half the target: the rest must come back as it was.
        scissors: vec![RECT { left: 0, top: 0, right: 8, bottom: 4 }],
        blend: None,
        stencil: None,
        depth_bounds: None,
        colors: vec![rtv.ptr],
        single: false,
        depth: None,
        index: None,
        vertex: Vec::new(),
    };
    let state = State { pipeline: 0, root: rig.root_state(), raster: Some(raster) };
    let (c, tries) = rig.take(&pso, &form, &state, call).unwrap();
    assert_eq!(tries, 1);
    let after = &c.textures[0].after[0].1;
    // Red of texel 2 is the input's word 2; the untouched half stays white.
    assert_eq!((after[2 * 4], after[8 * 4 * 5]), (11, 255));
    check_replay(&rig.device, &round_trip(&c), "ps", &PIXEL.replace("EXTRA", "+ 0"), &PIXEL.replace("EXTRA", "* 0.5"));
}

/// Slots nobody noted, and inputs a variant adds, stop by name.
#[test]
fn what_is_not_known_is_refused() {
    let rig = Rig::new(D3D12_COMMAND_LIST_TYPE_DIRECT);
    let (pso, form) = rig.pso(None, &[("cs", &compute("0"))]);
    let mut root = rig.root_state();
    let state = State { pipeline: 0, root: root.clone(), raster: None };
    let (c, _) = rig.take(&pso, &form, &state, &Call::Dispatch([1, 1, 1])).unwrap();
    let more = compute("more[0]").replace("uint sum = 0;", "uint sum = 0; Buffer<uint> more = ResourceDescriptorHeap[src + 1];");
    let variant = Variant::given(&c, "more", vec![("cs".to_owned(), compile("cs", &more))]).unwrap();
    let refused = Replay::new(&rig.device, &c, &[variant], &Limits::WARP).err().unwrap();
    assert!(refused.starts_with(NOT_CAPTURED), "{refused}");
    // The same program told to read a slot with no known view.
    let RootSet::Constants { words, .. } = &mut root[0] else { unreachable!() };
    words[0] = 12;
    rig.device_null(12);
    let state = State { pipeline: 0, root, raster: None };
    let refused = rig.take(&pso, &form, &state, &Call::Dispatch([1, 1, 1])).unwrap_err();
    assert!(refused.starts_with(super::extent::UNKNOWN_SLOT), "{refused}");
}

impl Rig {
    /// A null view the registry is not told of.
    fn device_null(&self, slot: u32) {
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_UINT,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D12_BUFFER_SRV { NumElements: 1, ..Default::default() } },
        };
        unsafe { self.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&desc), self.slot(slot)) };
    }
}

/// An index past the heap is named, with the handle and the
/// heap; the same handle on a path not taken does not count.
#[test]
fn an_index_past_the_heap_is_named() {
    // Past only for the program: the read itself stays inside the real heap.
    let past = 1_500_009;
    let rig = Rig::new(D3D12_COMMAND_LIST_TYPE_DIRECT);
    rig.raw_view(past, &rig.input, 0, 64);
    let hlsl = |when: &str| {
        compute("odd").replace(
            "uint sum = 0;",
            &format!("uint sum = 0; uint odd = 0; if ({when}) {{ ByteAddressBuffer far = ResourceDescriptorHeap[src + {}]; odd = far.Load(0); }}", past - INPUT),
        )
    };
    let state = State { pipeline: 0, root: rig.root_state(), raster: None };
    let (pso, form) = rig.pso_for(past, None, &[("cs", &hlsl("id.x == 2"))]);
    let refused = rig.take(&pso, &form, &state, &Call::Dispatch([1, 1, 1])).unwrap_err();
    assert!(refused.starts_with(super::run::OVERFLOW), "{refused}");
    assert!(refused.contains(&format!("slot {past} (cs %")) && refused.contains("ByteAddressBuffer"), "{refused}");
    let (pso, form) = rig.pso_for(past, None, &[("cs", &hlsl("id.x == 200"))]);
    rig.take(&pso, &form, &state, &Call::Dispatch([1, 1, 1])).unwrap();
}

/// One call that cannot be taken does not end the program; as many as are
/// tried do, with the reason.
#[test]
fn a_program_outlives_a_call() {
    let program = Program::new(vec![2], 1, 0);
    program.state.lock().unwrap().tries = 1;
    program.retry("one", 2);
    assert_eq!(program.state.lock().unwrap().refused, None);
    program.state.lock().unwrap().tries = 2;
    program.retry("two", 2);
    assert_eq!(program.state.lock().unwrap().refused.as_deref(), Some("two"));
}

/// A call too large to bound never reaches the card.
#[test]
fn unbounded_calls_are_refused() {
    use super::scene::{UNBOUNDED, bounded};
    assert!(bounded(&file::Call::Dispatch([240, 135, 1])).is_ok());
    // More than 65,535 an axis, as the title's own indirect calls have.
    let wide = file::Call::Indirect { work: Work::Dispatch, stride: 12, count: 1, records: words(3, |i| if i == 0 { 74_760 } else { 1 }) };
    for call in [file::Call::Dispatch([70_000, 1, 1]), wide] {
        assert!(bounded(&call).is_ok());
    }
    let records = words(3, |_| 65535);
    let call = file::Call::Indirect { work: Work::Dispatch, stride: 12, count: 1, records };
    for call in [file::Call::Dispatch([65535, 65535, 2]), file::Call::Dispatch([u32::MAX, u32::MAX, u32::MAX]), call] {
        assert!(bounded(&call).unwrap_err().starts_with(UNBOUNDED));
    }
}

/// A program that traces rays has inputs no copy here takes.
#[test]
fn ray_queries_are_refused() {
    let hlsl = "RaytracingAccelerationStructure scene : register(t0); RWByteAddressBuffer o : register(u0);
        [numthreads(1, 1, 1)] void main() {
            RayDesc ray = { float3(0, 0, 0), 0, float3(0, 0, 1), 1 };
            RayQuery<RAY_FLAG_NONE> q; q.TraceRayInline(scene, 0, 255, ray); q.Proceed();
            o.Store(0, q.CommittedStatus());
        }";
    let text = Dxc::load().unwrap().disassemble(&compile("cs", hlsl)).unwrap();
    let refused = super::instrument::instrument(&text, &mut super::instrument::Legend::new(1, 1)).unwrap_err();
    assert_eq!(refused, super::instrument::RAY_QUERY);
}

/// A learned slot of a table follows the table.
#[test]
fn learned_slots_order() {
    let all = BTreeSet::from([Learned::Table { param: 1, offset: 2 }, Learned::Slot(4), Learned::Slot(4)]);
    assert_eq!(all.len(), 2);
}

#[test]
fn a_list_names_programs_by_their_ids() {
    let table = "rank\tkind\tstage_ids\n1\tcompute\t00000000000000ab\tx\n2\tdraw\tb6395e96c2908eef+3d12f1c5bbb190e7\ty\n3\tcompute\t00000000000000ab\tagain\n";
    assert_eq!(super::programs::read_list(table), [vec![0xab], vec![0xb639_5e96_c290_8eef, 0x3d12_f1c5_bbb1_90e7]]);
}

/// Every host call that writes a descriptor or makes a resource the title's
/// programs can read has its note in the same file: a new site without one
/// would leave captures refusing (unknown slot), never wrong.
#[test]
fn every_descriptor_write_is_noted() {
    fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() { files(&path, out) } else { out.push(path) }
        }
    }
    let mut all = Vec::new();
    for dir in ["src/descriptor", "src/console", "src/resource"] {
        files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir), &mut all);
    }
    let calls = [
        (".CreateShaderResourceView(", "note_srv"),
        (".CreateUnorderedAccessView(", "note_uav"),
        (".CreateConstantBufferView(", "note_cbv"),
        (".CreateRenderTargetView(", "note_rtv"),
        (".CreateDepthStencilView(", "note_dsv"),
        (".CreateSampler(", "note_sampler"),
        (".CopyDescriptors(", "note_copy"),
        (".CopyDescriptorsSimple(", "note_copy"),
    ];
    let mut missing = Vec::new();
    for path in all.iter().filter(|p| p.extension().is_some_and(|e| e == "rs") && !p.to_string_lossy().contains("test")) {
        let text = std::fs::read_to_string(path).unwrap();
        let code = text.split("#[cfg(test)]\nmod ").next().unwrap_or(&text);
        for (call, note) in calls {
            if code.contains(call) && !code.contains(note) {
                missing.push(format!("{}: {call}", path.file_name().unwrap().to_string_lossy()));
            }
        }
    }
    assert!(missing.is_empty(), "{missing:#?}");
}
