//! Direct lists of uploads aboard: they leave with the title's next call on
//! the direct queue or in a call of their own, once and in value order, and
//! whoever needs them does not wait for a call nobody makes. Software adapter.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, ID3D12Resource,
};

use crate::resource::tests::{bound_uploader, ring_test_device};
use crate::resource::upload::{Class, Engine, Region, Uploader};

struct Rig {
    up: Uploader,
    buffer: ID3D12Resource,
}

impl Rig {
    fn new() -> Self {
        let device = ring_test_device();
        let buffer = crate::resource::buffer::committed_buffer(&device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, 256, D3D12_RESOURCE_FLAG_NONE).unwrap();
        Self { up: bound_uploader(&device), buffer }
    }

    /// An empty record that names the buffer, not submitted.
    fn record(&self, engine: Engine) -> u64 {
        self.up.record(self.up.lease_for(&self.buffer, Region::WHOLE, Class::Visible).on(engine), |_| Ok(None)).unwrap()
    }

    /// A direct record left aboard; its value.
    fn aboard(&self) -> u64 {
        let value = self.record(Engine::Direct);
        assert_eq!(Engine::of(value).1, self.up.timeline().visible_for(true).unwrap().direct);
        value
    }

    fn fence(&self) -> u64 {
        // SAFETY: a live fence.
        unsafe { self.up.timeline().fence(Engine::Direct).GetCompletedValue() }
    }
}

#[test]
fn a_route_with_lists_aboard_has_not_run_them() {
    let rig = Rig::new();
    let value = rig.aboard();
    assert!(!rig.up.reached(value), "submitted, and on no queue yet");
    assert!(rig.up.timeline().queue_completed() < Engine::of(value).1, "its allocators and staging stay");
    let mut call = Vec::new();
    let mut boarded = rig.up.timeline().boarded().unwrap();
    boarded.move_into(&mut call);
    assert_eq!(call.len(), 1);
    rig.up.timeline().queue_execute_for_test(&call);
    boarded.executed().unwrap();
    assert!(rig.up.timeline().boarded().is_none(), "they leave once");
    rig.up.wait_copy(value, 5_000).unwrap();
}

#[test]
fn a_wait_on_the_cpu_sends_them() {
    let rig = Rig::new();
    let value = rig.aboard();
    rig.up.wait_executed(value, 5_000).unwrap();
    assert_eq!(rig.fence(), Engine::of(value).1);
    assert!(rig.up.timeline().boarded().is_none());
}

#[test]
fn a_copy_behind_them_sends_them() {
    let rig = Rig::new();
    let direct = rig.aboard();
    let copy = rig.record(Engine::Copy);
    rig.up.timeline().visible_for(true).unwrap();
    rig.up.wait_copy(copy, 5_000).unwrap();
    assert!(rig.up.reached(direct), "the copy of the same buffer ran behind it");
}

#[test]
fn later_direct_lists_keep_the_order_of_the_values() {
    let rig = Rig::new();
    let (first, second) = (rig.aboard(), rig.aboard());
    assert!(first < second);
    let mut boarded = rig.up.timeline().boarded().unwrap();
    let mut call = Vec::new();
    boarded.move_into(&mut call);
    assert_eq!(call.len(), 2, "both leave in one call, signalled at the newer value");
    rig.up.timeline().queue_execute_for_test(&call);
    boarded.executed().unwrap();
    rig.up.wait_copy(second, 5_000).unwrap();
    // One nobody lets ride goes behind the ones aboard.
    let third = rig.aboard();
    let last = rig.record(Engine::Direct);
    rig.up.flush().unwrap();
    rig.up.wait_copy(last, 5_000).unwrap();
    assert!(rig.up.reached(third) && rig.fence() == Engine::of(last).1);
}
