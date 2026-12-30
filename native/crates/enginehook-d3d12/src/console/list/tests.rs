//! The console list's tests: layout, table, the IID gate, the boxed release,
//! the open/close/reopen sequence, the fault behavior and the named refusals.
//!
//! The table, IID, layout and refusal tests are device-free. The open/close,
//! reset, fault and retirement tests need a real native list: they build one on
//! a host device and **fail**, not skip, where the machine has none - a fake
//! list would prove nothing about an open one.

#[cfg(feature = "telemetry")]
mod tuned_twin;

use super::*;
use std::ffi::c_void;
use std::sync::atomic::AtomicUsize;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use crate::command::Allocator;
use crate::queue::Direct;

type Ref = extern "system" fn(This) -> u32;
type Query = extern "system" fn(This, *const Iid, *mut This) -> HRESULT;
type Slot = extern "system" fn(This, usize, usize, usize, usize) -> HRESULT;
type DriverHint = extern "system" fn(This, u64, u64) -> u64;

/// A table entry as the host calls it, addressed by the byte offset.
fn entry(offset: usize) -> *const () {
    TABLE.0[offset / 8]
}

fn as_slot(offset: usize) -> Slot {
    let f = entry(offset);
    assert!(!f.is_null(), "slot {offset:#x} is null");
    unsafe { std::mem::transmute_copy(&f) }
}

/// A console list with no native host objects: the table and the console head
/// behave as a live list for everything a device-free test proves.
fn console_list(kind_word: u32) -> ConsoleList {
    ConsoleList {
        commands: AtomicBool::new(false),
        lease: None,
        parts_commands: 0,
        unsynced: std::sync::atomic::AtomicU8::new(0),
        object: Object::new(&TABLE),
        kind: kind_word,
        put: [0; 37],
        flags: [0; 4],
        graphics_root_headers: [0; 128],
        compute_root_headers: [0; 128],
        pipeline_shadow: [0; 8],
        closed: AtomicBool::new(false),
        sealed: AtomicBool::new(false),
        faulted: AtomicBool::new(false),
        recording_open: AtomicBool::new(true),
        native_closed: AtomicBool::new(false),
        retired: AtomicBool::new(true),
        submitted: AtomicU64::new(0),
        generation: AtomicU64::new(1),
        update_wait: AtomicU64::new(0),
        labels: crate::locks::TimedMutex::new(&crate::locks::LIST_LABELS, crate::console::labels::ListLabels::new()),
        carry: super::carry::Carry::new(),
        parts: Vec::new(),
        spare: Vec::new(),
        sent: None,
        held: Vec::new(),
        draw: super::quad_mask::PixelDraw::new(),
        trail: super::trail::Trail::new(),
        native: None,
        allocator: None,
        pool: false,
        heaps_bound: AtomicBool::new(false),
        newer: None,
        caps: 0,
        rate: shading_rate::ShadingRate::new(),
        barriers: None,
        bias_list: None,
        draws: std::sync::atomic::AtomicU32::new(0),
        copies: [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)],
        dispatches: std::sync::atomic::AtomicU32::new(0),
        data_allocator: 0,
        pass: super::pass_time::PassCursor::new(kind_word == 2),
        readback: crate::texture::readback::ListCopies::new(),
        #[cfg(feature = "diagnostics")]
        structures: crate::measure::first_trace::Notes::new(),
        events: events::Events::new(),
    }
}

pub(super) fn headless(kind: ListKind) -> *mut ConsoleList {
    Box::into_raw(Box::new(console_list(kind.console_type())))
}

pub(super) fn as_this(list: *mut ConsoleList) -> This {
    list.cast()
}



/// A host device. A machine without one cannot run these tests, and a skip
/// would not be evidence, so it fails by name here.
pub(super) fn test_device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

