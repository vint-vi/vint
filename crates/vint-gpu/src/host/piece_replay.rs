//! Exercise the actual shared-geometry queue handoff on a reserved buffer.
//! Use a fresh process with both graphics byte limits zero for each arm.

use super::{CopyClass, CopyUp, Pool, copy_route, host, name};
use crate::queues::GRAPHICS;
use crate::sparse::{Class, Sparse};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

const LEN: u64 = 4096;

/// The graphics queue can write into the same container from a shader.
/// Bind a root UAV and use exactly the first mapped 4 KiB.
fn shader_write(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    target: &ID3D12Resource,
) -> (ID3D12RootSignature, ID3D12PipelineState) {
    use std::mem::ManuallyDrop;
    let code = super::compile(
        "RWStructuredBuffer<uint> dst : register(u0);
         [numthreads(64,1,1)] void main(uint3 tid : SV_DispatchThreadID) {
             dst[tid.x] = 0x01010101u;
         }",
        s!("main"),
        s!("cs_5_1"),
    )
    .unwrap();
    let root = super::root_signature_from_params(
        device,
        &[super::root_param_descriptor(
            D3D12_ROOT_PARAMETER_TYPE_UAV,
            0,
        )],
    )
    .unwrap();
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root)),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    // SAFETY: descriptor borrows live shader bytes during pipeline creation.
    let state = unsafe { device.CreateComputePipelineState(&desc) };
    let root = ManuallyDrop::into_inner(desc.pRootSignature).unwrap();
    let state: ID3D12PipelineState = state.unwrap();
    // SAFETY: a direct list and a buffer in COMMON, promoted to UAV and
    // decayed at the end of ExecuteCommandLists. Every dword is mapped.
    unsafe {
        list.SetComputeRootSignature(&root);
        list.SetPipelineState(&state);
        list.SetComputeRootUnorderedAccessView(0, target.GetGPUVirtualAddress());
        list.Dispatch((LEN / 4 / 64) as u32, 1, 1);
    }
    (root, state)
}

// Never leave our graphics queue blocked on a failed assertion.
struct Hold(ID3D12Fence);

impl Drop for Hold {
    fn drop(&mut self) {
        // SAFETY: only this test thread signals this private gate.
        let _ = unsafe { self.0.Signal(1) };
    }
}

#[test]
#[ignore = "requires D3D12 tiled resources tier 2, debug layer and an idle adapter"]
fn shared_piece_queue_replay() {
    replay(false);
}

#[test]
#[ignore = "requires D3D12 tiled resources tier 2, debug layer and an idle adapter"]
fn shared_piece_uav_replay() {
    replay(true);
}

