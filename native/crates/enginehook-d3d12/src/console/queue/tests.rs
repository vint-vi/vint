//! The console queue's tests: table, offsets, slots, IID gate, the boxed
//! release, the submission decisions, the close-once, reuse and retirement
//! rules, and the frame-order proof. Device-free: nothing here creates a D3D12
//! queue, so a submission stops before `Queue::execute` and every host
//! operation is proved through [`Submitted`] and [`FrameOrder`], the seams the
//! wrapper uses.

use super::*;
use crate::fence::{FenceTimeline, Submit};
use crate::frame::FrameHost;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;

type Query = extern "system" fn(This, *const Iid, *mut This) -> HRESULT;

/// A table entry as the host calls it, addressed by the byte offset.
fn entry(offset: usize) -> *const () {
    TABLE.0[offset / 8]
}

/// The queue slots without a call site.
const UNREACHED: [usize; 5] = [0x50, 0x88, 0xf8, 0x110, 0x128];

/// A foreign COM object: the object base over a table this file does not own,
/// which is what a submitted entry that is not one of our console lists is.
static FOREIGN: Table<3> = Table(object::missing_table::<0, 3>());

fn foreign() -> This {
    Box::into_raw(Box::new(Object::new(&FOREIGN))).cast()
}

fn drop_foreign(this: This) {
    drop(unsafe { Box::from_raw(this.cast_mut().cast::<Object>()) });
}

#[test]
fn the_table_is_the_console_queue_layout() {
    assert_eq!(object::slots(&TABLE), QUEUE_SLOTS);
    assert_eq!(QUEUE_SLOTS, 38, "the console queue's own table");
    assert!(slot::EXECUTE_X / 8 < QUEUE_SLOTS);
    for offset in [
        slot::RELEASE,
        slot::SIGNAL,
        slot::TIMESTAMP_FREQUENCY,
        slot::SUSPEND_X,
        slot::RESUME_X,
        slot::PRESENT_X,
        slot::EXECUTE_X,
    ] {
        assert!(!entry(offset).is_null(), "slot {offset:#x}");
        assert_eq!(offset % 8, 0, "slot {offset:#x} is a table index");
    }
    assert_eq!(entry(slot::SIGNAL), signal as *const ());
    assert_eq!(
        entry(slot::TIMESTAMP_FREQUENCY),
        timestamp_frequency as *const ()
    );
    assert_eq!(entry(slot::SUSPEND_X), suspend_x as *const ());
    assert_eq!(entry(slot::RESUME_X), resume_x as *const ());
    assert_eq!(entry(slot::PRESENT_X), present_x as *const ());
    assert_eq!(
        entry(slot::EXECUTE_X),
        execute_command_lists_2x as *const ()
    );
}

#[test]
fn the_queue_iid_is_the_titles_bytes() {
    assert_eq!(
        QUEUE_IID,
        [
            0xa6, 0x70, 0xc8, 0x0e, 0x7e, 0x5d, 0x22, 0x4c, 0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76,
            0x16, 0xed
        ]
    );
    assert_eq!(
        object::guid_text(&QUEUE_IID),
        "0ec870a6-5d7e-4c22-8cfc-5baae07616ed"
    );
}

#[test]
fn query_interface_serves_the_queue_and_iunknown_only() {
    let foreign = object::guid(0, 1, 2, [3; 8]);
    for iid in [
        crate::console::list::LIST_IID,
        crate::console::device::DEVICE_IID,
        foreign,
        [0; 16],
    ] {
        assert!(
            !object::is(&iid, &QUEUE_IIDS),
            "{}",
            object::guid_text(&iid)
        );
    }
    assert!(object::is(&object::IUNKNOWN, &QUEUE_IIDS));
    assert!(object::is(&QUEUE_IID, &QUEUE_IIDS));
    let query: Query = unsafe { std::mem::transmute_copy(&entry(0)) };
    let mut out: This = std::ptr::null();
    // The slot is `extern "system"`: a stop cannot unwind out of it, so the
    // test drives the `object::query` it calls.
    let _ = query;
    let text = object::stop_text(|| object::query(std::ptr::null(), &foreign, None, &mut out));
    assert!(text.contains("object-interface-unported"), "{text}");
}

