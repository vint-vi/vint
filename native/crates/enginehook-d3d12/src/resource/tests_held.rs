//! Uploads that meet a load still on its way, on the software adapter with a
//! disk the test proves.

use std::time::{Duration, Instant};

use enginehook_contract::plan::LoadLane;
use enginehook_contract::proof::Proof;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
    ID3D12Device, ID3D12Device5, ID3D12Fence, ID3D12Resource,
};
use windows::core::Interface;

use super::buffer::committed_buffer;
use super::loads::tests::{disk, fence};
use super::proven::ProofReader;
use super::tests::{bound_uploader, ring_test_device, wait_fence};
use super::upload::{Class, DEVICE_LOST, Engine, Region, Uploader};

const SIZE: u64 = 4096;

struct Rig {
    up: Uploader,
    disk: ID3D12Fence,
    device: ID3D12Device,
}

impl Rig {
    fn new() -> Self {
        Self::on(ring_test_device())
    }

    fn on(device: ID3D12Device) -> Self {
        let (up, proof) = (bound_uploader(&device), fence(&device));
        disk(&up, &proof);
        Rig { up, disk: proof, device }
    }

    fn buffer(&self) -> ID3D12Resource {
        committed_buffer(&self.device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, SIZE, D3D12_RESOURCE_FLAG_NONE).unwrap()
    }

    fn readback(&self) -> ID3D12Resource {
        committed_buffer(&self.device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, SIZE, D3D12_RESOURCE_FLAG_NONE).unwrap()
    }

    /// A load of `value` into the first half of `into`.
    fn load(&self, value: u64, into: &ID3D12Resource) {
        self.up.timeline().loading(LoadLane::Buffers, value, into, Region::bytes(0, SIZE / 2));
    }

    /// Fills `region` of `into` with `byte` from staging memory.
    fn fill(&self, into: &ID3D12Resource, offset: u64, len: u64, byte: u8, class: Class) -> u64 {
        let mut lease = self.up.lease_for(into, Region::bytes(offset, len), class).on(Engine::Copy);
        let mut stage = lease.alloc(len, 16).unwrap();
        stage.bytes_mut().fill(byte);
        self.up
            .record(lease, |list| {
                // SAFETY: the slice returns with the copy's value; the buffer
                // outlives the test's waits.
                unsafe { list.raw().CopyBufferRegion(into, offset, stage.resource(), stage.offset(), len) };
                Ok(None)
            })
            .unwrap()
    }

    /// All of `from` into a buffer the CPU reads.
    fn read(&self, from: &ID3D12Resource, into: &ID3D12Resource) -> u64 {
        let lease = self.up.lease_for(from, Region::WHOLE, Class::Streamed).reads().orders(into, Region::WHOLE).on(Engine::Copy);
        self.up
            .record(lease, |list| {
                // SAFETY: both outlive the test's waits.
                unsafe { list.raw().CopyBufferRegion(into, 0, from, 0, SIZE) };
                Ok(None)
            })
            .unwrap()
    }

    fn lands(&self, value: u64) {
        // SAFETY: a live fence; the CPU proves the load.
        unsafe { self.disk.Signal(value) }.unwrap();
    }

    fn lands_after(&self, value: u64, ms: u64) -> std::thread::JoinHandle<()> {
        let disk = self.disk.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            // SAFETY: a live fence.
            unsafe { disk.Signal(value) }.unwrap();
        })
    }
}

fn bytes(readback: &ID3D12Resource) -> Vec<u8> {
    let mut mapped = std::ptr::null_mut();
    // SAFETY: a readback buffer of SIZE bytes no list writes any more.
    unsafe {
        readback.Map(0, None, Some(&mut mapped)).unwrap();
        let bytes = std::slice::from_raw_parts(mapped.cast::<u8>(), SIZE as usize).to_vec();
        readback.Unmap(0, None);
        bytes
    }
}