/// A live console list on `device`, recording into an allocator owned by the
/// test (the title's own comes from device slot `0x48`). The allocator is
/// returned so it outlives the list it backs; a create the host refuses is a
/// real failure, never a skip.
pub(super) fn live_list(device: &ID3D12Device) -> (*mut ConsoleList, Allocator<Direct>) {
    let allocator = Allocator::<Direct>::create(device).expect("the title's allocator");
    let borrowed = unsafe { AllocatorRef::from_raw(allocator.raw().as_raw()) };
    let list = match try_create(
        std::ptr::from_ref(device),
        ListKind::Direct,
        Some(borrowed),
    ) {
        Ok(list) => list,
        Err(error) => panic!("a direct console list on a live device: {error}"),
    };
    (list, allocator)
}

/// Drops a live list after recording its frame-fence proof, so the drop frees
/// its host objects instead of refusing.
pub(super) fn drop_proven(list: *mut ConsoleList) {
    unsafe { &mut *list }.retire_after_fence();
    drop(unsafe { Box::from_raw(list) });
}

#[test]
fn the_head_is_the_titles_layout() {
    use std::mem::offset_of;
    assert_eq!(offset_of!(ConsoleList, object), 0x00);
    assert_eq!(offset_of!(ConsoleList, kind), 0x10);
    assert_eq!(offset_of!(ConsoleList, put), 0x18);
    // `+0x28` and `+0x30` are the second and fourth `put` words.
    assert_eq!(offset_of!(ConsoleList, put) + 0x10, 0x28);
    assert_eq!(offset_of!(ConsoleList, put) + 0x18, 0x30);
    assert_eq!(offset_of!(ConsoleList, flags), 0x140);
    assert_eq!(offset_of!(ConsoleList, graphics_root_headers), 0x144);
    assert_eq!(offset_of!(ConsoleList, compute_root_headers), 0x344);
    assert_eq!(offset_of!(ConsoleList, pipeline_shadow), 0x544);
    assert_eq!(offset_of!(ConsoleList, pipeline_shadow) + 32, 0x564);
    assert!(
        0x560 <= offset_of!(ConsoleList, closed),
        "native state follows the header"
    );
    assert!(offset_of!(ConsoleList, compute_root_headers) + 128 * 4 == 0x544);
    assert!(offset_of!(ConsoleList, graphics_root_headers) + 128 * 4 == 0x344);
}

#[test]
fn the_table_is_the_newer_console_layout() {
    assert_eq!(object::slots(&TABLE), LIST_SLOTS);
    assert!(object::slots(&TABLE) >= object::console_slots::LIST);
    assert!(object::slots(&TABLE) <= object::console_slots::TABLE);
    assert_eq!(LIST_SLOTS, 160, "the object base's 160-slot table");

    // The newer shift: slot 59 and above move by +2.
    for slot in 0..59 {
        assert_eq!(newer_slot(slot), slot);
    }
    for slot in 59..158 {
        assert_eq!(newer_slot(slot), slot + 2);
    }
    assert_eq!(newer_slot(158), 160);
}

