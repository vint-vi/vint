//! The two upload routes: how a submit groups its lists, and on the software
//! adapter which route waits for which.

use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Resource};

use super::*;
use crate::resource::tests::{bound_uploader, ring_test_device};
use crate::resource::upload::{Class, Region, Uploader};
use crate::test_gpu_release::GpuWaitRelease;

/// An uploader one of whose routes stands still until `gate` reaches 1.
struct Held {
    // Released before the uploader goes.
    _release: GpuWaitRelease,
    up: Uploader,
    gate: ID3D12Fence,
    device: ID3D12Device,
}

impl Held {
    fn new(engine: Engine) -> Self {
        Self::on(ring_test_device(), engine)
    }

    fn on(device: ID3D12Device, engine: Engine) -> Self {
        let up = bound_uploader(&device);
        // SAFETY: a plain fence create on a live device.
        let gate: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        let _release = GpuWaitRelease::new(&device).wait(&gate, 1).queue(up.timeline().queue_for_test(engine));
        up.timeline().hold_for_test(engine, &gate, 1);
        Self { _release, up, gate, device }
    }

    fn buffer(&self) -> ID3D12Resource {
        use windows::Win32::Graphics::Direct3D12::{D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON};
        crate::resource::buffer::committed_buffer(&self.device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, 256, D3D12_RESOURCE_FLAG_NONE).unwrap()
    }

    /// An empty record on `engine` that names `resource`, sent at once.
    fn record(&self, engine: Engine, resource: &ID3D12Resource, reads: bool) -> u64 {
        let lease = self.up.lease_for(resource, Region::WHOLE, Class::Visible).on(engine);
        let value = self.up.record(if reads { lease.reads() } else { lease }, |_| Ok(None)).unwrap();
        self.up.flush().unwrap();
        value
    }

    /// Whether `value` runs while the held route stands still.
    fn runs(&self, value: u64) -> bool {
        let (fence, at) = self.up.proof_of(value);
        crate::fence::wait_raw(fence, at, at, 200).is_ok()
    }

    fn release(&self) {
        // SAFETY: a live fence, raised from the CPU.
        unsafe { self.gate.Signal(1) }.unwrap();
    }
}

/// The direct route stands behind the engine's own work: the copies of
/// everything else, their proofs and their staging must not.
#[test]
fn a_copy_passes_a_direct_upload_it_needs_nothing_of() {
    let held = Held::new(Engine::Direct);
    // Both live to the end: a resource is known by its address.
    let (one, other) = (held.buffer(), held.buffer());
    let direct = held.record(Engine::Direct, &one, false);
    let copy = held.record(Engine::Copy, &other, false);
    assert!(held.runs(copy) && !held.runs(direct));
    assert!(held.up.reached(copy) && !held.up.reached(direct));
    held.up.wait_copy(copy, 200).unwrap();
    assert!(held.up.timeline().queue_completed() < Engine::of(copy).1, "what both routes ran: the lanes keep their memory");
    held.release();
    held.up.wait_copy(direct, 5_000).unwrap();
    assert_eq!(held.up.timeline().queue_completed(), held.up.signalled(), "a route with nothing on its way holds nothing back");
}

#[test]
fn a_copy_runs_after_the_direct_upload_of_its_resource() {
    let held = Held::new(Engine::Direct);
    let buffer = held.buffer();
    let direct = held.record(Engine::Direct, &buffer, false);
    let copy = held.record(Engine::Copy, &buffer, false);
    assert!(!held.runs(copy));
    held.release();
    held.up.wait_copy(copy, 5_000).unwrap();
    assert!(held.up.reached(direct));
}