/// Nothing on a queue stands behind the disk: the engine's wait, a copy of
/// another resource and one of a part that is there already all pass.
#[test]
fn the_engines_wait_and_unrelated_copies_pass_a_load_on_its_way() {
    let rig = Rig::new();
    let (loading, other) = (rig.buffer(), rig.buffer());
    rig.load(1, &loading);
    let there = rig.fill(&loading, SIZE / 2, SIZE / 2, 1, Class::Visible);
    let unrelated = rig.fill(&other, 0, SIZE, 2, Class::Visible);
    let engine = rig.up.timeline().visible().unwrap().copy;
    assert!(engine >= there.max(unrelated));
    wait_fence(&rig.up, engine);
    assert!(rig.up.reached(engine), "no held record, no bound");
    let held = rig.fill(&loading, 0, 16, 3, Class::Streamed);
    let after = rig.fill(&other, 0, SIZE, 4, Class::Visible);
    let engine = rig.up.timeline().visible().unwrap().copy;
    assert!(after > held && engine == after);
    wait_fence(&rig.up, engine);
    assert!(rig.up.executed(after) >= after && !rig.up.reached(held), "the clock of the proofs stands below the held one");
    rig.lands(1);
    rig.up.wait_copy(held, 5_000).unwrap();
}

/// The bytes a held copy moves are the ones staged for it, though the ring was
/// used by others since, and the record order of its resource is kept.
#[test]
fn a_held_copy_runs_after_the_load_in_order_with_its_bytes() {
    let rig = Rig::new();
    let (loading, out) = (rig.buffer(), rig.readback());
    rig.fill(&loading, 0, SIZE, 1, Class::Visible);
    rig.load(1, &loading);
    rig.fill(&loading, 1024, 2048, 7, Class::Streamed);
    // Meets no load, but follows a held copy of the same bytes.
    rig.fill(&loading, 2048, 2048, 9, Class::Streamed);
    let read = rig.read(&loading, &out);
    let other = rig.buffer();
    for turn in 0..64 {
        let value = rig.fill(&other, 0, SIZE, turn, Class::Visible);
        rig.up.flush().unwrap();
        rig.up.wait_executed(value, 5_000).unwrap();
    }
    let proofs = ProofReader { uploader: &rig.up, storage: None };
    // A batch's proof keeps the newest copy value only: one recorded after the
    // held ones, which ran, must not stand for them.
    let batch = Proof::copy(read).and(Proof::copy(rig.fill(&other, 0, 16, 0, Class::Streamed)));
    rig.up.flush().unwrap();
    wait_fence(&rig.up, batch.copy);
    assert_eq!(proofs.reached(&batch), Ok(false), "held copies of the batch have not run");
    rig.lands(1);
    let start = Instant::now();
    while !proofs.reached(&batch).unwrap() {
        assert!(start.elapsed() < Duration::from_secs(5), "the poll itself sends them");
        std::thread::yield_now();
    }
    let got = bytes(&out);
    let want: Vec<u8> = (0..SIZE).map(|i| match i { 0..1024 => 1, 1024..2048 => 7, _ => 9 }).collect();
    assert!(got == want, "every copy in record order with its own bytes");
}

/// A thread that wants the bytes of one copy waits for that copy: a load of
/// somebody else, on its way for as long as it likes, is not in its way, and
/// the load of its own source is.
#[test]
fn a_reader_waits_for_its_own_copy_and_no_other_load() {
    let rig = Rig::new();
    let (loading, there, out) = (rig.buffer(), rig.buffer(), rig.readback());
    rig.fill(&there, 0, SIZE, 6, Class::Streamed);
    rig.load(1, &loading);
    let held = rig.fill(&loading, 0, 64, 5, Class::Streamed);
    let read = rig.read(&there, &out);
    rig.up.wait_executed(read, 5_000).unwrap();
    assert!(rig.up.has_run(read) && !rig.up.reached(read), "the clock of the proofs stands below the held copy");
    assert!(bytes(&out).iter().all(|&b| b == 6));
    assert!(!rig.up.has_run(held), "its value is behind the fence, the copy is not");
    let own = rig.read(&loading, &out);
    assert!(!rig.up.has_run(own));
    let start = Instant::now();
    let lands = rig.lands_after(1, 200);
    rig.up.wait_executed(own, 5_000).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(150) && rig.up.has_run(own) && rig.up.has_run(held));
    lands.join().unwrap();
}

