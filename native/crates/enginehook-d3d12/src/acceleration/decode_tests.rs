//! The decode pass against a CPU reference of the console builder's
//! `LoadTriangles` arithmetic (test-only), on a real device, then a BLAS
//! built from its outputs; and the shape refusals.

use super::*;
use crate::acceleration::NativeDescs;
use crate::acceleration::resource::upload_bytes;
// The stand-in buffers are live ranges of the diagnostics address check.
use crate::acceleration::tests::create_buffer;
use crate::error::Error;
use enginehook_contract::accel::{
    ACCEL_FLAG_PREFER_FAST_TRACE, AccelBuild, AccelGeometryFlags, AccelIndex, AccelInputs,
    AccelTriangles,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD, D3D12_RANGE,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, ID3D12CommandList, ID3D12Device5,
};

/// CPU reference: one quantized position (`LoadTriangles` vertex code 0).
fn position(d0: u32, d1: u32, header: &[u8]) -> [f32; 3] {
    let f = |at: usize| f32::from_le_bytes(header[at..at + 4].try_into().unwrap());
    let q = [(d0 >> 8) as f32, (((d1 & 0xFFFF) << 8) | (d0 & 0xFF)) as f32, (d1 >> 16) as f32];
    let p: [f32; 3] = std::array::from_fn(|k| f(96 + 4 * k) + f(112 + 4 * k) * q[k]);
    match u32::from_le_bytes(header[108..112].try_into().unwrap()) {
        0 => [p[2], p[1], p[0]],
        1 => [p[1], p[2], p[0]],
        _ => p,
    }
}

/// CPU reference: one triangle of a packed buffer (index mode 4).
fn triangle(packed: &[u8], t: u32, flip: bool) -> [u16; 3] {
    let u = |at: u32| u32::from_le_bytes(packed[at as usize..at as usize + 4].try_into().unwrap());
    let h = |at: u32| u16::from_le_bytes(packed[at as usize..at as usize + 2].try_into().unwrap());
    let triangles = 12 + 16 * (u(0) & 0x1FFFF);
    let list = triangles + 4 * u(4);
    let w = u(triangles + 4 * t);
    let m = 12 + 16 * (w >> 21);
    let offset = (u(m + 4) & 0xFFFF) | if u(m) & 0x4000 != 0 { 0x10000 } else { 0 };
    let base = list + 2 * offset;
    let v = [h(base + 2 * (w & 0x7F)), h(base + 2 * (w >> 7 & 0x7F)), h(base + 2 * (w >> 14 & 0x7F))];
    if flip { [v[2], v[1], v[0]] } else { v }
}

/// A small deterministic generator.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
}

/// A quantized vertex buffer: the 128-byte header, then `count` vertices of
/// `stride` bytes (the console builder reads the header at `VB - 128`).
fn quantized(count: u32, stride: u32, selector: u32, rng: &mut Lcg) -> Vec<u8> {
    let mut bytes = vec![0u8; 128 + (count * stride) as usize];
    for (k, value) in [-3.5f32, 2.25, 100.0].iter().enumerate() {
        bytes[96 + 4 * k..100 + 4 * k].copy_from_slice(&value.to_le_bytes());
    }
    bytes[108..112].copy_from_slice(&selector.to_le_bytes());
    for (k, value) in [1.0 / 4096.0f32, 1.0 / 1024.0, 0.5].iter().enumerate() {
        bytes[112 + 4 * k..116 + 4 * k].copy_from_slice(&value.to_le_bytes());
    }
    for i in 0..count {
        let at = 128 + (i * stride) as usize;
        bytes[at..at + 4].copy_from_slice(&rng.next().to_le_bytes());
        bytes[at + 4..at + 8].copy_from_slice(&rng.next().to_le_bytes());
    }
    bytes
}