#[test]
fn the_release_slot_frees_the_console_queue_box() {
    assert_eq!(
        entry(slot::RELEASE),
        object::release_boxed::<ConsoleQueue> as *const ()
    );
}

#[test]
fn the_unreached_slots_are_the_object_bases_e_notimpl() {
    let base: [*const (); QUEUE_SLOTS] = object::missing_table::<0, QUEUE_SLOTS>();
    for offset in UNREACHED {
        assert_eq!(entry(offset), base[offset / 8], "slot {offset:#x}");
    }
}

#[test]
fn the_submission_arguments_are_decided_before_any_host_work() {
    assert!(submit_shape(1, 1 as *const This, 7, EXECUTE_FLAGS_BATCH).is_ok());
    assert!(submit_shape(1, 1 as *const This, 7, EXECUTE_FLAGS_SINGLE).is_ok());
    for (count, lists, token, flags, shape) in [
        (1u32, 1usize, 0u64, 3u32, "submit-token"),
        (0, 1, 7, 3, "empty-execute"),
        (1, 0, 7, 3, "submit-lists"),
        (super::submission::SUBMIT_LISTS as u32 + 1, 1, 7, 3, "submit-count"),
        (1, 1, 7, 1, "execute-flags"),
        (1, 1, 7, 7, "execute-flags"),
    ] {
        let error = submit_shape(count, lists as *const This, token, flags).unwrap_err();
        assert_eq!(shape_of(&error), shape);
    }
}

/// The name a refusal carries.
fn shape_of(error: &Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } | Error::NullResource { shape, .. } => shape,
        other => other.name(),
    }
}

/// The frame order as a test sees it: every call counted, no fence.
struct CountingOrder {
    submits: AtomicUsize,
    proofs: AtomicUsize,
    presents: AtomicUsize,
}

impl CountingOrder {
    fn new() -> Self {
        CountingOrder {
            submits: AtomicUsize::new(0),
            proofs: AtomicUsize::new(0),
            presents: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.submits.load(Ordering::SeqCst)
            + self.proofs.load(Ordering::SeqCst)
            + self.presents.load(Ordering::SeqCst)
    }
}

impl FrameOrder for CountingOrder {
    fn submit(&self, _work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        self.submits.fetch_add(1, Ordering::SeqCst);
        booked(7);
        Ok(7)
    }