#[test]
fn every_reached_slot_has_a_named_or_implemented_answer() {
    let base: [*const (); LIST_SLOTS] = object::missing_table::<0, LIST_SLOTS>();
    // Every slot the title reaches has a handler here.
    let reached = [
        0x10, 0x48, 0x60, 0x68, 0xa0, 0xa8, 0xb0, 0xb8, 0xc0, 0xc8, 0xd0, 0xe0, 0xe8, 0xf0, 0x108, 0x110,
        0x118, 0x120, 0x138, 0x140, 0x158, 0x160, 0x168, 0x170, 0x178, 0x180, 0x190, 0x198, 0x1a0,
        0x1e8, 0x1f0, 0x230, 0x238, 0x240, 0x248, 0x250, 0x258, 0x328, 0x3f0, 0x400, 0x418, 0x420, 0x470, 0x490,
    ];
    // Every unreached slot this file claims: the ones still refused, each with a
    // named faulting refusal, and the ones ported 1:1 from the SDK shape.
    let claimed_unreached = [0x50, 0x80, 0x458, 0x4a0];
    // `0x100` SetDescriptorHeaps is reached and ported; `0x2a8`/`0x2b0` are
    // reached from the copy recorder and ported.
    let ported_unreached = [0x58, 0x70, 0x78, 0x88, 0x98, 0x100, 0x2a8, 0x2b0, 0x408];
    for offset in reached
        .iter()
        .chain(claimed_unreached.iter())
        .chain(ported_unreached.iter())
    {
        assert_ne!(
            entry(*offset),
            base[offset / 8],
            "slot {offset:#x} answers the generic E_NOTIMPL instead of its own handler"
        );
    }
    for offset in claimed_unreached {
        assert!(
            refusal_name(offset).is_some(),
            "slot {offset:#x} has no name"
        );
    }
    for offset in ported_unreached {
        assert_eq!(refusal_name(offset), None, "slot {offset:#x} is ported");
    }
    // The slots neither reached nor claimed stay the object base's answer.
    for offset in [
        0x128, 0x130, 0x148, 0x150, 0x1a8, 0x1b0, 0x280, 0x320,
    ] {
        assert_eq!(entry(offset), base[offset / 8], "slot {offset:#x}");
        assert_eq!(
            refusal_name(offset),
            None,
            "slot {offset:#x} claims no name"
        );
    }
}

#[test]
fn the_unported_slots_answer_their_own_named_refusal() {
    let list = headless(ListKind::Direct);
    let this = as_this(list);
    // (offset, the exact name the refusal answers with)
    let named = [
        (0x1f0, "copy-memory-unported"),
        (0x50, "reset-frame-list"),
        (0x458, "reset-frame-list"),
        (0x80, "copy-texture-unported"),
        (0x4a0, "allocate-unported"),
    ];
    // The ported slots no longer carry an unported name.
    for offset in [
        0xc8, 0x108, 0x110, 0xd0, 0x1e8, 0x230, 0x3f0, 0xe0, 0xe8, 0xf0, 0x58, 0x70, 0x78, 0x88, 0x98,
        0x190, 0x198, 0x1a0, 0x408, 0x3f8, 0x400, 0x258, 0x470, 0x238, 0x240, 0x490, 0x2a8, 0x2b0,
    ] {
        assert_eq!(refusal_name(offset), None, "slot {offset:#x} is ported");
    }
    for (offset, name) in named {
        assert_eq!(refusal_name(offset), Some(name), "slot {offset:#x}");
    }
    // Every named slot is a STRICT STOP at the slot: the stop
    // aborts at the FFI edge, so it is not called here.
    // `DriverHintX` answers a `u64`, not an `HRESULT`. Feature 2 (the SDK's
    // memory-statistics toggle, the only one the title passes) is a counted
    // no-op; any other feature refuses with a zero and faults.
    assert_eq!(refusal_name(0x328), Some("driver-hint-unported"));
    let hint: DriverHint = unsafe { std::mem::transmute_copy(&entry(0x328)) };
    assert_eq!(hint(this, 2, 1), 0);
    assert_eq!(hint(this, 2, 0), 0);
    assert!(!unsafe { &*list }.faulted(), "the memory-statistics hint is a no-op");
    drop(unsafe { Box::from_raw(list) });
}


#[test]
fn the_creation_time_xbox_sync_hints_are_named_noops() {
    // On a frame list the title sends `SyncTopOfPipeX`/`SyncBottomOfPipeX` only
    // at creation, right before its sealing `Close`: the list records nothing
    // afterwards, so the hints order nothing natively. Counted no-ops on either
    // kind word, never a refusal.
    for kind in [ListKind::Direct, ListKind::Compute] {
        let before = sync_noops();
        let list = headless(kind);
        let this = as_this(list);
        for offset in [
            console_slot::SYNC_BOTTOM_OF_PIPE_X,
            console_slot::SYNC_TOP_OF_PIPE_X,
        ] {
            assert_eq!(
                as_slot(offset)(this, 0x700000, 0, 0, 0),
                S_OK,
                "slot {offset:#x} must be the decided no-op"
            );
            assert_eq!(
                refusal_name(offset),
                None,
                "slot {offset:#x} is no longer a refusal"
            );
            assert!(
                !unsafe { &*list }.faulted(),
                "slot {offset:#x} must not fault the list"
            );
        }
        assert_eq!(
            sync_noops(),
            before + 2,
            "each hint is counted, not silently dropped"
        );
        drop(unsafe { Box::from_raw(list) });
    }
}

