//! The staging ring while a segment is being created, on the software device.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use super::*;
use crate::texture::gpu_detile::tests::warp_device;

const MIB: u64 = 1 << 20;
/// A wait that only a deadlock reaches.
const STUCK: Duration = Duration::from_secs(20);

fn never() -> u64 {
    0
}

#[test]
fn one_thread_creates_a_segment_while_another_stages() {
    let device = warp_device();
    let ring = SharedStaging::new(&device).unwrap();
    let mut held = ring.alloc(&device, 15 * MIB, 512, never).unwrap();
    held.bytes_mut()[0] = 7;
    let made = AtomicUsize::new(0);
    let (entered, creating) = mpsc::channel();
    let (go, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let slow = |order: Order| {
        made.fetch_add(1, Ordering::SeqCst);
        entered.send(order).unwrap();
        gate.lock().unwrap().recv_timeout(STUCK).expect("the other thread staged");
        Segment::create(&device, order.id, order.cap)
    };
    std::thread::scope(|scope| {
        let grower = scope.spawn(|| ring.alloc_by(slow, 4 * MIB, 512, never).unwrap());
        let order = creating.recv_timeout(STUCK).unwrap();
        assert_eq!((order.role, order.cap), (Role::Grow, SEGMENT_BYTES));
        // The creation is still held at the gate: a request the current
        // segment holds is served on this thread, and tags go through.
        let small = ring.alloc_by(|_| panic!("it fits"), 4096, 512, never).unwrap();
        assert_eq!(small.key.0, held.key.0, "from the current segment");
        ring.tag(&[small.key], 1);
        {
            let staging = ring.lock();
            assert_eq!(staging.total(), 32 * MIB, "the bytes being created count against the bound");
        }
        // A request only the new segment holds waits for it.
        let waiter = scope.spawn(|| ring.alloc_by(|_| panic!("one growth at a time"), 8 * MIB, 512, never).unwrap());
        go.send(()).unwrap();
        let (grown, waited) = (grower.join().unwrap(), waiter.join().unwrap());
        assert_eq!(grown.key.0, order.id);
        assert_eq!(waited.key.0, order.id);
        assert!(waited.offset() >= grown.offset() + grown.len() || grown.offset() >= waited.offset() + waited.len());
    });
    assert_eq!(made.load(Ordering::SeqCst), 1);
    let staging = ring.lock();
    assert_eq!((staging.creating, staging.growing, staging.total()), (0, false, 32 * MIB));
}

#[test]
fn a_refused_growth_gives_its_bytes_back_and_the_next_request_grows() {
    let device = warp_device();
    let ring = SharedStaging::new(&device).unwrap();
    let _held = ring.alloc(&device, 16 * MIB, 512, never).unwrap();
    let refused = ring.alloc_by(|_| Err(STAGE_CREATE), MIB, 512, never).map(|_| ()).unwrap_err();
    assert_eq!(refused, STAGE_CREATE);
    assert_eq!(ring.lock().total(), 16 * MIB);
    ring.alloc(&device, MIB, 512, never).unwrap();
    assert_eq!(ring.lock().total(), 32 * MIB);
}

#[test]
fn the_bound_holds_against_segments_being_created() {
    let device = warp_device();
    let ring = SharedStaging::new(&device).unwrap();
    let within = |order: Order| {
        // While 200 MiB are being created, 64 more do not fit in 256.
        let full = ring.alloc_by(|_| panic!("past the bound"), 64 * MIB, 512, never).map(|_| ()).unwrap_err();
        assert_eq!(full, STAGE_FULL);
        Err(if order.cap == 200 * MIB { STAGE_MAP } else { STAGE_CREATE })
    };
    let why = ring.alloc_by(within, 200 * MIB, 512, never).map(|_| ()).unwrap_err();
    assert_eq!(why, STAGE_MAP);
}

/// A round of the reserve thread, `periods` measuring periods from now.
fn round(ring: &SharedStaging, device: &ID3D12Device, periods: u32) {
    let now = std::time::Instant::now() + PERIOD * periods;
    ring.tend_by(|order| Segment::create(device, order.id, order.cap), now, never);
}

/// (in use, spare, kept large) segments.
fn held(ring: &SharedStaging) -> (u32, usize, Option<u64>) {
    let staging = ring.lock();
    (staging.in_use(), staging.spare.len(), staging.large.as_ref().map(|s| s.cap))
}

#[test]
fn spares_made_ahead_answer_requests_without_a_create() {
    let device = warp_device();
    let ring = SharedStaging::new(&device).unwrap();
    round(&ring, &device, 0);
    assert_eq!(held(&ring), (1, 3, None), "the floor");
    let no_create = |_: Order| -> Result<Segment, Refusal> { panic!("a spare answers") };
    let full: Vec<Slice> = (0..4).map(|_| ring.alloc_by(no_create, SEGMENT_BYTES, 512, never).unwrap()).collect();
    assert_eq!(held(&ring), (4, 0, None));
    round(&ring, &device, 0);
    assert_eq!(held(&ring), (4, 1, None), "one ahead past the floor");
    // Their copies ran: the segments are spares again, none is remade.
    ring.tag(&full.iter().map(|s| s.key).collect::<Vec<_>>(), 0);
    ring.alloc_by(no_create, MIB, 512, never).unwrap();
    assert_eq!(held(&ring), (1, 4, None));
}

#[test]
fn a_quiet_period_releases_the_surplus_one_a_round() {
    let device = warp_device();
    let ring = SharedStaging::new(&device).unwrap();
    let full: Vec<Slice> = (0..8).map(|_| ring.alloc(&device, SEGMENT_BYTES, 512, never).unwrap()).collect();
    ring.tag(&full.iter().map(|s| s.key).collect::<Vec<_>>(), 0);
    // The period that used all eight keeps them.
    round(&ring, &device, 1);
    assert_eq!(held(&ring), (1, 7, None));
    // A quiet one gives back half of the surplus, one segment a round.
    round(&ring, &device, 2);
    assert_eq!(held(&ring), (1, 6, None));
    // A burst before the next release keeps the rest.
    let burst: Vec<Slice> = (0..6).map(|_| ring.alloc_by(|_| panic!("spares answer"), SEGMENT_BYTES, 512, never).unwrap()).collect();
    assert_eq!(held(&ring), (6, 1, None));
    round(&ring, &device, 2);
    assert_eq!(held(&ring), (6, 1, None));
    ring.tag(&burst.iter().map(|s| s.key).collect::<Vec<_>>(), 0);
    round(&ring, &device, 3);
    round(&ring, &device, 4);
    assert_eq!(held(&ring), (1, 5, None));
    for periods in 3..9 {
        round(&ring, &device, periods);
    }
    assert_eq!(held(&ring), (1, 3, None), "never under the floor");
}

#[test]
fn a_large_segment_is_kept_until_a_period_passes_without_need() {
    let device = warp_device();
    let ring = SharedStaging::new(&device).unwrap();
    let big = ring.alloc(&device, 40 * MIB, 512, never).unwrap();
    ring.tag(&[big.key], 0);
    // The next one, smaller, is served by the same segment.
    let next = ring.alloc_by(|_| panic!("the kept one answers"), 24 * MIB, 512, never).unwrap();
    assert_eq!(next.key.0, big.key.0);
    ring.tag(&[next.key], 0);
    round(&ring, &device, 1);
    assert_eq!(held(&ring).2, Some(40 * MIB), "the period used it");
    round(&ring, &device, 2);
    assert_eq!(held(&ring).2, None);
}

#[test]
fn a_request_waits_for_the_spare_being_made_instead_of_making_another() {
    let device = warp_device();
    let ring = SharedStaging::new(&device).unwrap();
    let _full = ring.alloc(&device, SEGMENT_BYTES, 512, never).unwrap();
    let (entered, creating) = mpsc::channel();
    let (go, gate) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        let ring = &ring;
        let device = &device;
        scope.spawn(move || {
            let create = |order: Order| {
                let _ = entered.send(order.role);
                let _ = gate.recv_timeout(STUCK);
                Segment::create(device, order.id, order.cap)
            };
            ring.tend_by(create, std::time::Instant::now(), never);
        });
        assert_eq!(creating.recv_timeout(STUCK).unwrap(), Role::Spare);
        let waiter = scope.spawn(|| ring.alloc_by(|_| panic!("the spare answers"), MIB, 512, never).unwrap());
        drop(go);
        assert_eq!(waiter.join().unwrap().len(), MIB);
    });
}

