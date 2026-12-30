//! The record's own `x` as the execute's count argument
//! (`with_counted_records`): the exact host arguments through the list slot,
//! and on WARP the same image as the execute without a count.

use std::sync::Mutex;

use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

use super::*;
use crate::console::list::tests::{as_this, drop_proven, live_list};
use crate::console::list::{work, This};
use crate::resource::buffer::committed_buffer;

#[path = "../../../build_replacements.rs"]
#[allow(dead_code)]
mod table;

const SIDE: u32 = 64;
/// Bytes of a read-back row: the D3D12 row pitch, 64 pixels of 4 bytes.
const PITCH: usize = 256;
/// The arena's record spacing.
const STRIDE: u64 = 16;

/// Group `x` fills column `x` of 16; `y` and `z` change nothing.
const MESH: &str = "
struct V { float4 pos : SV_Position; };
[outputtopology(\"triangle\")]
[numthreads(1, 1, 1)]
void main(uint3 g : SV_GroupID, out vertices V v[4], out indices uint3 t[2]) {
    SetMeshOutputCounts(4, 2);
    float l = g.x / 8.0 - 1.0, r = l + 0.125;
    v[0].pos = float4(l, 1, 0.5, 1);
    v[1].pos = float4(r, 1, 0.5, 1);
    v[2].pos = float4(l, -1, 0.5, 1);
    v[3].pos = float4(r, -1, 0.5, 1);
    t[0] = uint3(0, 1, 2);
    t[1] = uint3(2, 1, 3);
}";
const PIXEL: &str = "float4 main() : SV_Target { return 1; }";

fn mesh_command(device: &ID3D12Device) -> ID3D12CommandSignature {
    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH, ..Default::default() };
    // The title's shape: one argument, stride 12.
    let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
    assert_eq!(mesh_signature(&[argument], desc.ByteStride), Ok(true));
    let mut out = None;
    // SAFETY: a live device and a complete description.
    unsafe { device.CreateCommandSignature(&desc, None, &mut out) }.expect("a command signature");
    out.expect("a command signature")
}

/// `(signature, max, arguments, offset, count, count offset)`.
type Call = (usize, u32, usize, u64, usize, u64);
static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());

extern "system" fn capture(_: usize, signature: usize, max: u32, arguments: usize, offset: u64, count: usize, count_offset: u64) {
    CALLS.lock().unwrap().push((signature, max, arguments, offset, count, count_offset));
}

#[test]
fn a_counted_plan_counts_with_the_records_first_word() {
    let plan = |records| mesh_plan(1, false, 0x230, records).unwrap();
    assert_eq!(plan(Records::Counted), MeshPlan { x_offset: 0x230, records: Records::Counted });
    assert_eq!(plan(Records::Counted).count_offset(), Some(0x230));
    assert_eq!(plan(Records::Host).count_offset(), None);
    assert_eq!(plan(Records::Console).count_offset(), None);
    assert_eq!(mesh_plan(2, false, 0, Records::Counted), Err("indirect-mesh-max"));
    assert_eq!(mesh_plan(1, true, 0, Records::Counted), Err("indirect-mesh-count"));
    assert_eq!(mesh_plan(1, false, 6, Records::Counted), Err("indirect-mesh-offset"));
}

