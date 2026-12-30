//! Units without host commands in a batch,
//! device-free: the handles, the
//! waits and signals around an omitted unit, the submission's proof.

use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;

use super::submission::{label_segments, named, segment_labels, segments, submit_batch, Submitted, Units};
use super::{FrameOrder, Result};
use crate::console::labels::{LabelSync, ListLabels};
use crate::fence::Submit;

/// A closed pool list with no host command: asking its handle is an error.
struct Empty {
    labels: std::sync::Mutex<ListLabels>,
    value: u64,
}

impl Empty {
    fn new(record: impl FnOnce(&mut LabelSync)) -> Self {
        let mut labels = ListLabels::new();
        record(&mut labels.current);
        Self { labels: std::sync::Mutex::new(labels), value: 0 }
    }
}

impl Submitted for Empty {
    fn faulted(&self) -> bool {
        false
    }
    fn sealed(&self) -> bool {
        false
    }
    fn handle(&self, _: usize) -> Result<ID3D12CommandList> {
        Err(named("console-list-native-missing"))
    }
    fn close_for_submission(&mut self) -> Result<()> {
        Ok(())
    }
    fn ready(&self) -> Result<()> {
        Ok(())
    }
    fn submitted_value(&self) -> u64 {
        self.value
    }
    fn mark_submitted(&mut self, value: u64) {
        self.value = value;
    }
    fn read_labels(
        &self,
        part: usize,
        read: &mut dyn FnMut(&LabelSync) -> std::result::Result<(), &'static str>,
    ) -> std::result::Result<(), &'static str> {
        let labels = self.labels.lock().unwrap();
        read(labels.part(part).unwrap_or(&LabelSync::EMPTY))
    }
    fn clear_labels(&self) {
        self.labels.lock().unwrap().clear();
    }
    fn has_commands(&self, _: usize) -> bool {
        false
    }
}

/// Sees the one batch and proves it at 7.
struct Order(AtomicU64);

impl FrameOrder for Order {
    fn submit(&self, work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        let Submit::Batch(batch) = work else { panic!("a batch") };
        assert!(batch.handles.is_empty());
        assert_eq!(batch.units, Units { count: 2, empty: 0b11 });
        booked(7);
        Ok(7)
    }
    fn submitted(&self, token: u64, value: u64) -> Result<()> {
        assert_eq!((token, value), (9, 7));
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn presented(&self, _: u64, _: u64) -> Result<()> {
        unreachable!()
    }
}

#[test]
fn a_unit_range_names_the_handles_of_its_units_with_commands() {
    let all = Units { count: 4, empty: 0 };
    assert_eq!(all.handles(1..3), 1..3);
    let some = Units { count: 5, empty: 0b0_1010 };
    assert_eq!(some.handles(0..5), 0..3);
    assert_eq!(some.handles(0..1), 0..1);
    assert_eq!(some.handles(1..2), 1..1, "an empty unit has no handle");
    assert_eq!(some.handles(2..4), 1..2);
    assert_eq!(some.handles(3..5), 2..3);
    // The last unit of a full batch: the mask covers all 128 bits.
    let full = Units { count: 128, empty: 1 << 127 };
    assert_eq!(full.handles(0..128), 0..127);
    assert_eq!(full.handles(127..128), 127..127);
}

/// A batch whose lists hold nothing still gets its value and its proof, and
/// every list its submission value.
#[test]
fn a_batch_without_commands_is_still_submitted_and_proved() {
    let (mut a, mut b) = (Empty::new(|_| {}), Empty::new(|_| {}));
    let order = Order(AtomicU64::new(0));
    {
        let mut lists: Vec<&mut dyn Submitted> = vec![&mut a, &mut b];
        let value = submit_batch(&order, &mut lists, 9).unwrap();
        assert_eq!(value, 7);
    }
    assert_eq!(order.0.load(Ordering::Relaxed), 1);
    assert_eq!((a.value, b.value), (7, 7), "both wait for the title's reset");
}

/// The labels of a unit do not depend on whether its list is executed.
#[test]
fn an_empty_unit_keeps_its_waits_and_signals_in_place() {
    let mut a = Empty::new(|s| s.record_write(3, 5).unwrap());
    let mut b = Empty::new(|s| {
        s.record_wait(4, 5).unwrap();
        s.record_write(6, 5).unwrap();
    });
    let lists: [&mut dyn Submitted; 2] = [&mut a, &mut b];
    let splits = label_segments(&lists).unwrap();
    let labels: Vec<_> = segments(splits, 2)
        .map(|units| {
            let (mut waits, mut writes) = (Vec::new(), Vec::new());
            segment_labels(&lists, units.clone(), &mut waits, &mut writes).unwrap();
            (units, waits, writes)
        })
        .collect();
    assert_eq!(labels, [(0..1, vec![], vec![(3, 5)]), (1..2, vec![(4, 5)], vec![(6, 5)])]);
}