#[test]
fn a_refused_spare_leaves_the_request_its_own_create() {
    let device = warp_device();
    let ring = SharedStaging::new(&device).unwrap();
    ring.tend_by(|_| Err(STAGE_CREATE), std::time::Instant::now(), never);
    {
        let staging = ring.lock();
        assert!(staging.refused && !staging.growing);
        assert_eq!((staging.creating, staging.total()), (0, SEGMENT_BYTES));
    }
    let _full = ring.alloc(&device, SEGMENT_BYTES, 512, never).unwrap();
    ring.alloc(&device, MIB, 512, never).unwrap();
    assert_eq!(held(&ring), (2, 0, None));
    round(&ring, &device, 0);
    assert!(!ring.lock().refused);
}

#[test]
fn spares_give_their_room_to_a_large_request_at_the_bound() {
    let device = warp_device();
    let ring = SharedStaging::new(&device).unwrap();
    round(&ring, &device, 0);
    // 64 MiB held, 48 of them spare: 224 more fit once two are given up.
    let refused = ring.alloc_by(|order| Err(if order.cap == 224 * MIB { STAGE_MAP } else { STAGE_CREATE }), 224 * MIB, 512, never);
    assert_eq!(refused.map(|_| ()).unwrap_err(), STAGE_MAP);
    assert_eq!(held(&ring), (1, 1, None));
}
