//! Cost of the work slots (indirect mesh and compute executes, dispatches,
//! enhanced barriers) through the console table, beside the same host calls
//! issued straight: the difference is this layer's own cost per call. The
//! binds are in `tests_bench_binds`, the descriptor paths in
//! `descriptor::tests_bench_hot`.
//!
//! On WARP only: nothing is executed, the calls are only recorded. Ignored by
//! default (it prints timings); run it alone, in release:
//! `cargo test --release -p enginehook-d3d12 --lib tests_bench_work -- --ignored --nocapture --test-threads=1`.

use super::indirect_mesh::{note_signature, with_host_records};
use super::tests::{as_this, drop_proven, live_list};
use super::*;
use crate::descriptor::tests_bench_stub::silence;
use crate::resource::buffer::committed_buffer;
use std::time::Instant;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

const CALLS: usize = 10_000;
const ROUNDS: usize = 25;

/// Best and median ns per call of the console path and of the host's, the
/// two measured in turn so a busy machine disturbs both.
fn pair(
    device: &ID3D12Device,
    name: &str,
    console: impl Fn(This, usize),
    host: impl Fn(&ID3D12GraphicsCommandList7, usize),
) {
    let round = |own: bool| {
        let (list, _allocator) = live_list(device);
        let this = as_this(list);
        // SAFETY: the live list just made.
        let native = unsafe { &*list }.barriers.clone().expect("enhanced barriers on WARP");
        // WARP's barrier takes microseconds: a silent one leaves our checks.
        silence(&native, &[std::mem::offset_of!(ID3D12GraphicsCommandList7_Vtbl, Barrier)]);
        let start = Instant::now();
        for i in 0..CALLS {
            if own { console(this, i) } else { host(&native, i) }
        }
        let ns = start.elapsed().as_nanos() as f64 / CALLS as f64;
        // SAFETY: as above.
        assert!(!unsafe { &*list }.faulted());
        drop(native);
        drop_proven(list);
        ns
    };
    let mut times = [Vec::new(), Vec::new()];
    for _ in 0..ROUNDS {
        times[0].push(round(true));
        times[1].push(round(false));
    }
    for side in &mut times {
        side.sort_by(f64::total_cmp);
    }
    let own = |at: usize| times[0][at] - times[1][at];
    println!(
        "{name:<44} console {:>7.1} host {:>7.1} own {:>6.1} (median own {:>6.1})",
        times[0][0],
        times[1][0],
        own(0),
        own(ROUNDS / 2)
    );
}

fn signature(device: &ID3D12Device, kind: D3D12_INDIRECT_ARGUMENT_TYPE) -> ID3D12CommandSignature {
    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: kind, ..Default::default() };
    let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
    let mut out = None;
    // SAFETY: a live device and a complete description.
    unsafe { device.CreateCommandSignature(&desc, None, &mut out) }.expect("a command signature");
    out.expect("a command signature")
}

fn texture(device: &ID3D12Device) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 64,
        Height: 64,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut out: Option<ID3D12Resource> = None;
    // SAFETY: a live device and a complete description.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut out) }
        .expect("a texture");
    out.expect("a texture")
}

fn raw<T: Interface>(object: &T) -> This {
    object.as_raw().cast_const().cast()
}

#[test]
#[ignore = "prints timings; run alone in release"]
fn work_slot_cost_per_call() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let mesh = signature(&device, D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH);
    let compute = signature(&device, D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH);
    note_signature(mesh.as_raw() as usize, true).unwrap();
    let arguments = committed_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_COMMON,
        1 << 20,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    )
    .unwrap();
    let at = |i: usize| (i % 4096) as u64 * 32;
    pair(
        &device,
        "mesh ExecuteIndirect (host records)",
        |this, i| with_host_records(|| super::work::execute_indirect(this, raw(&mesh), 1, raw(&arguments), at(i), std::ptr::null(), 0)),
        // SAFETY: an open list and live objects.
        |list, i| unsafe { list.ExecuteIndirect(&mesh, 1, &arguments, at(i), None, 0) },
    );
    pair(
        &device,
        "compute ExecuteIndirect",
        |this, i| super::work::execute_indirect(this, raw(&compute), 1, raw(&arguments), at(i), std::ptr::null(), 0),
        // SAFETY: as above.
        |list, i| unsafe { list.ExecuteIndirect(&compute, 1, &arguments, at(i), None, 0) },
    );
    pair(
        &device,
        "Dispatch",
        |this, i| {
            super::work::dispatch(this, 1 + (i as u32 & 7), 1, 1);
        },
        // SAFETY: as above.
        |list, i| unsafe { list.Dispatch(1 + (i as u32 & 7), 1, 1) },
    );
    pair(
        &device,
        "DrawInstanced",
        |this, i| super::dispatch::draw_instanced(this, 3, 1, i as u32 & 7, 0),
        // SAFETY: as above.
        |list, i| unsafe { list.DrawInstanced(3, 1, i as u32 & 7, 0) },
    );
    // The title's median call: about 2 buffer and 2 texture records.
    let texture = texture(&device);
    let buffers = [ConsoleBuffer { sync: [0x20, 0x20], access: [0x10, 0x80], resource: arguments.as_raw(), offset: 0, size: u64::MAX }; 2];
    let moved = |layout| ConsoleTexture {
        sync: [0x20, 0x20],
        access: [0x10, 0x80],
        layout,
        resource: texture.as_raw(),
        range: [0, 1, 0, 1, 0, 1],
        flags: 0,
    };
    // UNORDERED_ACCESS (2) to SHADER_RESOURCE (6) and back.
    let mut back = moved([6, 2]);
    back.access = [0x80, 0x10];
    let textures = [moved([2, 6]), back];
    let groups = [
        ConsoleGroup { kind: 2, count: 2, barriers: buffers.as_ptr().cast() },
        ConsoleGroup { kind: 1, count: 2, barriers: textures.as_ptr().cast() },
    ];
    pair(
        &device,
        "Barrier (2 buffers, 2 textures)",
        |this, _| assert_eq!(super::barrier_groups::barrier_groups(this, 2, groups.as_ptr()), S_OK),
        |list, _| super::barrier_groups::emit(list, &groups),
    );
}