fn replay(shader: bool) {
    const CHUNK: u64 = 4 << 20;
    assert!(!super::copy_on_graphics() && !copy_route::policy().enabled());
    assert!(std::env::var_os("VINT_PIECES_COPY_UNORDERED").is_none());
    assert!(std::env::var_os("VINT_PIECES_COPY_CPU_WAIT").is_none());
    let direct = copy_route::shared_graphics();
    let h = host().expect("D3D12 device");
    assert!(h.messages.is_some(), "set VINT_D3D12_DEBUG=1");
    let mut submitted = h.submitted.lock().unwrap();
    // Use real submission numbers. sparse::send can unmap buffers left
    // behind by a prior replay, and retire() must retain those buffers
    // and their heaps until the graphics queue has passed the unmap.
    let previous = super::FINISHED.load(Ordering::Acquire);
    assert_eq!(super::STARTED.load(Ordering::Acquire), previous);
    let first_send = super::STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    let shared = Sparse::new(
        crate::pieces::LARGE,
        CHUNK,
        D3D12_RESOURCE_STATE_COMMON,
        Class::Geometry,
    )
    .expect("reserved geometry");
    let target = shared.resource();
    name(target, || "shared geometry queue replay".into());
    let _span = shared.span(0, LEN).unwrap();
    crate::sparse::send(h);
    let (upload, ptr) = h.upload_buffer(Pool::Diagnostics, 3 * LEN).unwrap();
    let back = h.read_back_buffer(Pool::ReadBack, LEN).unwrap();
    let other = h.uav_buffer(Pool::Diagnostics, LEN).unwrap();
    let make_fence = || -> ID3D12Fence {
        // SAFETY: private fence on our device.
        unsafe { h.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap()
    };
    let done = make_fence();
    let hold = Hold(make_fence());
    let (first, seed) = h.small_list().unwrap();
    let _pipeline = shader.then(|| shader_write(&h.device, &seed, target));
    // SAFETY: three disjoint, mapped source slices, a mapped tile and a
    // private gate. No CPU wait occurs until after dropping the gate.
    unsafe {
        for i in 0..3 {
            ptr.add(i * LEN as usize)
                .write_bytes(1 + i as u8, LEN as usize);
        }
        if !shader {
            seed.CopyBufferRegion(target, 0, &upload, 0, LEN);
        }
        seed.Close().unwrap();
        h.queues[GRAPHICS].Wait(&hold.0, 1).unwrap();
    }
    first.closed();
    h.run_own(&seed, &done, 1).unwrap();
    let start = h.copy_sent.load(Ordering::Acquire);
    let piece = |offset, at, len| CopyUp {
        class: CopyClass::Pieces,
        to: target.clone(),
        from: upload.clone(),
        offset,
        at,
        len,
        requested: len,
    };
    // In the copy case leave unrelated work unsignalled. In the shader
    // case the first SDMA request is for the shared resource itself.
    if !shader {
        h.copy_send(
            first_send,
            &[CopyUp {
                class: CopyClass::Taken,
                to: other.clone(),
                ..piece(0, 0, LEN)
            }],
        );
    }
    h.send_piece_batch(
        first_send,
        crate::pieces::UploadBatch {
            shared: true,
            copies: vec![piece(LEN, 256, 1024), piece(2 * LEN, 768, 1024)],
        },
    );
    assert_eq!(
        h.copy_sent.load(Ordering::Acquire),
        start + u64::from(direct && !shader)
    );
    h.behind_copies(GRAPHICS);
    h.sends_signal(&mut submitted, true);
    // A second mapping on graphics precedes another upload into the same
    // reserved resource. Only the SDMA route needs another copy signal.
    let last_send = super::STARTED.fetch_add(1, Ordering::AcqRel) + 1;
    let _more = shared.span(CHUNK, LEN).unwrap();
    h.send_piece_batch(
        last_send,
        crate::pieces::UploadBatch {
            shared: true,
            copies: vec![piece(LEN, 2048, 512)],
        },
    );
    h.behind_copies(GRAPHICS);
    h.sends_signal(&mut submitted, true);
    assert_eq!(
        h.copy_sent.load(Ordering::Acquire),
        start + if direct { u64::from(!shader) } else { 2 }
    );
    let (last, snapshot) = h.small_list().unwrap();
    // SAFETY: the readback is sized for exactly this mapped source slice.
    unsafe {
        snapshot.CopyBufferRegion(&back, 0, target, 0, LEN);
        snapshot.Close().unwrap();
    }
    last.closed();
    h.run_own(&snapshot, &done, 2).unwrap();
    // The first SDMA operation waits for our graphics writer. Observe
    // that dependency while graphics is stalled, before releasing it.
    std::thread::sleep(Duration::from_millis(5));
    // SAFETY: completion queries on our live fences.
    assert_eq!(unsafe { h.copy_fence.GetCompletedValue() }, start);
    assert_eq!(unsafe { done.GetCompletedValue() }, 0);
    drop(hold);
    let deadline = Instant::now() + Duration::from_secs(10);
    // SAFETY: the fence and all resources are retained by this test.
    loop {
        let completed = unsafe { done.GetCompletedValue() };
        assert_ne!(completed, u64::MAX, "device removed");
        if completed == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "geometry replay timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
    super::FINISHED.store(last_send, Ordering::Release);
    super::bury(last_send);
    let mut mapped = std::ptr::null_mut();
    let mut expected = [1u8; LEN as usize];
    expected[256..768].fill(2);
    expected[768..1792].fill(3);
    expected[2048..2560].fill(2);
    // SAFETY: the final signal covers the readback. No CPU writes.
    let mismatch = unsafe {
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let actual = std::slice::from_raw_parts(mapped.cast::<u8>(), expected.len());
        let at = actual.iter().zip(expected).position(|(&a, b)| a != b);
        back.Unmap(0, Some(&D3D12_RANGE::default()));
        at
    };
    assert_eq!(mismatch, None, "first mismatched geometry byte");
    println!("shared graphics={direct}, shader={shader}, verified {LEN} bytes and queue order");
    if let Some(error) = h.log_messages() {
        panic!("D3D12 geometry queue replay failed: {error}");
    }
}
