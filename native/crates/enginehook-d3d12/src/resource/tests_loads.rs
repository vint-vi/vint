//! The loads on their way and the records behind them, as a table (software
//! fences for the disk, no queue): what a record is behind, in which order the
//! held ones leave, and the clock that stands below them.

use enginehook_contract::plan::LoadLane::{Buffers, Textures};
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Device};

use super::*;
use crate::resource::upload::Uploader;

const A: usize = 0x100;
const B: usize = 0x200;
const WHOLE: Region = Region::WHOLE;

/// Two disks the test proves, as [`LoadLane::ALL`] orders them.
struct Disks([ID3D12Fence; LoadLane::COUNT]);

impl Disks {
    fn new() -> (Loads, Self) {
        let device = crate::resource::tests::ring_test_device();
        let loads = Loads::default();
        let disks = Self(std::array::from_fn(|_| fence(&device)));
        loads.bind(std::array::from_fn(|i| Disk::of_test(disks.0[i].clone()))).unwrap();
        (loads, disks)
    }

    fn proves(&self, lane: LoadLane, value: u64) {
        // SAFETY: a live fence; the CPU proves the load.
        unsafe { self.0[lane.index()].Signal(value) }.unwrap();
    }
}

pub(crate) fn fence(device: &ID3D12Device) -> ID3D12Fence {
    // SAFETY: a live device.
    unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap()
}

/// Binds `fence` as both of the uploader's disks.
pub(crate) fn disk(up: &Uploader, fence: &ID3D12Fence) {
    up.timeline().bind_disks(std::array::from_fn(|_| Disk::of_test(fence.clone()))).unwrap();
}

fn names(resource: usize, region: Region) -> Names {
    Names { resources: [resource, 0], regions: [region, WHOLE], reads: [false; 2], copies: true }
}

fn held(value: u64, behind: Behind, resource: usize, visible: bool) -> Held {
    Held::new(value, behind, &names(resource, WHOLE), visible, vec![(value, 0)])
}

#[test]
fn a_record_is_behind_the_loads_its_part_meets_and_no_others() {
    let (loads, disks) = Disks::new();
    assert!(!loads.any());
    loads.note(Textures, 3, A, Region::mips(0, 2, 1));
    loads.note(Textures, 5, A, Region::mips(2, 1, 1));
    loads.note(Buffers, 7, B, Region::bytes(0, 64));
    assert!(loads.any());
    assert_eq!(loads.behind(&names(A, Region::mips(3, 4, 1))), None, "mips that are there already");
    assert_eq!(loads.behind(&names(A, Region::mips(1, 1, 1))), Some(Behind::load(Textures, 3)));
    assert_eq!(loads.behind(&names(A, WHOLE)), Some(Behind::load(Textures, 5)));
    assert_eq!(loads.behind(&names(B, Region::bytes(64, 64))), None);
    let both = Names { resources: [A, B], regions: [Region::mips(0, 1, 1), Region::bytes(32, 4)], reads: [true, false], copies: true };
    assert_eq!(loads.behind(&both), Some(Behind::load(Textures, 3).and(Behind::load(Buffers, 7))));
    disks.proves(Textures, 3);
    assert_eq!(loads.behind(&names(A, Region::mips(0, 2, 1))), None, "landed");
    disks.proves(Textures, 5);
    disks.proves(Buffers, 7);
    assert_eq!(loads.behind(&both), None);
    assert!(!loads.any(), "a note goes once its load is proven");
}