#[test]
fn the_recording_list_cache_sync_is_counted_cache_maintenance() {
    // The one mid-frame site: top of pipe, flags 0xC280 (GL2 write-back +
    // GL2/GL1/scalar invalidate), control 0x20000 (GCR reverse). Driver-owned
    // caches on PC: `S_OK`, counted, list recordable.
    let list = headless(ListKind::Direct);
    unsafe { &mut *list }.pool = true;
    let this = as_this(list);
    let caches = sync_cache_maintenance();
    assert_eq!(as_slot(console_slot::SYNC_TOP_OF_PIPE_X)(this, 0xC280, 0x20000, 0, 0xFFFF_FFFF_FF00), S_OK);
    assert!(!unsafe { &*list }.faulted(), "cache maintenance must not fault the list");
    assert_eq!(sync_cache_maintenance(), caches + 1, "counted, not silently dropped");
    drop(unsafe { Box::from_raw(list) });
}

#[test]
fn the_sync_decision_refuses_every_unproven_shape_by_name() {
    let top = console_slot::SYNC_TOP_OF_PIPE_X;
    let bottom = console_slot::SYNC_BOTTOM_OF_PIPE_X;
    assert_eq!(sync::decide(false, top, 0xC3C0, 0x8002_0000), Ok(sync::SyncAnswer::SealedListNoop));
    assert_eq!(sync::decide(false, bottom, 0x70_0000, 0), Ok(sync::SyncAnswer::SealedListNoop));
    assert_eq!(sync::decide(true, top, 0xC280, 0x2_0000), Ok(sync::SyncAnswer::CacheMaintenance));
    assert_eq!(sync::decide(true, top, 0xC380, 0x1_0000), Ok(sync::SyncAnswer::CacheMaintenance));
    assert_eq!(sync::decide(true, bottom, 0xC280, 0x2_0000), Err("sync-bottom-of-pipe-recording-unported"));
    // Execution bits: CS partial flush, idle, CP DMA sync, PFP sync ME.
    for flags in [0x10_0000 | 0xC280, 0x8000_0000, 0x2_0000, 0x40] {
        assert_eq!(sync::decide(true, top, flags, 0), Err("sync-recording-flags-unported"), "{flags:#x}");
    }
    // Engine select bits are not cache order.
    assert_eq!(sync::decide(true, top, 0xC280, 0x8002_0000), Err("sync-recording-control-unported"));
}

#[test]
fn an_unproven_sync_on_a_recording_pool_list_stops_by_name() {
    // A shape outside the decided cache bits stops and faults the list.
    for (offset, flags) in [
        (console_slot::SYNC_TOP_OF_PIPE_X, 0x10_0000),
        (console_slot::SYNC_BOTTOM_OF_PIPE_X, 0xC280),
    ] {
        let list = headless(ListKind::Direct);
        unsafe { &mut *list }.pool = true;
        let this = as_this(list);
        // The plain decision: a stop cannot unwind through the `extern` slot.
        let stopped = std::panic::catch_unwind(|| sync_hint(this, offset, flags, 0x20000));
        assert!(stopped.is_err(), "slot {offset:#x} flags {flags:#x} stops");
        assert!(unsafe { &*list }.faulted(), "slot {offset:#x} faults the pool list");
        drop(unsafe { Box::from_raw(list) });
    }
}

