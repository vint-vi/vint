//! Bind-path cost on the real adapter (review 2, F7): each bind slot the
//! title calls per draw, through the console table's function pointers, on a
//! live direct list with the identity heap, the visible sampler heap and a
//! derived-style root signature (a promoted view table) bound. Beside it, the
//! same host calls issued straight on the native list: the driver's floor.
//! The difference is this layer's own cost per bind.
//!
//! Ignored by default (it needs the GPU, publishes the process-wide identity
//! heap and prints timings); run it alone, in release:
//! `cargo test --release -p enginehook-d3d12 --lib console::list::dispatch::tests_bench_binds -- --ignored --nocapture --test-threads=1`.

use super::super::tests::{as_this, drop_proven, live_list};
use super::super::*;
use crate::descriptor::heaps::{register_visible_sampler, HeapRange};
use crate::descriptor::view_word::WordTable;
use crate::pipeline::variant::masked_tests::{masked_parts, plan};
use crate::pipeline::{
    MaskedVariant, Pipeline, PipelineObject, RootSignature, RootSignatureObject, ShaderBytecode, ShaderContainer, ShaderStage,
    TableCbvParams, NO_MASK_PARAM, NO_WORDS_PARAM,
};
use std::hint::black_box;
use std::time::Instant;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16_UINT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

/// Draws per round and rounds (the best round is reported: the floor of
/// this machine, not its noise).
const DRAWS: usize = 20_000;
const ROUNDS: usize = 12;
/// Descriptors in the bench's identity heap.
const VIEWS: u32 = 4096;
/// The fake engine CPU base of the identity heap (never dereferenced).
const ENGINE_BASE: u64 = 0x7000_0000_0000;

type TableSlot = extern "system" fn(This, u32, D3D12_GPU_DESCRIPTOR_HANDLE) -> HRESULT;
type Constants = extern "system" fn(This, u32, u32, *const u32, u32) -> HRESULT;
type View = extern "system" fn(This, u32, u64) -> HRESULT;
type Vertex = extern "system" fn(This, u32, u32, *const D3D12_VERTEX_BUFFER_VIEW) -> HRESULT;
type Index = extern "system" fn(This, *const D3D12_INDEX_BUFFER_VIEW) -> HRESULT;
type SetObject = extern "system" fn(This, This);

fn slot<T>(offset: usize) -> T {
    let f = TABLE.0[offset / 8];
    assert!(!f.is_null());
    // SAFETY: the table entry at `offset` has the slot's signature `T`.
    black_box(unsafe { std::mem::transmute_copy(&f) })
}

struct Rig {
    device: ID3D12Device,
    roots: [ID3D12RootSignature; 2],
    object: *mut RootSignatureObject,
    /// A second signature object (another layout), for the alternating
    /// root-signature bind.
    other: *mut RootSignatureObject,
    /// Two pipeline objects, for the alternating pipeline bind.
    pipelines: [*mut PipelineObject; 2],
    view_gpu: u64,
    sampler_gpu: u64,
    sampler_increment: u64,
    va: u64,
    _buffer: ID3D12Resource,
}

/// The title signature after derivation: 0 a view table's word, 1 four
/// constants, 2 a root SRV, 3 a root UAV, 4 a sampler table's word, 5 the
/// view table's appended constant-view table (`table_cbv_param.rs`).
fn root_signature(device: &ID3D12Device, space: u32) -> ID3D12RootSignature {
    let constants = |register, values| D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: register, RegisterSpace: 0, Num32BitValues: values },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let view = |kind, register| D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: register,
                RegisterSpace: 0,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let range = D3D12_DESCRIPTOR_RANGE1 {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_CBV,
        NumDescriptors: u32::MAX,
        BaseShaderRegister: 0,
        RegisterSpace: space,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let params = [
        constants(0, 1),
        constants(1, 4),
        view(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
        view(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        constants(2, 1),
        D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: &range },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: windows::Win32::Graphics::Direct3D12::D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
            },
        },
    };
    let mut blob = None;
    unsafe { D3D12SerializeVersionedRootSignature(&desc, &mut blob, None) }.expect("serialized");
    let blob = blob.expect("blob");
    let bytes = unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) };
    unsafe { device.CreateRootSignature(0, bytes) }.expect("root signature")
}

