//! Dispatches of more than 65,535 groups in x:
//! every thread of every group runs
//! once, with the group and thread ids of the one-dimensional dispatch.
//!
//! D3D12 names 65,535 as the most a dispatch may ask for, so what a larger count does is the
//! driver's own. The WARP test shows that the shipped runtime hands a direct count on
//! unchanged; WARP itself cuts an indirect one to 65,535 groups. What the card does with
//! either is `the_card_runs_every_group_of_a_wide_dispatch`, ignored by default: by hand,
//! with no game running,
//! `cargo test -p enginehook-d3d12 --lib the_card_runs_every_group -- --ignored --nocapture`.

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use super::refusal::{MAX_GROUPS_PER_DIMENSION, MAX_WIDE_GROUPS};
use crate::resource::buffer::committed_buffer;

#[path = "../../../build_replacements.rs"]
#[allow(dead_code)]
mod table;

/// Groups past the last one whose record must stay zero.
const GUARD: u32 = 1024;
/// The longest wait for one submission.
const WAIT_MS: u32 = 20_000;

/// Per group: how many threads ran, which ones (two words, each thread flips
/// its own bit), and the group id's upper half with a bit for a thread id
/// that does not follow from the group's. The masks and the comparison are
/// what a compiler that believes in 65,535 groups would fold.
const SOURCE: &str = "
RWByteAddressBuffer seen : register(u0);
[numthreads(64, 1, 1)]
void main(uint3 g : SV_GroupID, uint3 t : SV_DispatchThreadID, uint i : SV_GroupIndex) {
    uint at = g.x * 16, ignored;
    seen.InterlockedAdd(at, 1, ignored);
    seen.InterlockedXor(at + 4 + 4 * (i >> 5), 1u << (i & 31), ignored);
    bool wrong = t.x != g.x * 64 + i || (t.x >> 6) != (g.x & 0xFFFFFF) || g.y != 0 || g.z != 0;
    uint high = g.x > 0xFFFF ? g.x >> 16 : 0;
    seen.InterlockedMax(at + 12, high | (wrong ? 0x80000000u : 0), ignored);
}";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum How {
    Direct,
    Indirect,
}

struct Rig {
    device: ID3D12Device,
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    signature: ID3D12CommandSignature,
}