#[test]
fn query_interface_serves_the_v6_list_and_iunknown_only() {
    let list = headless(ListKind::Direct);
    let this = as_this(list);
    let query: Query = unsafe { std::mem::transmute_copy(&entry(0)) };

    let mut out: This = std::ptr::null();
    assert_eq!(query(this, &LIST_IID, &mut out), S_OK);
    assert_eq!(out, this);
    assert_eq!(unsafe { &*this }.refs(), 1, "the answer bumps the ref");
    assert_eq!(object::release(this), 0);

    let mut out: This = std::ptr::null();
    assert_eq!(query(this, &object::IUNKNOWN, &mut out), S_OK);
    assert_eq!(out, this);
    assert_eq!(object::release(this), 0);

    // The device IID and a zero IID are not served: each stops by name.
    let device = object::guid(
        0x5405c344,
        0xd457,
        0x444e,
        [0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a, 0xee, 0x39],
    );
    for iid in [device, [0; 16]] {
        let mut out: This = this;
        // The slot is `extern "system"`: a stop cannot unwind out of it, so
        // the test drives the `object::answer` it calls with the same IID.
        assert!(!object::is(&iid, &LIST_IIDS));
        let text = object::stop_text(|| object::answer(&iid, None, &mut out));
        assert!(text.contains("object-interface-unported"), "{text}");
        assert_eq!(unsafe { &*this }.refs(), 0, "a refusal adds no reference");
    }
    drop(unsafe { Box::from_raw(list) });
}

#[test]
fn the_list_iid_is_the_titles_console_iid() {
    // `90 78 82 c3 24 40 4c 47 98 cf 64 5b 51 dc 48 74` =
    // `c3827890-4024-474c-98cf-645b51dc4874`, the console
    // `ID3D12GraphicsCommandList6` IID with the newer (+2) table.
    //
    // This is deliberately *not* the desktop SDK GUID
    // `c3827890-e548-4cfa-96cf-5689a9370f80`: the title passes the console IID,
    // and serving the desktop one would answer `E_NOINTERFACE` to the title's
    // own create call.
    assert_eq!(
        LIST_IID,
        [
            0x90, 0x78, 0x82, 0xc3, 0x24, 0x40, 0x4c, 0x47, 0x98, 0xcf, 0x64, 0x5b, 0x51, 0xdc,
            0x48, 0x74
        ],
        "the IID the device gate must answer is the engine's, byte for byte"
    );
    assert_eq!(
        object::guid_text(&LIST_IID),
        "c3827890-4024-474c-98cf-645b51dc4874"
    );
    let desktop = object::guid(
        0xc3827890,
        0xe548,
        0x4cfa,
        [0x96, 0xcf, 0x56, 0x89, 0xa9, 0x37, 0x0f, 0x80],
    );
    assert_ne!(LIST_IID, desktop, "the desktop SDK IID is not the title's");
    // The IID the object serves is the one the title asks for.
    assert_eq!(LIST_IIDS, [LIST_IID, super::GRAPHICS_LIST_IID]);
}

#[test]
fn a_pool_lists_creation_close_is_the_titles_flag_and_names_no_pending_close() {
    let mut state = console_list(ListKind::Direct.console_type());
    // The pool list as `new_pool` builds it: born closed, generation 0.
    state.pool = true;
    state.recording_open.store(false, Ordering::Relaxed);
    state.generation.store(0, Ordering::Relaxed);
    state.closed.store(false, Ordering::Relaxed);
    let list = Box::into_raw(Box::new(state));
    let this = as_this(list);
    assert!(!unsafe { &*list }.is_closed());
    // The creation close: accepted, recorded, `S_OK`, no native close (the native
    // list is born closed).
    assert_eq!(as_slot(console_slot::CLOSE)(this, 0, 0, 0, 0), S_OK);
    assert!(unsafe { &*list }.is_closed());
    assert!(!unsafe { &*list }.native_closed());
    assert!(!unsafe { &*list }.sealed());
    assert_eq!(
        unsafe { &*list }.ready_for_execute().unwrap_err().step(),
        Step::Execute
    );
    assert_eq!(as_slot(console_slot::CLOSE)(this, 0, 0, 0, 0), S_OK);
    drop(unsafe { Box::from_raw(list) });
}