impl Rig {
    fn on(device: ID3D12Device) -> Self {
        let identity =
            crate::descriptor::identity::create(&device, ENGINE_BASE, u64::from(VIEWS) * 32, VIEWS).expect("identity heap");
        let sampler_desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
            NumDescriptors: 256,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let sampler: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&sampler_desc) }.expect("sampler heap");
        let sampler_increment = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER) };
        let sampler_gpu = unsafe { sampler.GetGPUDescriptorHandleForHeapStart() }.ptr;
        let range = HeapRange {
            cpu_start: unsafe { sampler.GetCPUDescriptorHandleForHeapStart() }.ptr,
            count: 256,
            increment: sampler_increment,
            heap_type: 1,
            gpu_start: Some(sampler_gpu),
            words: WordTable::NONE,
        };
        register_visible_sampler(range, sampler).expect("one sampler heap");
        let roots = [root_signature(&device, 100), root_signature(&device, 101)];
        let objects = roots.each_ref().map(|root| {
            Box::into_raw(Box::new(RootSignatureObject::new(
                RootSignature::borrowed(root),
                NO_MASK_PARAM,
                NO_WORDS_PARAM,
                TableCbvParams::with(&[(0, 5)]),
            )))
        });
        let (masked_root, _, vs, _, ps) = masked_parts(&device);
        let stages = [
            ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
            ShaderBytecode { stage: ShaderStage::Pixel, bytes: &ps, container: ShaderContainer::HostDxil },
        ];
        let pipelines = [1, 4].map(|samples| {
            let host = Pipeline::create_graphics(&device, &plan(&masked_root, &stages, samples)).expect("pipeline");
            Box::into_raw(Box::new(PipelineObject::graphics(host, false, MaskedVariant::none())))
        });
        let buffer = buffer(&device);
        let va = unsafe { buffer.GetGPUVirtualAddress() };
        Self {
            view_gpu: identity.gpu_start(),
            device,
            roots,
            object: objects[0],
            other: objects[1],
            pipelines,
            sampler_gpu,
            sampler_increment: u64::from(sampler_increment),
            va,
            _buffer: buffer,
        }
    }

    fn view_table(&self, i: usize) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.view_gpu + ((i * 8) % (VIEWS as usize - 8)) as u64 * 32 }
    }

    fn sampler_table(&self, i: usize) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.sampler_gpu + (i % 200) as u64 * self.sampler_increment }
    }

    fn vertex(&self, i: usize) -> D3D12_VERTEX_BUFFER_VIEW {
        D3D12_VERTEX_BUFFER_VIEW { BufferLocation: self.va + (i % 1024) as u64 * 256, SizeInBytes: 4096, StrideInBytes: 32 }
    }

    fn index(&self, i: usize) -> D3D12_INDEX_BUFFER_VIEW {
        D3D12_INDEX_BUFFER_VIEW { BufferLocation: self.va + (i % 1024) as u64 * 256, SizeInBytes: 4096, Format: DXGI_FORMAT_R16_UINT }
    }
}

fn buffer(device: &ID3D12Device) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: 1 << 20,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut out: Option<ID3D12Resource> = None;
    unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut out) }
        .expect("a buffer");
    out.expect("a buffer")
}

/// One bench shape: what a round records per draw, and how many binds that is.
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    /// The per-draw mix: two tables (one promoted), four constants, a root
    /// SRV, one vertex buffer and the index buffer.
    Mix,
    ViewTable,
    SamplerTable,
    Constants,
    Srv,
    Vertex,
    Index,
    /// Two pipelines, alternating.
    Pipeline,
    /// Two root signatures, alternating.
    RootSignature,
    /// The same pipeline again (a redundant bind).
    PipelineSame,
    /// The same view table again (a redundant bind).
    ViewTableSame,
}

impl Shape {
    const ALL: [Shape; 11] = [
        Shape::Mix,
        Shape::ViewTable,
        Shape::SamplerTable,
        Shape::Constants,
        Shape::Srv,
        Shape::Vertex,
        Shape::Index,
        Shape::Pipeline,
        Shape::RootSignature,
        Shape::PipelineSame,
        Shape::ViewTableSame,
    ];