/// A packed buffer of `triangles` triangles over three meshlets (one with
/// the 0x10000 list offset bit) whose list entries name vertices below
/// `vertices`; header word 0 carries bits above the meshlet count.
fn packed(triangles: u32, vertices: u32, rng: &mut Lcg) -> Vec<u8> {
    let meshlets = 3u32;
    let offsets = [0u32, 300, 0x1_0000 + 40];
    let list_len = 0x1_0000 + 40 + 128;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(meshlets | 0xABC0_0000).to_le_bytes());
    bytes.extend_from_slice(&triangles.to_le_bytes());
    bytes.extend_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
    for offset in offsets {
        let r0 = if offset & 0x1_0000 != 0 { 0x4000u32 | 0x13 } else { 0x13 };
        bytes.extend_from_slice(&r0.to_le_bytes());
        bytes.extend_from_slice(&((offset & 0xFFFF) | 0x5A_0000).to_le_bytes());
        bytes.extend_from_slice(&[0u8; 8]);
    }
    for _ in 0..triangles {
        let m = rng.next() % meshlets;
        let local = |rng: &mut Lcg| rng.next() & 0x7F;
        let w = local(rng) | local(rng) << 7 | local(rng) << 14 | m << 21;
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    for _ in 0..list_len {
        bytes.extend_from_slice(&((rng.next() % vertices) as u16).to_le_bytes());
    }
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
    bytes
}

fn upload(device: &ID3D12Device, bytes: &[u8]) -> ID3D12Resource {
    let buffer = create_buffer(
        device,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_RESOURCE_FLAG_NONE,
        bytes.len() as u64,
    )
    .expect("the upload");
    upload_bytes(&buffer, bytes).expect("the bytes land");
    buffer
}

/// One default-heap block the outputs are bump-reserved in.
struct Block {
    resource: ID3D12Resource,
    base: u64,
    used: u64,
}

impl DecodePlace for Block {
    fn reserve(&mut self, bytes: u64) -> Result<(ID3D12Resource, u64)> {
        let at = (self.used + 255) & !255;
        self.used = at + bytes;
        Ok((self.resource.clone(), self.base + at))
    }
}

fn ray_device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

fn geometry(vertices: u32, triangles: u32, decode: AccelDecode) -> AccelGeometry {
    AccelGeometry::Triangles(AccelTriangles {
        vertex_buffer: if decode.positions.is_some() { 0 } else { 0x1_0000 },
        vertex_stride: 12,
        vertex_count: vertices,
        vertex_format: 6,
        index: Some(AccelIndex {
            buffer: if decode.indices.is_some() { 0 } else { 0x2_0000 },
            format: 0x39,
            count: 3 * triangles,
        }),
        transform: None,
        flags: AccelGeometryFlags { opaque: true, no_duplicate_any_hit: false },
        decode,
    })
}

