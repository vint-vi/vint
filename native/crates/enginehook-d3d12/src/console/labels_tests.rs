use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use super::*;

#[test]
fn a_label_index_is_inside_the_array_and_aligned() {
    let base = 0x2_2684_7C40_00;
    assert_eq!(label_index(base, base), Some(0));
    assert_eq!(label_index(base, base + 0x1E8), Some(61));
    assert_eq!(label_index(base, base + 0x3F8), Some(127));
    assert_eq!(label_index(base, base + 0x400), None, "past the 128 labels");
    assert_eq!(label_index(base, base + 4), None, "not 8-aligned");
    assert_eq!(label_index(base, base - 8), None);
    assert_eq!(label_index(0, 0x1E8), None, "no array yet");
}

#[test]
fn a_list_keeps_the_highest_value_per_label() {
    let mut sync = LabelSync::EMPTY;
    assert_eq!(sync.record_wait(61, 0x49E), Ok(WaitAnswer::Pending));
    sync.record_wait(63, 0x49E).unwrap();
    sync.record_wait(61, 0x49D).unwrap();
    assert_eq!(sync.waits.entries().collect::<Vec<_>>(), vec![(61, 0x49E), (63, 0x49E)]);
    assert_eq!(sync.waits.get(61), Some(0x49E));
    assert_eq!(sync.waits.get(62), None);
}

/// A wait the part's own earlier write meets is ordered in the list; a wait
/// after a write on another label (or a higher value) is late and records
/// nothing: the list cuts there.
#[test]
fn a_wait_after_a_write_is_ordered_or_late() {
    let mut sync = LabelSync::EMPTY;
    sync.record_write(14, 0x452).unwrap();
    assert_eq!(sync.record_wait(14, 0x452), Ok(WaitAnswer::Ordered));
    assert_eq!(sync.record_wait(14, 0x451), Ok(WaitAnswer::Ordered));
    assert_eq!(sync.record_wait(14, 0x453), Ok(WaitAnswer::Late));
    assert_eq!(sync.record_wait(13, 0x452), Ok(WaitAnswer::Late));
    assert!(sync.waits.is_empty(), "nothing hoisted above the write");
    assert!(!sync.waits_any());
    assert_eq!(sync.record_wait(128, 1), Err(LABEL_OUT_OF_RANGE));
}

/// A cut ends the current part: its sets become the last ended part and the
/// late wait is the next part's pending wait.
#[test]
fn a_cut_moves_the_part_and_the_wait_opens_the_next() {
    let mut labels = ListLabels::new();
    labels.current.record_wait(5, 9).unwrap();
    labels.current.record_write(6, 9).unwrap();
    assert_eq!(labels.current.record_wait(13, 0x3F7), Ok(WaitAnswer::Late));
    labels.end_part();
    assert_eq!(labels.current.record_wait(13, 0x3F7), Ok(WaitAnswer::Pending));
    labels.current.record_write(7, 9).unwrap();
    let first = labels.part(0).unwrap();
    assert_eq!(first.waits.entries().collect::<Vec<_>>(), vec![(5, 9)]);
    assert_eq!(first.writes.entries().collect::<Vec<_>>(), vec![(6, 9)]);
    let second = labels.part(1).unwrap();
    assert_eq!(second.waits.entries().collect::<Vec<_>>(), vec![(13, 0x3F7)]);
    assert_eq!(second.writes.entries().collect::<Vec<_>>(), vec![(7, 9)]);
    assert!(labels.part(2).is_none());
    labels.clear();
    assert!(labels.ended.is_empty() && labels.current.is_empty());
}

/// Every one of the 128 labels fits in one list: no capacity stop.
#[test]
fn a_list_holds_every_label() {
    let mut sync = LabelSync::EMPTY;
    for label in 0..LABELS as u8 {
        sync.record_write(label, u64::from(label)).unwrap();
    }
    assert_eq!(sync.writes.entries().count(), LABELS);
    assert_eq!(sync.writes.get(127), Some(127));
    assert_eq!(sync.record_write(128, 1), Err(LABEL_OUT_OF_RANGE));
    sync.clear();
    assert!(sync.is_empty());
    assert_eq!(sync.writes.get(5), None, "cleared values are not read");
}

/// The device of [`registered_device`].
struct Registered(ID3D12Device);
// SAFETY: a D3D12 device is free-threaded.
unsafe impl Sync for Registered {}
// SAFETY: as above.
unsafe impl Send for Registered {}

static REGISTERED: OnceLock<Registered> = OnceLock::new();

/// The base the tests register the label array at.
pub(crate) const TEST_BASE: u64 = 0x4000_0000;

/// The software device, with the process's label array registered: every test
/// that records a label by its address uses it. A second registration is
/// refused by name.
pub(crate) fn registered_device() -> &'static ID3D12Device {
    &REGISTERED
        .get_or_init(|| {
            let device = enginehook_contract::test_card::warp().device();
            assert_eq!(label_array_registered(), 0);
            register_label_array(TEST_BASE).unwrap();
            assert_eq!(register_label_array(TEST_BASE), Err(LABEL_ARRAY_SECOND));
            assert_eq!(label_array_registered(), TEST_BASE);
            Registered(device)
        })
        .0
}