    fn binds(self) -> usize {
        match self {
            Shape::Mix => 6,
            _ => 1,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Shape::Mix => "mix (6 slots/draw)",
            Shape::ViewTable => "view table + cbv table",
            Shape::SamplerTable => "sampler table",
            Shape::Constants => "4 root constants",
            Shape::Srv => "root srv",
            Shape::Vertex => "vertex buffers (1)",
            Shape::Index => "index buffer",
            Shape::Pipeline => "pipeline (alternating)",
            Shape::RootSignature => "root signature (alternating)",
            Shape::PipelineSame => "pipeline (same again)",
            Shape::ViewTableSame => "view table (same again)",
        }
    }
}

/// How a round issues the binds.
#[derive(Clone, Copy, PartialEq)]
enum Via {
    /// Through the console slots (this layer, then the host).
    Console,
    /// The same host calls straight on the native list (the driver floor).
    Host,
}

/// Bytes streamed between two draws in a cold round: more than the L2, so
/// the bind path's lines come back from L3 as they do under the title.
const EVICT: usize = 4 << 20;

/// One round of `shape` on a fresh list: ns per bind. `cold` streams
/// [`EVICT`] bytes between draws and times only the binds (`rdtsc` around
/// each draw, the empty pair's cost removed).
fn round(rig: &Rig, shape: Shape, via: Via, cold: Option<&mut Vec<u64>>) -> f64 {
    let (list, _allocator) = live_list(&rig.device);
    let this = as_this(list);
    let set_root: SetObject = slot(console_slot::SET_GRAPHICS_ROOT_SIGNATURE);
    set_root(this, rig.object.cast());
    let table: TableSlot = slot(console_slot::SET_GRAPHICS_ROOT_DESCRIPTOR_TABLE);
    let constants: Constants = slot(console_slot::SET_GRAPHICS_ROOT_32BIT_CONSTANTS);
    let srv: View = slot(console_slot::SET_GRAPHICS_ROOT_SHADER_RESOURCE_VIEW);
    let vertex: Vertex = slot(console_slot::IA_SET_VERTEX_BUFFERS);
    let index: Index = slot(console_slot::IA_SET_INDEX_BUFFER);
    let set_pipeline: SetObject = slot(console_slot::SET_PIPELINE_STATE);
    let native = match unsafe { &*list }.native() {
        Some(ListHandle::Direct(direct)) => direct.raw().clone(),
        _ => panic!("a direct list"),
    };
    let hosts = rig.pipelines.map(|p| unsafe { &*p }.host().clone());
    let words = [1u32, 2, 3, 4];
    let host = via == Via::Host;
    let one = |i: usize| {
        let i = if matches!(shape, Shape::PipelineSame | Shape::ViewTableSame) { 0 } else { i };
        let (vt, st, vb, ib) = (rig.view_table(i), rig.sampler_table(i), rig.vertex(i), rig.index(i));
        let address = rig.va + (i % 1024) as u64 * 256;
        let (view_table, sampler_table) = (
            || {
                if host {
                    unsafe {
                        native.SetGraphicsRoot32BitConstant(0, (vt.ptr - rig.view_gpu) as u32, 0);
                        native.SetGraphicsRootDescriptorTable(5, vt);
                    }
                } else {
                    table(this, 0, vt);
                }
            },
            || {
                if host {
                    unsafe { native.SetGraphicsRoot32BitConstant(4, (st.ptr - rig.sampler_gpu) as u32, 0) };
                } else {
                    table(this, 4, st);
                }
            },
        );
        let constants = || {
            if host {
                unsafe { native.SetGraphicsRoot32BitConstants(1, 4, words.as_ptr().cast(), 0) };
            } else {
                constants(this, 1, 4, words.as_ptr(), 0);
            }
        };
        let srv = || {
            if host {
                unsafe { native.SetGraphicsRootShaderResourceView(2, address) };
            } else {
                srv(this, 2, address);
            }
        };
        let vertex = || {
            if host {
                unsafe { native.IASetVertexBuffers(0, Some(std::slice::from_ref(&vb))) };
            } else {
                vertex(this, 0, 1, &vb);
            }
        };
        let index = || {
            if host {
                unsafe { native.IASetIndexBuffer(Some(&ib)) };
            } else {
                index(this, &ib);
            }
        };
        match shape {
            Shape::Mix => {
                view_table();
                sampler_table();
                constants();
                srv();
                vertex();
                index();
            }
            Shape::ViewTable | Shape::ViewTableSame => view_table(),
            Shape::SamplerTable => sampler_table(),
            Shape::Constants => constants(),
            Shape::Srv => srv(),
            Shape::Vertex => vertex(),
            Shape::Index => index(),
            Shape::Pipeline | Shape::PipelineSame => {
                if host {
                    unsafe { native.SetPipelineState(&hosts[i & 1]) };
                } else {
                    set_pipeline(this, rig.pipelines[i & 1].cast());
                }
            }
            Shape::RootSignature => {
                if host {
                    unsafe { native.SetGraphicsRootSignature(&rig.roots[i & 1]) };
                } else {
                    set_root(this, if i & 1 == 0 { rig.other } else { rig.object }.cast());
                }
            }
        }
    };
    let ns = match cold {
        None => {
            let start = Instant::now();
            for i in 0..DRAWS {
                one(i);
            }
            start.elapsed().as_nanos() as f64 / (DRAWS * shape.binds()) as f64
        }
        Some(evict) => {
            use core::arch::x86_64::_rdtsc;
            let draws = DRAWS / 8;
            let (wall, t0) = (Instant::now(), unsafe { _rdtsc() });
            let (mut ticks, mut empty) = (0u64, 0u64);
            let mut sink = 0u64;
            for i in 0..draws {
                for line in evict.iter_mut().step_by(8) {
                    *line = line.wrapping_add(1);
                    sink = sink.wrapping_add(*line);
                }
                let a = unsafe { _rdtsc() };
                let b = unsafe { _rdtsc() };
                one(i);
                let c = unsafe { _rdtsc() };
                empty += b - a;
                ticks += c - b;
            }
            black_box(sink);
            let per_ns = (unsafe { _rdtsc() } - t0) as f64 / wall.elapsed().as_nanos() as f64;
            (ticks.saturating_sub(empty)) as f64 / per_ns / (draws * shape.binds()) as f64
        }
    };
    let console = unsafe { &*list };
    assert!(!console.faulted(), "the bench list recorded every bind");
    drop(native);
    drop_proven(list);
    ns
}