#[test]
fn a_record_that_may_not_overtake_a_held_one_is_held_until_that_one_left() {
    let (loads, disks) = Disks::new();
    loads.note(Buffers, 1, A, Region::bytes(0, 64));
    // It reads the bytes still loading and the ones after them.
    let first = Names { resources: [A, 0], regions: [Region::bytes(0, 128), WHOLE], reads: [true, false], copies: true };
    loads.hold(Held::new(2, Behind::load(Buffers, 1), &first, false, Vec::new()));
    let over = names(A, Region::bytes(64, 64));
    assert_eq!(loads.behind(&over), Some(Behind::NONE), "it meets no load, only its place in the order");
    assert_eq!(loads.behind(&names(A, Region::bytes(128, 64))), None, "copies of other bytes need no order");
    assert_eq!(loads.behind(&Names { reads: [true, false], ..over }), None, "nor do two reads");
    assert_eq!(loads.behind(&Names { copies: false, ..names(A, Region::bytes(128, 64)) }), Some(Behind::NONE), "a layout move does");
    assert_eq!(loads.behind(&names(B, WHOLE)), None);
    disks.proves(Buffers, 1);
    assert_eq!(loads.behind(&over), Some(Behind::NONE), "landed and still on the CPU");
    assert_eq!(loads.ready(), [2]);
    loads.sent(1, 4);
    assert_eq!(loads.behind(&over), None, "in the queue: the values order them now");
    loads.settled(1, 0);
    assert!(!loads.any());
}

#[test]
fn held_records_leave_in_their_order_with_their_own_loads() {
    let (loads, disks) = Disks::new();
    loads.hold(held(2, Behind::load(Textures, 1), A, false));
    loads.hold(held(4, Behind::load(Buffers, 1), B, true));
    loads.hold(held(6, Behind::NONE, A, false));
    disks.proves(Buffers, 1);
    assert!(loads.ready().is_empty(), "the second may not pass the first");
    assert_eq!(loads.before_visible(), Some(Behind::load(Textures, 1).and(Behind::load(Buffers, 1))));
    disks.proves(Textures, 1);
    assert_eq!(loads.ready(), [2, 4, 6]);
    let sent = loads.sent(2, 9);
    assert_eq!(sent.iter().map(|s| (s.value, s.visible, s.staging.clone())).collect::<Vec<_>>(), [
        (9, false, vec![(2, 0)]),
        (10, true, vec![(4, 0)]),
    ]);
    assert!(loads.visible_waiting(), "until its value is known elsewhere");
    loads.settled(2, 1);
    assert!(!loads.visible_waiting() && loads.waiting());
    assert_eq!(loads.ready(), [6]);
    assert_eq!(loads.before_visible(), None);
}

#[test]
fn the_clock_stands_below_a_held_record_until_the_value_it_was_sent_at() {
    let (loads, disks) = Disks::new();
    assert_eq!(loads.bound(Engine::Copy, 8), 8);
    loads.hold(held(5, Behind::load(Buffers, 1), A, false));
    loads.hold(held(7, Behind::load(Buffers, 2), B, false));
    assert_eq!(loads.bound(Engine::Copy, 3), 3);
    assert_eq!(loads.bound(Engine::Copy, 8), 4, "the fence passed the value it was given: it has not run");
    assert_eq!(loads.bound(Engine::Direct, 8), 8, "nothing is held on the other route");
    assert!(loads.holds(5) && loads.holds(7) && !loads.holds(6));
    assert_eq!((loads.upto(4), loads.upto(6), loads.upto(9)), (Behind::NONE, Behind::load(Buffers, 1), Behind::load(Buffers, 2)));
    disks.proves(Buffers, 1);
    loads.sent(1, 9);
    loads.settled(1, 0);
    assert_eq!((loads.sent_upto(4), loads.sent_upto(6)), (0, 9));
    assert_eq!(loads.bound(Engine::Copy, 8), 4, "sent, not run");
    assert_eq!(loads.bound(Engine::Copy, 9), 6, "run; the next one bounds it");
    assert!(!loads.holds(5));
    disks.proves(Buffers, 2);
    loads.sent(1, 10);
    loads.settled(1, 0);
    assert_eq!(loads.bound(Engine::Copy, 10), 10);
    assert!(!loads.unfinished());
}

#[test]
fn a_wait_without_the_disks_is_refused_by_name() {
    let loads = Loads::default();
    assert_eq!(loads.wait(Behind::NONE), Ok(()));
    assert_eq!(loads.wait(Behind::load(Textures, 1)), Err(super::super::backend::STORAGE_NOT_INSTALLED));
}