    fn submitted(&self, _token: u64, _value: u64) -> Result<()> {
        self.proofs.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn presented(&self, _token: u64, _value: u64) -> Result<()> {
        self.presents.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// A submitted list whose close, submission value and handle are test
/// doubles. Each list owns its own counters, so a batch's per-list work is
/// proved exactly rather than as a sum.
struct Counted {
    submitted: u64,
    sealed: bool,
    faulted: bool,
    handle_fails: bool,
    close_fails: bool,
    closes: &'static AtomicUsize,
}

impl Counted {
    fn new(submitted: u64, closes: &'static AtomicUsize) -> Self {
        Counted {
            submitted,
            sealed: false,
            faulted: false,
            handle_fails: false,
            close_fails: false,
            closes,
        }
    }
}

impl Submitted for Counted {
    fn faulted(&self) -> bool {
        self.faulted
    }

    fn sealed(&self) -> bool {
        self.sealed
    }

    fn handle(&self, _part: usize) -> Result<ID3D12CommandList> {
        if self.handle_fails {
            return Err(named("console-list-native-missing"));
        }
        // No device here: the handle step is proved by its refusal.
        Err(named("console-list-native-missing"))
    }

    fn close_for_submission(&mut self) -> Result<()> {
        self.closes.fetch_add(1, Ordering::SeqCst);
        if self.close_fails {
            return Err(named("list-close"));
        }
        Ok(())
    }

    fn ready(&self) -> Result<()> {
        if self.faulted {
            return Err(named("console-list-faulted"));
        }
        Ok(())
    }

    fn submitted_value(&self) -> u64 {
        self.submitted
    }

    fn mark_submitted(&mut self, value: u64) {
        self.submitted = value;
    }
}

#[test]
fn a_refused_batch_reaches_neither_the_order_nor_the_queue() {
    let other = foreign();
    let one = [other];
    let two = [other, other];
    let null = [std::ptr::null()];
    // (count, array, token, flags, the shape the batch stops with)
    let cases: [(u32, *const This, u64, u32, &str); 6] = [
        (1, one.as_ptr(), 0, EXECUTE_FLAGS_BATCH, "submit-token"),
        (0, one.as_ptr(), 5, EXECUTE_FLAGS_BATCH, "empty-execute"),
        (1, std::ptr::null(), 5, EXECUTE_FLAGS_BATCH, "submit-lists"),
        (1, one.as_ptr(), 5, 7, "execute-flags"),
        (1, one.as_ptr(), 5, EXECUTE_FLAGS_BATCH, "foreign-list"),
        (2, two.as_ptr(), 5, EXECUTE_FLAGS_BATCH, "duplicate-list"),
    ];
    for (count, lists, token, flags, shape) in cases {
        let order = CountingOrder::new();
        let error = run_submission(&order, &ahead::Ahead::default(), &|_| Look::None, count, lists, token, flags).unwrap_err();
        assert_eq!(shape_of(&error), shape);
        assert_eq!(order.calls(), 0, "{shape}: the order saw no value or proof");
    }
    // A one-entry batch whose only list is null is its own case.
    let order = CountingOrder::new();
    let error = run_submission(&order, &ahead::Ahead::default(), &|_| Look::None, 1, null.as_ptr(), 5, EXECUTE_FLAGS_BATCH).unwrap_err();
    assert_eq!(shape_of(&error), "null-list");
    assert_eq!(order.calls(), 0);
    drop_foreign(other);
}

#[test]
fn a_submission_closes_each_list_exactly_once() {
    static CLOSES_A: AtomicUsize = AtomicUsize::new(0);
    static CLOSES_B: AtomicUsize = AtomicUsize::new(0);
    CLOSES_A.store(0, Ordering::SeqCst);
    CLOSES_B.store(0, Ordering::SeqCst);
    let mut first = Counted::new(0, &CLOSES_A);
    let mut second = Counted::new(0, &CLOSES_B);
    {
        let mut batch: Vec<&mut dyn Submitted> = vec![&mut first, &mut second];
        close_all(&mut batch).unwrap();
    }
    // Each list is closed once, not twice: the batch ran one close for each
    // list and nothing else.
    assert_eq!(CLOSES_A.load(Ordering::SeqCst), 1, "the first list, once");
    assert_eq!(CLOSES_B.load(Ordering::SeqCst), 1, "the second list, once");
}

#[test]
fn a_refused_close_stops_the_batch_before_the_next_list() {
    static CLOSES_A: AtomicUsize = AtomicUsize::new(0);
    static CLOSES_B: AtomicUsize = AtomicUsize::new(0);
    CLOSES_A.store(0, Ordering::SeqCst);
    CLOSES_B.store(0, Ordering::SeqCst);
    let mut first = Counted::new(0, &CLOSES_A);
    first.close_fails = true;
    let mut second = Counted::new(0, &CLOSES_B);
    {
        let mut batch: Vec<&mut dyn Submitted> = vec![&mut first, &mut second];
        let error = close_all(&mut batch).unwrap_err();
        assert_eq!(shape_of(&error), "list-close");
    }
    assert_eq!(
        CLOSES_A.load(Ordering::SeqCst),
        1,
        "the refused close ran once"
    );
    assert_eq!(
        CLOSES_B.load(Ordering::SeqCst),
        0,
        "the next list is untouched"
    );
}

#[test]
fn a_handle_failure_closes_no_list_and_reaches_no_order() {
    static CLOSES: AtomicUsize = AtomicUsize::new(0);
    CLOSES.store(0, Ordering::SeqCst);
    let order = CountingOrder::new();
    let mut list = Counted::new(0, &CLOSES);
    list.handle_fails = true;
    let error = {
        let mut batch: Vec<&mut dyn Submitted> = vec![&mut list];
        submit_batch(&order, &mut batch, 9).unwrap_err()
    };
    // Handles are resolved before any close: a handle failure leaves no list
    // closed but unexecuted.
    assert_eq!(shape_of(&error), "console-list-native-missing");
    assert_eq!(CLOSES.load(Ordering::SeqCst), 0, "nothing was closed");
    assert_eq!(order.calls(), 0);
}

#[test]
fn a_list_submitted_since_its_reopen_is_refused() {
    static CLOSES: AtomicUsize = AtomicUsize::new(0);
    CLOSES.store(0, Ordering::SeqCst);
    let order = CountingOrder::new();
    // The list's frame fence value is still set: the frame begin did not
    // reopen it, so a second submit would record into a closed list.
    let mut list = Counted::new(8, &CLOSES);
    let error = {
        let mut batch: Vec<&mut dyn Submitted> = vec![&mut list];
        submit_batch(&order, &mut batch, 9).unwrap_err()
    };
    assert_eq!(shape_of(&error), "console-list-not-reopened");
    assert_eq!(CLOSES.load(Ordering::SeqCst), 0, "nothing was closed");
    assert_eq!(order.calls(), 0, "no value and no proof");
}

#[test]
fn a_sealed_frame_list_is_neither_closed_nor_gated_nor_marked() {
    // The engine re-executes its five sealed frame lists every frame: no
    // close, no reopen gate, no submission value.
    static CLOSES_SEALED: AtomicUsize = AtomicUsize::new(0);
    static CLOSES_POOL: AtomicUsize = AtomicUsize::new(0);
    CLOSES_SEALED.store(0, Ordering::SeqCst);
    CLOSES_POOL.store(0, Ordering::SeqCst);
    let mut sealed = Counted::new(0, &CLOSES_SEALED);
    sealed.sealed = true;
    let mut pool = Counted::new(0, &CLOSES_POOL);
    {
        let mut batch: Vec<&mut dyn Submitted> = vec![&mut sealed, &mut pool];
        gate_all(&batch).unwrap();
        close_all(&mut batch).unwrap();
        mark_all(&mut batch, 11);
        // A second frame: the sealed list passes the gate again; the pool list,
        // not reset by the title, is `console-list-not-reopened`.
        let error = gate_all(&batch).unwrap_err();
        assert_eq!(shape_of(&error), "console-list-not-reopened");
    }
    assert_eq!(CLOSES_SEALED.load(Ordering::SeqCst), 0, "a sealed list is never closed");
    assert_eq!(CLOSES_POOL.load(Ordering::SeqCst), 1, "the pool list, once");
    assert_eq!(sealed.submitted, 0, "a sealed list records no value");
    assert_eq!(pool.submitted, 11);
    let mut again: Vec<&mut dyn Submitted> = vec![&mut sealed];
    gate_all(&again).unwrap();
    close_all(&mut again).unwrap();
    assert_eq!(CLOSES_SEALED.load(Ordering::SeqCst), 0);
}

#[test]
fn a_faulted_list_never_executes() {
    static CLOSES: AtomicUsize = AtomicUsize::new(0);
    CLOSES.store(0, Ordering::SeqCst);
    let order = CountingOrder::new();
    let mut list = Counted::new(0, &CLOSES);
    list.faulted = true;
    let error = {
        let mut batch: Vec<&mut dyn Submitted> = vec![&mut list];
        submit_batch(&order, &mut batch, 9).unwrap_err()
    };
    assert_eq!(shape_of(&error), "console-list-faulted");
    assert_eq!(CLOSES.load(Ordering::SeqCst), 0);
    assert_eq!(order.calls(), 0);
}

/// The frame host's timeline without a device: one value order, completed as
/// soon as it is signalled.
struct FakeTimeline {
    last: Mutex<u64>,
    completed: AtomicU64,
}

impl FakeTimeline {
    fn new() -> Self {
        FakeTimeline {
            last: Mutex::new(0),
            completed: AtomicU64::new(0),
        }
    }
}

impl FenceTimeline for FakeTimeline {
    fn submit(&self, _work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        let mut last = self.last.lock().unwrap();
        let value = *last + 1;
        booked(value);
        *last = value;
        self.completed.store(value, Ordering::SeqCst);
        Ok(value)
    }

    fn completed(&self) -> Result<u64> {
        Ok(self.completed.load(Ordering::SeqCst))
    }

    fn wait_for(&self, _value: u64, _timeout_ms: u32) -> Result<()> {
        Ok(())
    }
}

#[test]
fn the_frame_order_checks_the_token_and_the_value() {
    let host = FrameHost::adopt(Arc::new(FakeTimeline::new()));
    let order: &dyn FrameOrder = &host;
    host.token_opened(0x99).unwrap();
    let value = order.signal_next().unwrap();
    assert_eq!(value, 1, "the frame host's own value");
    order.submitted(0x99, value).unwrap();
    // A later batch of the same frame and the present copy are further values.
    let copy = order.signal_next().unwrap();
    order.presented(0x99, copy).unwrap();
    assert_eq!(host.frames(), 1);

    // A zero value proves nothing, for a batch and for a present.
    let error = order.submitted(0x9b, 0).unwrap_err();
    assert_eq!(shape_of(&error), "frame-stale");
    let error = order.presented(0x9b, 0).unwrap_err();
    assert_eq!(shape_of(&error), "frame-present-unproven");
    // Nor does a zero token name a frame.
    let error = order.presented(0, 9).unwrap_err();
    assert_eq!(shape_of(&error), "frame-stale");
}

/// A timeline whose completed value the test moves, and that can lose the
/// device: signalled values complete only when the test says so.
struct ManualTimeline {
    last: Mutex<u64>,
    completed: AtomicU64,
    lost: std::sync::atomic::AtomicBool,
}

impl ManualTimeline {
    fn new() -> Arc<Self> {
        Arc::new(ManualTimeline {
            last: Mutex::new(0),
            completed: AtomicU64::new(0),
            lost: std::sync::atomic::AtomicBool::new(false),
        })
    }
}

impl FenceTimeline for ManualTimeline {
    fn submit(&self, _work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        let mut last = self.last.lock().unwrap();
        let value = *last + 1;
        *last = value;
        booked(value);
        Ok(value)
    }

    fn completed(&self) -> Result<u64> {
        if self.lost.load(Ordering::SeqCst) {
            return Err(named("device-lost"));
        }
        Ok(self.completed.load(Ordering::SeqCst))
    }

    fn wait_for(&self, _value: u64, _timeout_ms: u32) -> Result<()> {
        Ok(())
    }
}

#[test]
fn the_queue_clock_tracks_the_newest_submission_and_the_fence_apart() {
    let timeline = ManualTimeline::new();
    let order = QueueOrder::new(Arc::new(FrameHost::adopt(timeline.clone())));
    assert_eq!(order.last_issued(), 0, "nothing submitted yet");
    assert_eq!(order.completed(), 0);

    let first = order.signal_next().unwrap();
    let second = order.signal_next().unwrap();
    assert_eq!((first, second), (1, 2));
    assert_eq!(order.last_issued(), 2, "a release now is behind value 2");
    assert_eq!(order.completed(), 0, "submitted is not completed");

    timeline.completed.store(1, Ordering::SeqCst);
    assert_eq!(order.completed(), 1);
    timeline.completed.store(2, Ordering::SeqCst);
    assert_eq!(order.completed(), 2);
}

#[test]
fn a_submission_is_recorded_before_its_work_can_run() {
    let order = QueueOrder::new(Arc::new(FrameHost::adopt(ManualTimeline::new())));
    let mut seen = 0;
    // A release racing the work already sees the value it is ordered at.
    let value = FrameOrder::submit(&order, &Submit::Signal, &mut |_| seen = order.last_issued()).unwrap();
    assert_eq!((value, seen), (1, 1));
}

#[test]
fn a_lost_device_never_makes_the_queue_look_further_along() {
    let timeline = ManualTimeline::new();
    let order = QueueOrder::new(Arc::new(FrameHost::adopt(timeline.clone())));
    order.signal_next().unwrap();
    order.signal_next().unwrap();
    timeline.completed.store(1, Ordering::SeqCst);
    assert_eq!(order.completed(), 1);
    timeline.lost.store(true, Ordering::SeqCst);
    assert_eq!(order.completed(), 1, "the last value it proved, not 2 and not MAX");
}

#[test]
fn the_queue_order_delegates_the_checks_to_the_frame_host() {
    let host = Arc::new(FrameHost::adopt(ManualTimeline::new()));
    let order = QueueOrder::new(Arc::clone(&host));
    host.token_opened(0x99).unwrap();
    let value = order.signal_next().unwrap();
    FrameOrder::submitted(&order, 0x99, value).unwrap();
    FrameOrder::presented(&order, 0x99, value).unwrap();
    let error = FrameOrder::submitted(&order, 0x9a, 0).unwrap_err();
    assert_eq!(shape_of(&error), "frame-stale");
}