enginehook_contract::test_card::card_test! {
because "it times the card's driver";
fn bind_path_cost_per_slot() {
    report(&Rig::on(enginehook_contract::test_card::card().device()));
}
}

/// The same on WARP ([`crate::descriptor::tests_bench_stub`]), with no real
/// GPU touched: the own-cost column is this layer's.
#[test]
#[ignore = "prints timings; run alone in release"]
fn bind_path_cost_per_slot_on_warp() {
    report(&Rig::on(crate::descriptor::tests_bench_stub::device()));
}

fn report(rig: &Rig) {
    let mut evict = vec![0u64; EVICT / 8];
    // Warm the driver's command allocator and the caches once.
    for shape in Shape::ALL {
        round(rig, shape, Via::Console, None);
        round(rig, shape, Via::Host, None);
    }
    let best = |shape, via, evict: &mut Vec<u64>, cold: bool| {
        (0..ROUNDS)
            .map(|_| round(rig, shape, via, cold.then_some(&mut *evict)))
            .fold(f64::MAX, f64::min)
    };
    println!("bind path, best of {ROUNDS} rounds (ns per bind): console / host floor / own cost");
    for (cold, label) in [(false, "hot caches"), (true, "cold caches (4 MiB streamed per draw)")] {
        println!(" {label}:");
        for shape in Shape::ALL {
            let console = best(shape, Via::Console, &mut evict, cold);
            let host = best(shape, Via::Host, &mut evict, cold);
            println!("  {:<30} {console:>7.1} {host:>7.1} {:>7.1}", shape.name(), console - host);
        }
    }
    let _ = &rig.roots;
}

#[test]
#[ignore = "prints the hot field offsets"]
fn hot_field_offsets() {
    use std::mem::offset_of;
    println!(
        "faulted={:#x} open={:#x} carry={:#x} native={:#x} heaps={:#x} draw={:#x} pool={:#x} size={:#x}",
        offset_of!(ConsoleList, faulted),
        offset_of!(ConsoleList, recording_open),
        offset_of!(ConsoleList, carry),
        offset_of!(ConsoleList, native),
        offset_of!(ConsoleList, heaps_bound),
        offset_of!(ConsoleList, draw),
        offset_of!(ConsoleList, pool),
        std::mem::size_of::<ConsoleList>(),
    );
}