#[test]
fn the_title_close_seals_a_live_frame_list() {
    let device = test_device();
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    assert_eq!(as_slot(console_slot::CLOSE)(this, 0, 0, 0, 0), S_OK);
    let state = unsafe { &*list };
    assert!(state.sealed() && state.native_closed() && !state.recording_open());
    assert!(state.ready_for_execute().is_ok());
    // The native close really ran: a second host close is what D3D12 refuses.
    let again = unsafe { state.native().expect("native list").raw().Close() };
    assert!(again.is_err(), "the sealed host list is closed");
    // A sealed list never executed: its drop is proven without a fence.
    drop(unsafe { Box::from_raw(list) });
}

#[test]
fn a_frame_list_reset_is_refused_by_name_before_any_host_work() {
    let list = headless(ListKind::Direct);
    let this = as_this(list);
    let stopped = std::panic::catch_unwind(|| {
        reset_body(this, std::ptr::null(), std::ptr::null());
    });
    assert!(stopped.is_err(), "a frame-list reset stops");
    assert!(unsafe { &*list }.faulted());
    assert_eq!(refusal_name(console_slot::RESET_X), Some("reset-frame-list"));
    drop(unsafe { Box::from_raw(list) });
}

#[test]
fn a_list_is_not_ready_for_execute_until_the_native_close_ran() {
    let list = headless(ListKind::Direct);
    let error = unsafe { &*list }.ready_for_execute().unwrap_err();
    assert_eq!(error.name(), "unsupported-shape");
    match error {
        Error::Unsupported {
            step: Step::Execute,
            shape: "console-list-not-closed",
        } => {}
        other => panic!("expected the not-closed refusal, got {other:?}"),
    }
    // A faulted list never executes, closed or not.
    unsafe { &*list }.faulted.store(true, Ordering::Release);
    match unsafe { &*list }.ready_for_execute().unwrap_err() {
        Error::Unsupported {
            step: Step::Execute,
            shape: "console-list-faulted",
        } => {}
        other => panic!("expected the faulted refusal, got {other:?}"),
    }
    drop(unsafe { Box::from_raw(list) });
}


#[test]
fn get_type_answers_the_console_kinds_type() {
    for (kind, expected) in [
        (ListKind::Direct, QueueKind::Direct),
        (ListKind::Compute, QueueKind::Compute),
    ] {
        let list = headless(kind);
        let get_type: extern "system" fn(This) -> i32 =
            unsafe { std::mem::transmute_copy(&entry(console_slot::GET_TYPE)) };
        let host = expected.command_list_type();
        assert_eq!(get_type(as_this(list)), host.0);
        drop(unsafe { Box::from_raw(list) });
    }
}

#[test]
fn the_kind_is_read_from_the_console_type_and_nothing_else() {
    assert_eq!(ListKind::from_console(0), Some(ListKind::Direct));
    assert_eq!(ListKind::from_console(2), Some(ListKind::Compute));
    for unknown in [1, 3, 4, 0xffff_ffff] {
        assert_eq!(ListKind::from_console(unknown), None, "type {unknown}");
    }
    assert_eq!(ListKind::Direct.console_type(), 0);
    assert_eq!(ListKind::Compute.console_type(), 2);
    assert_eq!(ListKind::Direct.name(), "direct");
    assert_eq!(ListKind::Compute.name(), "compute");
}