/// An engine list may read the held copy: its submission waits for the disk on
/// the CPU, and the value it then GPU-waits is the one the copy runs at.
#[test]
fn a_held_visible_copy_lands_before_the_engines_lists() {
    let rig = Rig::new();
    let loading = rig.buffer();
    rig.load(1, &loading);
    let held = rig.fill(&loading, 0, 64, 5, Class::Visible);
    let start = Instant::now();
    let lands = rig.lands_after(1, 200);
    let engine = rig.up.timeline().visible().unwrap().copy;
    assert!(start.elapsed() >= Duration::from_millis(150), "{:?}", start.elapsed());
    lands.join().unwrap();
    assert!(engine > held, "sent above the value it was given");
    wait_fence(&rig.up, engine);
    assert!(rig.up.reached(held));
    assert_eq!(rig.up.timeline().visible().map(|v| v.copy), Ok(engine), "nothing new to wait for");
}

/// A disk that takes ten times the GPU's bound is not a stalled GPU.
#[test]
fn a_slow_disk_is_not_a_stalled_gpu() {
    const GPU_BOUND_MS: u32 = 40;
    let rig = Rig::on(crate::texture::gpu_detile::tests::warp_device());
    let loading = rig.buffer();
    rig.load(1, &loading);
    let held = rig.fill(&loading, 0, 64, 5, Class::Streamed);
    let lands = rig.lands_after(1, u64::from(GPU_BOUND_MS) * 10);
    rig.up.wait_executed(held, GPU_BOUND_MS).unwrap();
    assert!(rig.up.reached(held));
    lands.join().unwrap();
}

#[test]
fn a_device_removed_while_the_disk_is_waited_is_device_lost() {
    // A device of the test's own: the shared one stays alive.
    let rig = Rig::on(crate::texture::gpu_detile::tests::create_warp_device());
    let loading = rig.buffer();
    rig.load(1, &loading);
    let held = rig.fill(&loading, 0, 64, 5, Class::Visible);
    let device = rig.device.clone();
    let removal = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        // SAFETY: a live device.
        unsafe { device.cast::<ID3D12Device5>().unwrap().RemoveDevice() };
    });
    assert_eq!(rig.up.wait_copy(held, 1_000), Err(DEVICE_LOST));
    assert_eq!(rig.up.timeline().visible(), Err(DEVICE_LOST));
    removal.join().unwrap();
}

/// Loads, copies that meet them and copies that do not, from several threads,
/// while the disk lands late and an engine queue asks: every copy runs, and no
/// value answers before its copy.
#[test]
fn records_from_many_threads_behind_a_moving_disk_all_run() {
    let rig = Rig::new();
    let buffers: Vec<ID3D12Resource> = (0..4).map(|_| rig.buffer()).collect();
    let next = std::sync::atomic::AtomicU64::new(0);
    let done = std::sync::atomic::AtomicBool::new(false);
    let (rig, buffers, next, done) = (&rig, &buffers, &next, &done);
    use std::sync::atomic::Ordering::SeqCst;
    let last = std::sync::Mutex::new(0u64);
    std::thread::scope(|scope| {
        let recorders: Vec<_> = (0..3u8)
            .map(|thread| {
                let last = &last;
                scope.spawn(move || {
                    for turn in 0..150usize {
                        let buffer = &buffers[(turn + usize::from(thread)) % buffers.len()];
                        if turn % 5 == 0 {
                            rig.load(next.fetch_add(1, SeqCst) + 1, buffer);
                        }
                        let class = if turn % 7 == 0 { Class::Visible } else { Class::Streamed };
                        let value = rig.fill(buffer, 0, 64, thread, class);
                        assert!(!rig.up.reached(value) || !rig.up.timeline().holds(value));
                        let mut last = last.lock().unwrap();
                        *last = (*last).max(value);
                    }
                })
            })
            .collect();
        scope.spawn(move || {
            while !done.load(SeqCst) {
                std::thread::sleep(Duration::from_millis(1));
                rig.lands(next.load(SeqCst));
            }
            rig.lands(next.load(SeqCst));
        });
        scope.spawn(move || {
            while !done.load(SeqCst) {
                let target = rig.up.timeline().visible().unwrap().copy;
                assert!(rig.up.signalled() >= target);
            }
        });
        let ended: Vec<_> = recorders.into_iter().map(|r| r.join()).collect();
        done.store(true, SeqCst);
        assert!(ended.iter().all(Result::is_ok));
    });
    let last = last.into_inner().unwrap();
    rig.up.wait_copy(last, 5_000).unwrap();
    assert!(rig.up.reached(last));
    assert!(rig.up.timeline().visible().is_ok());
}