impl Rig {
    fn on(device: ID3D12Device) -> Self {
        let dxc = table::find_dxc().expect("the pinned dxc (docs/building.md)");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wide.hlsl");
        std::fs::write(&path, SOURCE).unwrap();
        // The compute stage's code in the table.
        let code = table::compile(&dxc, &path, 8, &dir.path().join("wide.dxil")).unwrap();
        let parameter = D3D12_ROOT_PARAMETER { ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV, ..Default::default() };
        let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 1, pParameters: &parameter, ..Default::default() };
        let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
        let command = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
        // SAFETY: plain creation calls on a live device with complete
        // descriptions, whose pointers outlive each call.
        unsafe {
            let mut blob: Option<ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).unwrap();
            let blob = blob.unwrap();
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).unwrap();
            let pipeline = device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
                .unwrap();
            let mut signature: Option<ID3D12CommandSignature> = None;
            device.CreateCommandSignature(&command, None, &mut signature).unwrap();
            Rig { signature: signature.unwrap(), root, pipeline, device }
        }
    }

    /// The four words of every group of a dispatch of `x` groups, and of the
    /// [`GUARD`] groups after them.
    fn run(&self, x: u32, how: How, kind: D3D12_COMMAND_LIST_TYPE) -> Vec<[u32; 4]> {
        let count = (x + GUARD) as usize;
        let bytes = count as u64 * 16;
        let buffer = |heap, state, bytes, flags| committed_buffer(&self.device, heap, state, bytes, flags).unwrap();
        let none = D3D12_RESOURCE_FLAG_NONE;
        let seen = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, bytes, none);
        let arguments = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 256, none);
        let zeros = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, bytes, none);
        let transition = |before, after| D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    // SAFETY: a borrowed pointer, never released.
                    pResource: unsafe { std::mem::transmute_copy(&seen) },
                    Subresource: 0,
                    StateBefore: before,
                    StateAfter: after,
                }),
            },
        };
        // SAFETY: live objects of one device; every range lies inside its
        // buffer; the submission is waited for before the read.
        unsafe {
            let mut at = std::ptr::null_mut();
            arguments.Map(0, None, Some(&mut at)).unwrap();
            at.cast::<[u32; 3]>().write([x, 1, 1]);
            arguments.Unmap(0, None);
            zeros.Map(0, None, Some(&mut at)).unwrap();
            std::ptr::write_bytes(at.cast::<u8>(), 0, bytes as usize);
            zeros.Unmap(0, None);
            let queue: ID3D12CommandQueue =
                self.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }).unwrap();
            let allocator: ID3D12CommandAllocator = self.device.CreateCommandAllocator(kind).unwrap();
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, kind, &allocator, &self.pipeline).unwrap();
            list.CopyResource(&seen, &zeros);
            list.ResourceBarrier(&[transition(D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            list.SetComputeRootSignature(&self.root);
            list.SetComputeRootUnorderedAccessView(0, seen.GetGPUVirtualAddress());
            match how {
                How::Direct => list.Dispatch(x, 1, 1),
                How::Indirect => list.ExecuteIndirect(&self.signature, 1, &arguments, 0, None, 0),
            }
            list.ResourceBarrier(&[transition(D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyResource(&back, &seen);
            list.Close().unwrap();
            let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let done = CreateEventW(None, false, false, None).unwrap();
            fence.SetEventOnCompletion(1, done).unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
            queue.Signal(&fence, 1).unwrap();
            let waited = WaitForSingleObject(done, WAIT_MS);
            assert_eq!(waited.0, 0, "{x} groups {how:?} did not end in {WAIT_MS} ms: {:?}", self.device.GetDeviceRemovedReason());
            self.device.GetDeviceRemovedReason().expect("a live device");
            back.Map(0, None, Some(&mut at)).unwrap();
            let words = std::slice::from_raw_parts(at.cast::<[u32; 4]>(), count).to_vec();
            back.Unmap(0, None);
            words
        }
    }

    /// Every group below `x` ran its 64 threads once under its own ids, and
    /// none past it ran.
    fn check(&self, x: u32, how: How, kind: D3D12_COMMAND_LIST_TYPE) -> Result<(), String> {
        for (g, &words) in self.run(x, how, kind).iter().enumerate() {
            let g = g as u32;
            let expected = if g < x { [64, u32::MAX, u32::MAX, g >> 16] } else { [0; 4] };
            if words != expected {
                return Err(format!("x={x} {how:?} queue={}: group {g} left {words:x?}, not {expected:x?}", kind.0));
            }
        }
        Ok(())
    }

    fn check_all(&self, direct: &[u32], indirect: &[u32]) -> Vec<String> {
        let mut wrong = Vec::new();
        for kind in [D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_LIST_TYPE_COMPUTE] {
            for (how, counts) in [(How::Direct, direct), (How::Indirect, indirect)] {
                for &x in counts {
                    let answer = self.check(x, how, kind);
                    println!("queue={} {how:?} x={x}: {}", kind.0, if answer.is_ok() { "every thread once" } else { "WRONG" });
                    wrong.extend(answer.err());
                }
            }
        }
        wrong
    }
}

#[test]
fn the_shipped_runtime_hands_a_wide_dispatch_to_the_driver() {
    let rig = Rig::on(crate::texture::gpu_detile::tests::warp_device());
    let (limit, over) = (MAX_GROUPS_PER_DIMENSION, MAX_GROUPS_PER_DIMENSION + 1);
    let wrong = rig.check_all(&[1, limit, over, 230_400, MAX_WIDE_GROUPS], &[1, limit]);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

enginehook_contract::test_card::card_test! {
because "the question is what this card and driver do with a wide count";
/// The proof the wide slot rests on, for each card and driver that is to be
/// trusted with it: the render sizes' counts and the largest accepted one.
fn the_card_runs_every_group_of_a_wide_dispatch() {
    let rig = Rig::on(enginehook_contract::test_card::card().shipped(env!("AGILITY_TEST_DIR")).device());
    // One per 64 pixels at 1440p, 4K, 5K and 8K, and the bounds.
    let counts =
        [57_600, MAX_GROUPS_PER_DIMENSION, MAX_GROUPS_PER_DIMENSION + 1, 115_200, 129_600, 230_400, 518_400, MAX_WIDE_GROUPS];
    let wrong = rig.check_all(&counts, &counts);
    assert!(wrong.is_empty(), "{wrong:#?}");
}
}