#[test]
fn a_compute_create_without_the_titles_allocator_is_the_named_refusal() {
    // Compute is no longer a creation stop: the allocator is decided first, and
    // a null one is the same `console-list-allocator` name for either kind.
    for kind in [ListKind::Direct, ListKind::Compute] {
        let error = try_create(std::ptr::null(), kind, None).unwrap_err();
        assert_eq!(error.step(), Step::CommandListCreation);
        match error {
            Error::Unsupported {
                step: Step::CommandListCreation,
                shape: "console-list-allocator",
            } => {}
            other => panic!("expected the named allocator refusal, got {other:?}"),
        }
    }
}

/// A list whose `Release` goes through the table, dropped once.
#[repr(C)]
struct CountedRel {
    object: Object,
    drops: &'static AtomicUsize,
}

impl Drop for CountedRel {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

static COUNTED_TABLE: Table<3> = Table({
    let mut table = object::missing_table::<0, 3>();
    table[2] = counted_release as *const ();
    table
});

extern "system" fn counted_release(this: This) -> u32 {
    object::release_boxed::<CountedRel>(this)
}

#[test]
fn release_through_the_table_frees_a_boxed_object_once() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    let boxed = Box::new(CountedRel {
        object: Object::new(&COUNTED_TABLE),
        drops: &DROPS,
    });
    let this: This = std::ptr::from_ref(&*boxed).cast();
    object::add_ref(this);
    object::add_ref(this);
    std::mem::forget(boxed);
    let release: Ref = unsafe { std::mem::transmute_copy(&COUNTED_TABLE.0[2]) };
    assert_eq!(release(this), 1, "a counted release frees nothing");
    assert_eq!(DROPS.load(Ordering::SeqCst), 0);
    assert_eq!(release(this), 0, "the final release frees the box");
    assert_eq!(DROPS.load(Ordering::SeqCst), 1, "freed exactly once");
}

#[test]
fn the_console_lists_release_slot_is_the_boxed_release() {
    assert_eq!(
        entry(console_slot::RELEASE),
        object::release_boxed::<ConsoleList> as *const ()
    );
    let list = headless(ListKind::Direct);
    let this = as_this(list);
    object::add_ref(this); // the reference `create` hands out
    let release: Ref = unsafe { std::mem::transmute_copy(&entry(console_slot::RELEASE)) };
    assert_eq!(release(this), 0);
}

#[test]
fn releasing_a_live_list_does_not_release_the_titles_allocator() {
    // A fake host allocator whose vtable counts AddRef/Release. The list only
    // borrows the title's object: releasing the **live** list (a real native
    // list, so `Drop` takes its retiring path rather than the no-native early
    // return) must invoke neither, so the title's teardown release stays the
    // allocator's only one.
    static ADD_REFS: AtomicUsize = AtomicUsize::new(0);
    static RELEASES: AtomicUsize = AtomicUsize::new(0);

    extern "system" fn fake_query(_: *mut c_void, _: usize, _: usize) -> HRESULT {
        object::E_NOINTERFACE
    }
    extern "system" fn fake_add_ref(_: *mut c_void) -> u32 {
        ADD_REFS.fetch_add(1, Ordering::SeqCst) as u32 + 1
    }
    extern "system" fn fake_release(_: *mut c_void) -> u32 {
        RELEASES.fetch_add(1, Ordering::SeqCst) as u32
    }

    let vtable: [*const (); 3] = [
        fake_query as *const (),
        fake_add_ref as *const (),
        fake_release as *const (),
    ];
    // A COM object is its interface pointer: the first word points at the
    // vtable. Nothing here dereferences it; the counters prove that.
    let mut object: [*const (); 1] = [vtable.as_ptr().cast()];
    let raw = object.as_mut_ptr().cast::<c_void>();

    let device = test_device();
    let (list, allocator) = live_list(&device);
    // The live list's own allocator is the test's; the title's borrow is the
    // fake above. A native list is present, so `Drop` retires its host objects
    // and has to pass the allocator field to do it.
    unsafe { (*list).allocator = Some(AllocatorRef::from_raw(raw)) };
    unsafe { (*list).retire_after_fence() };
    let this = as_this(list);
    // `try_create` hands out exactly one reference, the caller's.
    let release: Ref = unsafe { std::mem::transmute_copy(&entry(console_slot::RELEASE)) };
    assert_eq!(release(this), 0, "the final release frees the live list box");
    assert_eq!(ADD_REFS.load(Ordering::SeqCst), 0, "the list adds no reference");
    assert_eq!(
        RELEASES.load(Ordering::SeqCst),
        0,
        "the list releases none of the title's"
    );
    drop(allocator);
}

