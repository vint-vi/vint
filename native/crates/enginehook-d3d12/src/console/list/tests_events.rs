//! The events of a console list for a profiler, on WARP: which name each
//! native list opens, that every one is closed before its list, and that a
//! list records none when the names are off. `List::close` checks the balance
//! of every list in every test ([`crate::measure::gpu_events::seen::closing`]).

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12Resource, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
};
use windows::core::Interface;

use super::tests::{as_this, drop_proven};
use super::*;
use crate::command::Allocator;
use crate::measure::gpu_events::seen::{self, Call};
use crate::queue::Direct;

const VISIBLE: u32 = 0x7d71_34f2;
const HUD: u32 = 0x944f_a9d9;
/// `dl_lighting`, `dl_gbuf` and one without a name.
const LIGHTING: u32 = 1;
const GBUF: u32 = 35;
const UNNAMED: u32 = 58;

struct Rig {
    list: *mut ConsoleList,
    allocator: Allocator<Direct>,
    marks: ID3D12Resource,
}

impl Rig {
    fn new(on: bool) -> Self {
        let device: ID3D12Device = crate::texture::gpu_detile::tests::warp_device();
        seen::force(on);
        seen::enter_draw_list(0);
        seen::take();
        let list = try_create_pool(&device, ListKind::Direct).expect("a pool list");
        let allocator = Allocator::<Direct>::create(&device).expect("an allocator");
        let marks = crate::resource::buffer::committed_buffer(
            &device,
            D3D12_HEAP_TYPE_READBACK,
            D3D12_RESOURCE_STATE_COPY_DEST,
            256,
            D3D12_RESOURCE_FLAG_NONE,
        )
        .unwrap();
        let rig = Self { list, allocator, marks };
        rig.open();
        rig
    }

    #[allow(clippy::mut_from_ref)]
    fn console(&self) -> &mut ConsoleList {
        // SAFETY: the live box made above, used by this thread only, one
        // call at a time.
        unsafe { &mut *self.list }
    }

    fn open(&self) {
        // SAFETY: the allocator outlives the list.
        let borrowed = unsafe { AllocatorRef::from_raw(self.allocator.raw().as_raw()) };
        self.console().reset_pool(&borrowed).unwrap();
    }

    fn command(&self) {
        assert!(recording_any(as_this(self.list)).is_ok());
    }

    /// The title's marker, as slot `0x238` hands it on.
    fn marker(&self, value: u32, cell: u64) {
        let native = recording_any(as_this(self.list)).unwrap();
        // SAFETY: a live buffer.
        let va = unsafe { self.marks.GetGPUVirtualAddress() };
        trail::marker(as_this(self.list), native, va, value, cell);
    }

    fn close(self) -> Vec<(usize, Call)> {
        self.console().title_close().unwrap();
        drop_proven(self.list);
        seen::take()
    }
}

/// The calls of each native list in the order the lists were first used.
fn by_list(calls: &[(usize, Call)]) -> Vec<String> {
    let mut lists: Vec<(usize, Vec<Call>)> = Vec::new();
    for (list, call) in calls {
        match lists.iter_mut().find(|(id, _)| id == list) {
            Some((_, of)) => of.push(call.clone()),
            None => lists.push((*list, vec![call.clone()])),
        }
    }
    lists.iter().map(|(_, calls)| seen::nested(calls)).collect()
}

#[test]
fn a_pass_lasts_to_the_next_marker_inside_its_draw_list() {
    let rig = Rig::new(true);
    seen::enter_draw_list(GBUF);
    rig.command();
    rig.command();
    rig.marker(55, 0);
    rig.marker(VISIBLE, 1);
    rig.command();
    rig.marker(3, 1);
    // The title goes on in another draw list: seen at the next bind after a
    // marker, and the pass ended with the list before.
    seen::enter_draw_list(LIGHTING);
    trail::bound(as_this(rig.list));
    rig.command();
    trail::bound(as_this(rig.list));
    rig.marker(HUD, 1);
    assert_eq!(by_list(&rig.close()), ["dl_gbuf(dl_gbuf_visible()pass 0x00000003())dl_lighting(hud())"]);
}

#[test]
fn a_run_of_builds_is_one_event_up_to_the_next_bind() {
    let rig = Rig::new(true);
    seen::enter_draw_list(UNNAMED);
    rig.command();
    trail::accel(as_this(rig.list));
    trail::accel(as_this(rig.list));
    trail::bound(as_this(rig.list));
    trail::accel(as_this(rig.list));
    rig.marker(HUD, 1);
    trail::accel(as_this(rig.list));
    assert_eq!(
        by_list(&rig.close()),
        ["draw list 0x0000003a(acceleration structure builds()acceleration structure builds()hud(acceleration structure builds()))"]
    );
}

#[test]
fn every_native_list_of_a_cut_recording_opens_and_closes_its_own() {
    let rig = Rig::new(true);
    seen::enter_draw_list(GBUF);
    rig.command();
    rig.marker(VISIBLE, 1);
    trail::accel(as_this(rig.list));
    rig.console().cut().unwrap();
    // Nothing recorded between two cuts: no event in that list.
    rig.console().cut().unwrap();
    rig.command();
    rig.marker(HUD, 1);
    let first = by_list(&rig.close());
    assert_eq!(
        first,
        [
            "dl_gbuf(dl_gbuf_visible(acceleration structure builds()))",
            "dl_gbuf(!EngineHook: list split at a waitdl_gbuf_visible()hud())"
        ]
    );
}

#[test]
fn a_new_recording_starts_with_no_event_open() {
    let rig = Rig::new(true);
    rig.command();
    rig.marker(HUD, 1);
    rig.console().title_close().unwrap();
    assert_eq!(by_list(&seen::take()), ["title, in no draw list(hud())"]);
    rig.console().retire_after_fence();
    rig.open();
    rig.command();
    assert_eq!(by_list(&rig.close()), ["title, in no draw list()"]);
}

#[test]
fn bind_state_alone_opens_no_event_and_the_list_stays_empty() {
    let rig = Rig::new(true);
    trail::bound(as_this(rig.list));
    assert!(recording_state_any(as_this(rig.list)).is_ok());
    assert!(!rig.console().part_has_commands(0));
    assert_eq!(rig.close(), []);
}

#[test]
fn off_no_call_reaches_the_list() {
    let rig = Rig::new(false);
    seen::enter_draw_list(GBUF);
    rig.command();
    rig.marker(VISIBLE, 1);
    trail::accel(as_this(rig.list));
    rig.console().cut().unwrap();
    rig.command();
    trail::bound(as_this(rig.list));
    assert!(rig.console().part_has_commands(0) && rig.console().part_has_commands(1));
    assert_eq!(rig.close(), []);
}