/// The direct route is on the engine's way: it waits for a copy only when it
/// reads or writes what that copy wrote.
#[test]
fn a_direct_upload_runs_after_the_copy_of_its_resource_alone() {
    let held = Held::new(Engine::Copy);
    let (written, read, apart) = (held.buffer(), held.buffer(), held.buffer());
    held.record(Engine::Copy, &written, false);
    held.record(Engine::Copy, &read, true);
    let other = held.record(Engine::Direct, &apart, false);
    let reader = held.record(Engine::Direct, &read, true);
    assert!(held.runs(other) && held.runs(reader), "two reads need no order");
    let after = held.record(Engine::Direct, &written, true);
    assert!(!held.runs(after));
    held.release();
    held.up.wait_copy(after, 5_000).unwrap();
}

/// A card that works on is waited for, however long the wanted copy takes; one
/// that stands still is not.
#[test]
fn a_wait_ends_when_the_route_stands_still_and_not_when_it_is_slow() {
    const STILL_MS: u32 = 500;
    let held = Held::new(Engine::Copy);
    let queue = held.up.timeline().queue_for_test(Engine::Copy);
    // Behind each step of the gate one more copy, so the fence moves by steps.
    let mut last = held.record(Engine::Copy, &held.buffer(), false);
    for step in 2..=6 {
        // SAFETY: a live queue and fence; the guard's drop is the last step.
        unsafe { queue.Wait(&held.gate, step) }.unwrap();
        last = held.record(Engine::Copy, &held.buffer(), false);
    }
    let _all = GpuWaitRelease::new(&held.device).wait(&held.gate, 6).queue(queue);
    assert_eq!(held.up.wait_executed(last, STILL_MS), Err(crate::resource::upload::STAGE_STALLED));
    let gate = held.gate.clone();
    let steps = std::thread::spawn(move || {
        for step in 1..=6 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            // SAFETY: a live fence, raised from the CPU.
            unsafe { gate.Signal(step) }.unwrap();
        }
    });
    held.up.wait_executed(last, STILL_MS).unwrap();
    steps.join().unwrap();
}

/// The long limit does not hold a lost device back.
#[test]
fn a_device_removed_under_a_wait_is_device_lost_at_once() {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
    // A device of the test's own: the shared one stays alive.
    let held = Held::on(crate::texture::gpu_detile::tests::create_warp_device(), Engine::Copy);
    let value = held.record(Engine::Copy, &held.buffer(), false);
    let device = held.device.clone();
    let removal = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        // SAFETY: a live device.
        unsafe { device.cast::<ID3D12Device5>().unwrap().RemoveDevice() };
    });
    let begun = std::time::Instant::now();
    assert_eq!(held.up.wait_executed(value, crate::fence::STALL_MS), Err(crate::resource::upload::DEVICE_LOST));
    assert!(begun.elapsed() < std::time::Duration::from_secs(10), "{:?}", begun.elapsed());
    removal.join().unwrap();
}

#[test]
fn a_submit_groups_its_lists_by_value_and_nothing_makes_no_group() {
    // Value 1 parked on lanes after a held record raised the open value to 3.
    let taken = [vec![(3, 9, "c3b", true), (1, 4, "c1", true), (3, 7, "c3a", false)], vec![(1, 2, "d1", false)]];
    let groups = by_value(taken);
    assert_eq!(groups.iter().map(|g| g.value).collect::<Vec<_>>(), [1, 3]);
    assert_eq!((groups[0].direct.as_slice(), groups[0].copy.as_slice()), (&["d1"][..], &["c1"][..]));
    assert_eq!(groups[1].copy, ["c3a", "c3b"], "ticket order inside a value");
    assert_eq!((groups[0].cuts.as_slice(), groups[1].cuts.as_slice()), (&[][..], &[1][..]), "a value's first list starts a call anyway");
    assert!(by_value([Vec::<(u64, u64, (), bool)>::new(), Vec::new()]).is_empty(), "no list, no signal");
}

#[test]
fn the_copy_lists_run_in_one_call_per_cut_and_none_is_left_out() {
    let of = |lists, cuts: &[usize]| calls(lists, cuts).collect::<Vec<_>>();
    assert_eq!(of(3, &[]), [0..3]);
    assert_eq!(of(5, &[2, 3]), [0..2, 2..3, 3..5]);
    assert!(of(0, &[]).is_empty(), "nothing to execute");
}