#[test]
fn a_live_list_records_until_the_queue_close() {
    let device = test_device();
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    // `new` reopened the list `create` closed: this is the recording start.
    assert!(
        unsafe { &*list }.recording_open(),
        "the native list must be open for the title's recording"
    );
    assert!(!unsafe { &*list }.native_closed());
    as_slot(console_slot::DRAW_INSTANCED)(this, 3, 1, 0, 0);
    assert!(!unsafe { &*list }.faulted(), "a draw on an open list records");
    assert!(
        unsafe { &*list }.recording_open(),
        "the draw recorded into an open list"
    );
    // The queue lane closes exactly once, then the list is executable.
    unsafe { &mut *list }
        .close_native()
        .expect("the native close");
    assert!(unsafe { &*list }.native_closed());
    assert!(!unsafe { &*list }.recording_open());
    assert!(unsafe { &*list }.ready_for_execute().is_ok());
    match unsafe { &mut *list }.close_native().unwrap_err() {
        Error::Unsupported {
            step: Step::CommandListClose,
            shape: "console-list-already-closed",
        } => {}
        other => panic!("expected the already-closed refusal, got {other:?}"),
    }
    drop_proven(list);
}

#[test]
fn the_reset_is_host_observable() {
    let device = test_device();
    let (list, _allocator) = live_list(&device);
    // `DirectList::create` closes the list. Closing it again is what D3D12
    // rejects, so an `S_OK` here is the host's own proof that `new` reset it.
    // SAFETY: the list `live_list` made, alive until `drop_proven` below.
    let closed = unsafe {
        (&*list)
            .native()
            .expect("native list")
            .raw()
            .Close()
    };
    assert!(
        closed.is_ok(),
        "the reset must leave an open host list: {closed:?}"
    );
    drop_proven(list);
}

/// The write-end texture copy goes on the list that ends the write: a
/// compute list passes the kind check like a direct one (both stop later,
/// here on the fixture's missing native list); a kind word that names
/// neither is refused by name. The buffer copy stays direct-only.
#[test]
fn the_write_end_texture_copy_takes_a_direct_or_a_compute_list() {
    use super::readback_write_end::{LIST_KIND, NOT_RECORDING};
    let texture = 0x7740_0000usize as *mut std::ffi::c_void;
    let record = |kind_word| {
        let list = console_list(kind_word);
        // SAFETY: a fixture list (its first word is the table) and a pointer
        // no refusal before the child lookup reads.
        let texture_copy = unsafe { super::record_write_end_copy(&list as *const ConsoleList as *mut _, texture) };
        let buffer_copy = unsafe { super::record_write_end_buffer_copy(&list as *const ConsoleList as *mut _, texture) };
        (texture_copy, buffer_copy)
    };
    assert_eq!(record(0), (Err(NOT_RECORDING), Err(NOT_RECORDING)), "direct");
    assert_eq!(record(2), (Err(NOT_RECORDING), Err(LIST_KIND)), "compute: the texture copy is taken");
    assert_eq!(record(1), (Err(LIST_KIND), Err(LIST_KIND)), "no list kind");
    // A hooked producer's Dispatch copy: the same list arms.
    let produced = |kind_word| {
        let list = console_list(kind_word);
        // SAFETY: as above.
        unsafe { super::record_produced_copy(&list as *const ConsoleList as *mut _, texture) }
    };
    assert_eq!((produced(0), produced(2), produced(1)), (Err(NOT_RECORDING), Err(NOT_RECORDING), Err(LIST_KIND)));
}