#[test]
fn the_pass_matches_the_builder_arithmetic_and_feeds_a_build() {
    // To the end of the test: the list runs on the pipelines of this device.
    let _pipelines = crate::acceleration::tests::decode_pipelines();
    let device = ray_device();
    let device5: ID3D12Device5 = device.cast().expect("a DXR device");
    let mut rng = Lcg(0x5EED);
    let (vertices, triangles) = (300u32, 101u32);
    // Three vertex buffers (the three axis orders, strides 8 and 12) and two
    // packed buffers (as is and flipped).
    let sources: Vec<(Vec<u8>, u32)> =
        [(0u32, 8u32), (1, 12), (7, 8)].iter().map(|&(sel, stride)| (quantized(vertices, stride, sel, &mut rng), stride)).collect();
    let packs: Vec<Vec<u8>> = (0..2).map(|_| packed(triangles, vertices, &mut rng)).collect();
    let vbs: Vec<ID3D12Resource> = sources.iter().map(|(b, _)| upload(&device, b)).collect();
    let ibs: Vec<ID3D12Resource> = packs.iter().map(|b| upload(&device, b)).collect();
    let va = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
    let mut geometries: Vec<AccelGeometry> = (0..3)
        .map(|k| {
            let base = va(&vbs[k]);
            geometry(
                vertices,
                triangles,
                AccelDecode {
                    positions: Some(AccelQuantized { vertices: base + 128, stride: sources[k].1, header: base }),
                    indices: (k < 2).then(|| AccelPacked { buffer: va(&ibs[k]), flip: k == 1 }),
                },
            )
        })
        .collect();
    // The third geometry decodes its positions only and is non-indexed.
    if let AccelGeometry::Triangles(t) = &mut geometries[2] {
        t.index = None;
    }

    let block_bytes = 1 << 20;
    let block = create_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        block_bytes,
    )
    .expect("the output block");
    let mut place = Block { resource: block.clone(), base: va(&block), used: 0 };

    // The prebuild sees the plan's shape with its source addresses (never read).
    let mut descs = NativeDescs::new();
    let shaped: Vec<AccelGeometry> = geometries
        .iter()
        .map(|g| match *g {
            AccelGeometry::Triangles(mut t) => {
                t.vertex_buffer = 0x1_0000;
                if let Some(index) = t.index.as_mut() {
                    index.buffer = 0x2_0000;
                }
                t.decode = AccelDecode::default();
                AccelGeometry::Triangles(t)
            }
            other => other,
        })
        .collect();
    let sizes = descs
        .prebuild(&device5, &AccelInputs::BottomLevel(&shaped), ACCEL_FLAG_PREFER_FAST_TRACE)
        .expect("the prebuild");
    let dest = create_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        sizes.result,
    )
    .expect("the structure");
    let scratch = create_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        sizes.scratch.max(256),
    )
    .expect("the scratch");
    let readback = create_buffer(
        &device,
        D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_FLAG_NONE,
        block_bytes,
    )
    .expect("the readback");

    use crate::command::{Allocator, List};
    use crate::queue::{Direct, DirectQueue};
    let queue = DirectQueue::create(&device).expect("the queue");
    let allocator = Allocator::<Direct>::create(&device).expect("the allocator");
    let mut list = List::<Direct>::create(&device, &allocator).expect("the list");
    list.reset(&allocator).expect("the list reopens");
    let list4: ID3D12GraphicsCommandList4 = list.raw().cast().expect("a DXR list");

    let mut decoder = Decoder::new();
    // An earlier batch of the list used the same outputs and scratch: `finish`
    // and one barrier let the next one write them again.
    let mut earlier = geometries[1..].to_vec();
    decoder.record(&device, &list4, &mut earlier, &mut place).expect("the earlier decode records");
    let build = AccelBuild {
        dest: va(&dest),
        inputs: AccelInputs::BottomLevel(&earlier),
        flags: ACCEL_FLAG_PREFER_FAST_TRACE,
        source: 0,
        scratch: va(&scratch),
        compacted_size: None,
    };
    descs.record_build(&list4, &build).expect("the earlier build");
    decoder.finish(&list4);
    let all = D3D12_RESOURCE_BARRIER { Type: D3D12_RESOURCE_BARRIER_TYPE_UAV, ..Default::default() };
    unsafe { list4.ResourceBarrier(&[all]) };
    place.used = 0;
    let counts = decoder.record(&device, &list4, &mut geometries, &mut place).expect("the decode records");
    assert_eq!(counts, (3, 2));
    assert!(geometries.iter().all(|g| matches!(g, AccelGeometry::Triangles(t) if t.decode == AccelDecode::default())));
    let build = AccelBuild {
        dest: va(&dest),
        inputs: AccelInputs::BottomLevel(&geometries),
        flags: ACCEL_FLAG_PREFER_FAST_TRACE,
        source: 0,
        scratch: va(&scratch),
        compacted_size: None,
    };
    descs.record_build(&list4, &build).expect("the build reads the outputs");
    decoder.finish(&list4);
    unsafe {
        list4.ResourceBarrier(&[crate::acceleration::resource::transition(
            &block,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list4.CopyResource(&readback, &block);
    }
    list.close().expect("the list closes");
    let submitted: ID3D12CommandList = list.raw().cast().expect("the list cast");
    queue.execute(&[Some(submitted)]).expect("the submit");
    let mut fence = queue.create_fence(&device).expect("the fence");
    fence.signal(1).expect("the signal");
    fence.wait_for(1, 30_000).expect("the fence is reached");
    assert!(unsafe { device.GetDeviceRemovedReason() }.is_ok(), "the device survived");

    let mut mapped = std::ptr::null_mut();
    let read = D3D12_RANGE { Begin: 0, End: block_bytes as usize };
    unsafe { readback.Map(0, Some(&read), Some(&mut mapped)) }.expect("the readback maps");
    let out = unsafe { std::slice::from_raw_parts(mapped as *const u8, block_bytes as usize) };
    let base = va(&block);
    for (k, g) in geometries.iter().enumerate() {
        let AccelGeometry::Triangles(t) = g else { unreachable!() };
        let (bytes, stride) = &sources[k];
        for i in 0..vertices {
            let at = 128 + (i * stride) as usize;
            let d0 = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            let d1 = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap());
            let o = (t.vertex_buffer - base) as usize + 12 * i as usize;
            let gpu: [f32; 3] = std::array::from_fn(|c| f32::from_le_bytes(out[o + 4 * c..o + 4 * c + 4].try_into().unwrap()));
            assert_eq!(gpu, position(d0, d1, &bytes[..128]), "geometry {k} vertex {i}");
        }
        if let (Some(index), true) = (t.index, k < 2) {
            for tri in 0..triangles {
                let o = (index.buffer - base) as usize + 6 * tri as usize;
                let gpu: [u16; 3] = std::array::from_fn(|c| u16::from_le_bytes(out[o + 2 * c..o + 2 * c + 2].try_into().unwrap()));
                assert_eq!(gpu, triangle(&packs[k], tri, k == 1), "geometry {k} triangle {tri}");
                assert!(gpu.iter().all(|&v| u32::from(v) < vertices));
            }
        }
    }
    unsafe { readback.Unmap(0, Some(&D3D12_RANGE::default())) };
    drop((vbs, ibs, dest, scratch));
}

#[test]
fn bad_sources_are_refused_by_name_before_anything_is_recorded() {
    let quantized = |vertices, stride, header| AccelDecode {
        positions: Some(AccelQuantized { vertices, stride, header }),
        indices: None,
    };
    let name = |g: AccelGeometry| match shape(&g) {
        Err(Error::Unsupported { shape, .. }) => shape,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!(name(geometry(3, 1, quantized(0x1002, 8, 0xF82))), "acceleration-decode-align");
    assert_eq!(name(geometry(3, 1, quantized(0x1000, 6, 0xF80))), "acceleration-decode-stride");
    assert_eq!(name(geometry(3, 1, quantized(0x1000, 10, 0xF80))), "acceleration-decode-stride");
    assert_eq!(name(geometry(0, 1, quantized(0x1000, 8, 0xF80))), "acceleration-decode-count");
    let packed = |buffer| AccelDecode { positions: None, indices: Some(AccelPacked { buffer, flip: false }) };
    assert_eq!(name(geometry(3, 1, packed(0x2002))), "acceleration-decode-align");
    let mut odd = geometry(3, 1, packed(0x2000));
    if let AccelGeometry::Triangles(t) = &mut odd {
        t.index.as_mut().unwrap().count = 4;
    }
    assert_eq!(name(odd), "acceleration-decode-count");
    let mut r32 = geometry(3, 1, packed(0x2000));
    if let AccelGeometry::Triangles(t) = &mut r32 {
        t.index.as_mut().unwrap().format = 0x2A;
    }
    assert_eq!(name(r32), "acceleration-decode-format");
    assert_eq!(shape(&geometry(3, 1, AccelDecode::default())).unwrap(), None);
}

#[test]
fn a_pending_decode_never_reaches_a_build_desc() {
    let g = [geometry(
        3,
        1,
        AccelDecode { positions: None, indices: Some(AccelPacked { buffer: 0x2000, flip: false }) },
    )];
    let build = AccelBuild {
        dest: 0x10000,
        inputs: AccelInputs::BottomLevel(&g),
        flags: ACCEL_FLAG_PREFER_FAST_TRACE,
        source: 0,
        scratch: 0x20000,
        compacted_size: None,
    };
    match NativeDescs::new().build_desc(&build) {
        Err(Error::Unsupported { shape, .. }) => assert_eq!(shape, "acceleration-decode-pending"),
        other => panic!("expected the pending refusal, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn a_prebuild_shape_names_the_sources_and_sizes_like_the_decoded_build() {
    let pending = AccelDecode {
        positions: None,
        indices: Some(AccelPacked { buffer: 0x2000, flip: false }),
    };
    let mut g = [geometry(3, 1, pending)];
    super::prebuild_shape(&mut g).expect("a checked shape");
    let AccelGeometry::Triangles(t) = &g[0] else { panic!("triangles") };
    assert_eq!(t.decode, AccelDecode::default());
    assert_eq!(t.index.map(|i| i.buffer), Some(0x2000));
    let mut decoded = geometry(3, 1, AccelDecode::default());
    if let AccelGeometry::Triangles(d) = &mut decoded {
        d.index = d.index.map(|i| AccelIndex { buffer: 0x2000, ..i });
    }
    assert_eq!(g[0], decoded);
    let mut bad = [geometry(3, 1, AccelDecode { positions: None, indices: Some(AccelPacked { buffer: 2, flip: false }) })];
    match super::prebuild_shape(&mut bad) {
        Err(Error::Unsupported { shape, .. }) => assert_eq!(shape, "acceleration-decode-align"),
        other => panic!("expected the align refusal, got {other:?}"),
    }
}