#[test]
fn only_a_counted_site_passes_its_record_as_the_count() {
    const ENTRIES: usize = 96;
    let device = crate::texture::gpu_detile::tests::warp_device();
    let signature = mesh_command(&device);
    // The table is process-wide, and another test fills it for a moment.
    while note_signature(signature.as_raw() as usize, true).is_err() {
        std::thread::yield_now();
    }
    let arguments = committed_buffer(&device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 4096, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    // SAFETY: the live list just made.
    let native = unsafe { &*list }.barriers.clone().expect("enhanced barriers on WARP");
    // SAFETY: a live COM object: its first word is its table, copied with one
    // method replaced by a function of the same signature. The copy is leaked.
    unsafe {
        let object = native.as_raw().cast::<*const [usize; ENTRIES]>();
        let table = Box::leak(Box::new(**object));
        table[std::mem::offset_of!(ID3D12GraphicsCommandList_Vtbl, ExecuteIndirect) / 8] = capture as *const () as usize;
        *object = table;
    }
    let raw = |object: *mut std::ffi::c_void| -> This { object.cast_const().cast() };
    let execute = |at: u64| work::execute_indirect(this, raw(signature.as_raw()), 1, raw(arguments.as_raw()), at, std::ptr::null(), 0);
    with_host_records(|| execute(32));
    with_counted_records(|| execute(48));
    let (s, a) = (signature.as_raw() as usize, arguments.as_raw() as usize);
    assert_eq!(*CALLS.lock().unwrap(), [(s, 1, a, 32, 0, 0), (s, 1, a, 48, a, 48)]);
    // SAFETY: as above.
    assert!(!unsafe { &*list }.faulted());
    note_signature(s, false).unwrap();
    drop(native);
    drop_proven(list);
}

/// One pipeline-stream subobject (`alignas(void*) { type; inner; }`).
#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

#[repr(C)]
struct Stream {
    root: Sub<*mut std::ffi::c_void>,
    mesh: Sub<D3D12_SHADER_BYTECODE>,
    pixel: Sub<D3D12_SHADER_BYTECODE>,
    raster: Sub<D3D12_RASTERIZER_DESC>,
    depth: Sub<D3D12_DEPTH_STENCIL_DESC>,
    targets: Sub<D3D12_RT_FORMAT_ARRAY>,
}

struct Scene {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    signature: ID3D12CommandSignature,
    target: ID3D12Resource,
    heap: ID3D12DescriptorHeap,
}

fn compiled(source: &str, stage: u8) -> Vec<u8> {
    let dxc = table::find_dxc().expect("the pinned dxc (docs/building.md)");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shader.hlsl");
    std::fs::write(&path, source).unwrap();
    table::compile(&dxc, &path, stage, &dir.path().join("shader.dxil")).unwrap()
}

impl Scene {
    fn new() -> Self {
        let device = crate::texture::gpu_detile::tests::warp_device();
        let (mesh, pixel) = (compiled(MESH, 7), compiled(PIXEL, 6));
        let code = |b: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: b.as_ptr().cast(), BytecodeLength: b.len() };
        let mut formats = [DXGI_FORMAT::default(); 8];
        formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(SIDE),
            Height: SIDE,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        // SAFETY: plain creation calls on a live device with complete
        // descriptions, whose pointers outlive each call.
        unsafe {
            let mut blob: Option<ID3DBlob> = None;
            D3D12SerializeRootSignature(&D3D12_ROOT_SIGNATURE_DESC::default(), D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).unwrap();
            let blob = blob.unwrap();
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).unwrap();
            let mut stream = Stream {
                root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
                mesh: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, code(&mesh)),
                pixel: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, code(&pixel)),
                raster: Sub(
                    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
                    D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, ..Default::default() },
                ),
                depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL, D3D12_DEPTH_STENCIL_DESC::default()),
                targets: Sub(
                    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
                    D3D12_RT_FORMAT_ARRAY { RTFormats: formats, NumRenderTargets: 1 },
                ),
            };
            let pipeline = device
                .cast::<ID3D12Device2>()
                .unwrap()
                .CreatePipelineState(&D3D12_PIPELINE_STATE_STREAM_DESC {
                    SizeInBytes: size_of::<Stream>(),
                    pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast(),
                })
                .unwrap();
            let mut target: Option<ID3D12Resource> = None;
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_RENDER_TARGET, None, &mut target)
                .unwrap();
            let target = target.unwrap();
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
                .unwrap();
            device.CreateRenderTargetView(&target, None, heap.GetCPUDescriptorHandleForHeapStart());
            Scene {
                queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap(),
                fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap(),
                signature: mesh_command(&device),
                root,
                pipeline,
                target,
                heap,
                device,
            }
        }
    }

    /// The columns (of 16) one execute of `record` fills. The GPU writes the
    /// record into video memory just before, and the one barrier is the
    /// title's: to `EXECUTE_INDIRECT` / `INDIRECT_ARGUMENT`, whole buffer.
    fn columns(&self, record: [u32; 3], records: Records) -> Vec<usize> {
        let buffer = |heap, state, bytes| committed_buffer(&self.device, heap, state, bytes, D3D12_RESOURCE_FLAG_NONE).unwrap();
        let upload = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 4 * STRIDE);
        let arguments = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, 4 * STRIDE);
        let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, (PITCH * SIDE as usize) as u64);
        // The records beside it draw other columns: a wrong offset shows.
        let words: Vec<u32> = (0..4).flat_map(|i| if i == 2 { [record[0], record[1], record[2], 0] } else { [9, 1, 1, 0] }).collect();
        // SAFETY: live objects of one device; every range lies inside its
        // buffer; the submission is waited for before the read.
        unsafe {
            let mut at = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut at)).unwrap();
            std::ptr::copy_nonoverlapping(words.as_ptr(), at.cast(), words.len());
            upload.Unmap(0, None);
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList7 = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, &self.pipeline).unwrap();
            list.CopyBufferRegion(&arguments, 0, &upload, 0, 4 * STRIDE);
            barrier(
                &list,
                &[buffer_barrier(
                    &arguments,
                    [D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_EXECUTE_INDIRECT],
                    [D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT],
                )],
            );
            let view = self.heap.GetCPUDescriptorHandleForHeapStart();
            list.ClearRenderTargetView(view, &[0.0; 4], None);
            list.OMSetRenderTargets(1, Some(&view), false, None);
            list.SetGraphicsRootSignature(&self.root);
            list.RSSetViewports(&[D3D12_VIEWPORT { Width: SIDE as f32, Height: SIDE as f32, MaxDepth: 1.0, ..Default::default() }]);
            list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: SIDE as i32, bottom: SIDE as i32 }]);
            let plan = mesh_plan(1, false, 2 * STRIDE, records).unwrap();
            record_in(&list, &self.signature, &arguments, plan);
            let transition = |before, after| D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(&self.target),
                        Subresource: 0,
                        StateBefore: before,
                        StateAfter: after,
                    }),
                },
            };
            list.ResourceBarrier(&[transition(D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.target),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let footprint = D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R8G8B8A8_UNORM, Width: SIDE, Height: SIDE, Depth: 1, RowPitch: PITCH as u32 };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&back),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: footprint } },
            };
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.ResourceBarrier(&[transition(D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET)]);
            list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
            let value = self.fence.GetCompletedValue() + 1;
            self.queue.Signal(&self.fence, value).unwrap();
            self.fence.SetEventOnCompletion(value, HANDLE::default()).unwrap();
            self.device.GetDeviceRemovedReason().expect("a live WARP device");
            back.Map(0, None, Some(&mut at)).unwrap();
            let image = std::slice::from_raw_parts(at.cast::<u8>(), PITCH * SIDE as usize).to_vec();
            back.Unmap(0, None);
            let lit = |x: usize, y: usize| image[y * PITCH + x * 4] == 0xFF;
            let filled: Vec<usize> = (0..16).filter(|c| lit(c * 4, 0)).collect();
            // Whole columns and nothing else.
            for (y, x) in (0..SIDE as usize).flat_map(|y| (0..SIDE as usize).map(move |x| (y, x))) {
                assert_eq!(lit(x, y), filled.contains(&(x / 4)), "pixel {x},{y} of {record:?} {records:?}");
            }
            filled
        }
    }
}

fn record_in(list: &ID3D12GraphicsCommandList7, signature: &ID3D12CommandSignature, arguments: &ID3D12Resource, plan: MeshPlan) {
    let sampled = |_| panic!("no record is built");
    record(&list.cast().unwrap(), None, None, signature, arguments, plan, sampled).unwrap();
}

#[test]
fn a_counted_record_draws_the_same_image_and_nothing_when_empty() {
    let scene = Scene::new();
    // `x` over 1 is still one command of `x` groups: `MaxCommandCount` is 1.
    // A zero `y` or `z` draws nothing, as without the count.
    let cases: [([u32; 3], usize); 6] =
        [([0, 1, 1], 0), ([1, 1, 1], 1), ([5, 1, 1], 5), ([0, 1, 1], 0), ([5, 0, 1], 0), ([5, 1, 0], 0)];
    for (record, columns) in cases {
        let expected: Vec<usize> = (0..columns).collect();
        for records in [Records::Host, Records::Counted] {
            assert_eq!(scene.columns(record, records), expected, "{record:?} {records:?}");
        }
    }
}
