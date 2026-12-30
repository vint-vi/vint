//! Uploads and engine submissions through the engine's own way in: the slot
//! the title calls (`ExecuteCommandLists2X`) on a real direct and a real
//! compute console queue, with the labels and the upload wait the product
//! issues. Nothing of the queues' order is written by hand here.

use std::sync::Arc;
use std::time::{Duration, Instant};

use enginehook_core::timeline::ROOM;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12Fence, ID3D12Resource, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ,
};

use super::{create, create_compute, execute_command_lists_2x, ComputeOrder, ConsoleQueue, FrameOrder, QueueOrder, RetireClocks};
use crate::command::{Allocator, AllocatorRef};
use crate::console::labels::tests::registered_device;
use crate::console::list::{try_create, ConsoleList, ListKind};
use crate::frame::FrameHost;
use crate::object::{This, S_OK};
use crate::queue::{Compute, ComputeQueue, Direct, DirectQueue};
use crate::resource::buffer::committed_buffer;
use crate::resource::upload::{Class, Engine as Route, Region, Uploader};

/// The frame token every direct submission of these tests proves.
const TOKEN: u64 = 0x77;

/// One uploader, the title's direct queue and one of its compute queues.
struct Engine {
    device: &'static ID3D12Device,
    up: Uploader,
    host: Arc<FrameHost>,
    direct: *mut ConsoleQueue,
    compute: *mut ConsoleQueue,
}

impl Engine {
    fn new() -> Self {
        let device = registered_device();
        let direct = Arc::new(DirectQueue::create(device).unwrap());
        let up = Uploader::new(device, &direct).unwrap();
        let host = Arc::new(FrameHost::new(device, &direct).unwrap());
        let order = Arc::new(QueueOrder::new(Arc::clone(&host)));
        order.bind_uploads(Arc::clone(up.timeline())).unwrap();
        host.token_opened(TOKEN).unwrap();
        let clocks = Arc::clone(order.clocks());
        let compute = Arc::new(ComputeQueue::create(device).unwrap());
        let compute_order = ComputeOrder::create(&compute, device, Arc::clone(&clocks)).unwrap();
        let compute = create_compute(compute, Arc::new(compute_order));
        let direct = create(direct, order as Arc<dyn FrameOrder>, clocks);
        Engine { device, up, host, direct, compute }
    }

    fn submit_direct(&self, list: &List) {
        let entry: This = list.list.cast();
        assert_eq!(execute_command_lists_2x(self.direct.cast(), 1, &entry, TOKEN, 0), S_OK);
    }

    fn submit_compute(&self, list: &List) {
        let entry: This = list.list.cast();
        assert_eq!(execute_command_lists_2x(self.compute.cast(), 1, &entry, TOKEN, 0), S_OK);
    }

    /// Whether the direct queue finished its first `count` submissions in time.
    fn direct_done(&self, count: u64) -> bool {
        self.direct_has(count, 5_000)
    }

    fn direct_has(&self, count: u64, ms: u32) -> bool {
        self.host.timeline().wait_for(count * ROOM, ms).is_ok()
    }

    fn compute_done(&self, count: u64) -> bool {
        // SAFETY: the box lives as long as `self`.
        unsafe { &*self.compute }.compute_reached_for_test(count * ROOM)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: made by `create`/`create_compute`, dropped once; the tests
        // drained the queues.
        unsafe {
            drop(Box::from_raw(self.direct));
            drop(Box::from_raw(self.compute));
        }
    }
}

/// A console list with the allocator it records on.
struct List {
    list: *mut ConsoleList,
    _direct: Option<Allocator<Direct>>,
    _compute: Option<Allocator<Compute>>,
}

impl List {
    fn direct(device: &ID3D12Device) -> Self {
        let allocator = Allocator::<Direct>::create(device).unwrap();
        Self { list: open(device, ListKind::Direct, allocator.raw().as_raw()), _direct: Some(allocator), _compute: None }
    }

    fn compute(device: &ID3D12Device) -> Self {
        let allocator = Allocator::<Compute>::create(device).unwrap();
        Self { list: open(device, ListKind::Compute, allocator.raw().as_raw()), _direct: None, _compute: Some(allocator) }
    }

    fn console(&self) -> &ConsoleList {
        // SAFETY: the box lives as long as `self`.
        unsafe { &*self.list }
    }

    /// The list writes `label` = `value` when it ran.
    fn writes(self, label: u8, value: u64) -> Self {
        self.console().record_label(|sync| sync.record_write(label, value)).unwrap();
        self
    }

    /// The list runs once `label` reached `value`.
    fn waits(self, label: u8, value: u64) -> Self {
        self.console().record_label(|sync| sync.record_wait(label, value)).unwrap();
        self
    }

    /// The list copies the first `size` bytes of `from` to `to`.
    fn copies(self, from: &ID3D12Resource, to: &ID3D12Resource, size: u64) -> Self {
        // SAFETY: an open direct list; both buffers outlive its execution.
        unsafe { self.console().native().unwrap().raw().CopyBufferRegion(to, 0, from, 0, size) };
        self
    }
}

fn open(device: &ID3D12Device, kind: ListKind, allocator: *mut std::ffi::c_void) -> *mut ConsoleList {
    // SAFETY: a live allocator the `List` keeps for as long as the list.
    let allocator = unsafe { AllocatorRef::from_raw(allocator) };
    try_create(std::ptr::from_ref(device), kind, Some(allocator)).unwrap()
}

impl Drop for List {
    fn drop(&mut self) {
        // SAFETY: made by `open`, dropped once; the tests waited for its run.
        unsafe {
            (*self.list).retire_after_fence();
            drop(Box::from_raw(self.list));
        }
    }
}

/// A `COMMON` buffer on the card's memory and a readback one, of `size` bytes.
fn buffers(device: &ID3D12Device, size: u64) -> (ID3D12Resource, ID3D12Resource) {
    let make = |heap, state| committed_buffer(device, heap, state, size, D3D12_RESOURCE_FLAG_NONE).unwrap();
    (make(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON), make(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST))
}

/// Records an upload of `size` bytes `fill` over the start of `into`.
fn overwrite(up: &Uploader, into: &ID3D12Resource, size: u64, fill: u8) -> u64 {
    let mut lease = up.lease_for(into, Region::bytes(0, size), crate::resource::upload::Class::Visible);
    let mut slice = lease.alloc(size, 512).unwrap();
    slice.bytes_mut().fill(fill);
    let from = slice.resource().clone();
    let at = slice.offset();
    up.record_overwrite(lease, |list| {
        // SAFETY: an open list; the lease keeps the staging and the test the
        // buffer until the fence.
        unsafe { list.raw().CopyBufferRegion(into, 0, &from, at, size) };
        Ok(None)
    })
    .unwrap()
}

fn bytes(readback: &ID3D12Resource, size: usize) -> Vec<u8> {
    let mut at = std::ptr::null_mut();
    // SAFETY: a mappable readback buffer of at least `size` bytes, whose
    // copy completed.
    unsafe {
        readback.Map(0, None, Some(&mut at)).unwrap();
        let out = std::slice::from_raw_parts(at.cast::<u8>(), size).to_vec();
        readback.Unmap(0, None);
        out
    }
}

/// The circle once seen in a run: a compute submission waits a label that only
/// a later direct submission writes; an upload over
/// live content is recorded after it; the direct submission waits that
/// upload, then writes the label. An upload queue that waited for the
/// compute submission (or for anything the engine still has to send) would
/// hold all three for ever. Every one of them ends, and the direct
/// submission reads the new content.
#[test]
fn an_upload_between_a_waiting_compute_submission_and_its_writer_never_closes_a_circle() {
    const LABEL: u8 = 110;
    const SIZE: u64 = 4096;
    let engine = Engine::new();
    let (buffer, readback) = buffers(engine.device, SIZE);

    let consumer = List::compute(engine.device).waits(LABEL, 3);
    engine.submit_compute(&consumer);
    assert_eq!(engine.up.in_flight(), 0, "no upload yet: nothing of it was sent");

    let upload = overwrite(&engine.up, &buffer, SIZE, 0x5A);
    let producer = List::direct(engine.device).copies(&buffer, &readback, SIZE).writes(LABEL, 3);
    engine.submit_direct(&producer);
    assert!(engine.up.signalled() >= engine.up.proof_of(upload).1, "the submission sent the upload it may read");

    assert!(engine.direct_done(1), "the direct submission passes its upload wait");
    assert!(engine.compute_done(1), "the compute submission passes its label: no circle");
    assert_eq!(bytes(&readback, SIZE as usize), vec![0x5A; SIZE as usize]);
}

/// The circle an upload on the title's own direct queue could close: a direct
/// submission waits a label that a later compute submission writes, and that
/// one waits an upload recorded between the two. Put behind the direct
/// submission the upload would hold all three for ever; it goes to the queue
/// in front of what the timeline still holds. All end, the compute submission
/// after the upload, the direct one after the label.
#[test]
fn an_upload_on_the_direct_queue_passes_a_direct_submission_that_waits_for_its_reader() {
    const LABELS: (u8, u8) = (114, 115);
    const SIZE: u64 = 4096;
    let engine = Engine::new();
    let (buffer, readback) = buffers(engine.device, SIZE);

    let waiter = List::direct(engine.device).waits(LABELS.0, 1).copies(&buffer, &readback, SIZE);
    engine.submit_direct(&waiter);
    assert!(!engine.direct_has(1, 50), "nobody has written its label");

    let upload = overwrite(&engine.up, &buffer, SIZE, 0x6B);
    assert_ne!(upload & enginehook_contract::proof::DIRECT_ROUTE, 0, "the direct route's");
    let reader = List::compute(engine.device).writes(LABELS.0, 1).writes(LABELS.1, 1);
    engine.submit_compute(&reader);

    assert!(engine.direct_done(1), "the direct submission passes its label: no circle");
    assert!(engine.compute_done(1) && engine.up.reached(upload));
    assert_eq!(bytes(&readback, SIZE as usize), vec![0x6B; SIZE as usize]);
}

/// The same circles where every upload runs on the direct queue
/// (`queue_layout`): the queue is handed no wait for itself.
#[test]
fn no_circle_closes_where_the_copies_run_on_the_direct_queue_too() {
    use crate::resource::queue_layout::{CopyQueueAsked, FORCED};
    FORCED.set(Some(CopyQueueAsked::Direct));
    an_upload_between_a_waiting_compute_submission_and_its_writer_never_closes_a_circle();
    an_upload_on_the_direct_queue_passes_a_direct_submission_that_waits_for_its_reader();
    uploads_before_every_submission_of_two_queues_that_wait_for_each_other_all_end();
    FORCED.set(None);
}

/// An upload on the direct queue behind work that still runs there: a compute
/// submission that may read it waits on the GPU, a copy of something else
/// does not.
#[test]
fn a_compute_submission_waits_for_an_upload_behind_running_direct_work_and_a_copy_does_not() {
    const LABELS: (u8, u8) = (116, 117);
    const SIZE: u64 = 256;
    let engine = Engine::new();
    let (buffer, _) = buffers(engine.device, SIZE);
    // SAFETY: a plain fence create on a live device.
    let gate: ID3D12Fence = unsafe { engine.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let _release = crate::test_gpu_release::GpuWaitRelease::new(engine.device).wait(&gate, 1).queue(engine.up.timeline().queue_for_test(Route::Direct));
    engine.up.timeline().hold_for_test(Route::Direct, &gate, 1);

    let upload = overwrite(&engine.up, &buffer, SIZE, 1);
    let reader = List::compute(engine.device).writes(LABELS.0, 1);
    engine.submit_compute(&reader);
    let other = engine.up.record(engine.up.lease(Class::Streamed).on(Route::Copy), |_| Ok(None)).unwrap();
    engine.up.flush().unwrap();
    engine.up.wait_copy(other, 5_000).unwrap();
    assert!(!engine.compute_done(1) && !engine.up.reached(upload));

    let writer = List::direct(engine.device).writes(LABELS.1, 1);
    engine.submit_direct(&writer);
    // SAFETY: a live fence, raised from the CPU.
    unsafe { gate.Signal(1) }.unwrap();
    assert!(engine.direct_done(1) && engine.up.reached(upload), "the upload ran in front of the submission");
    engine.up.wait_copy(upload, 5_000).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !engine.compute_done(1) {
        assert!(Instant::now() < until, "the compute submission ends after the upload");
        std::thread::yield_now();
    }
}

/// The same with the roles of the engine queues turned round, many times and
/// with an upload before each submission: neither queue's upload wait ever
/// holds the other's label.
#[test]
fn uploads_before_every_submission_of_two_queues_that_wait_for_each_other_all_end() {
    const LABELS: (u8, u8) = (111, 112);
    const SIZE: u64 = 256;
    const ROUNDS: u64 = 24;
    let engine = Engine::new();
    let (buffer, readback) = buffers(engine.device, SIZE);
    let mut lists = Vec::new();
    for round in 1..=ROUNDS {
        // The reader first: its label is written by a list not sent yet.
        overwrite(&engine.up, &buffer, SIZE, round as u8);
        lists.push(List::compute(engine.device).waits(LABELS.0, round).writes(LABELS.1, round));
        engine.submit_compute(lists.last().unwrap());
        overwrite(&engine.up, &buffer, SIZE, 0x80 | round as u8);
        // A wait is recorded before the list's own write (a later one cuts it).
        let writer = List::direct(engine.device);
        let writer = if round > 1 { writer.waits(LABELS.1, round - 1) } else { writer };
        lists.push(writer.copies(&buffer, &readback, SIZE).writes(LABELS.0, round));
        engine.submit_direct(lists.last().unwrap());
    }
    let started = Instant::now();
    assert!(engine.direct_done(ROUNDS), "every direct submission ends");
    assert!(engine.compute_done(ROUNDS), "every compute submission ends");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(bytes(&readback, SIZE as usize), vec![0x80 | ROUNDS as u8; SIZE as usize]);
}

/// A pool list as the title uses it: opened by its `ResetX` slot on a console
/// allocator, closed by its `Close` slot.
struct Pool {
    list: *mut ConsoleList,
    title: *mut crate::console::allocator::ConsoleAllocator,
}

impl Pool {
    fn compute(engine: &Engine) -> Self {
        Self::of(engine, ListKind::Compute, 2)
    }

    fn direct(engine: &Engine) -> Self {
        Self::of(engine, ListKind::Direct, 0)
    }

    fn of(engine: &Engine, kind: ListKind, title_type: u32) -> Self {
        use crate::console::allocator::{create, Natives};
        let info = crate::device::DeviceInfo::from_device(engine.device).unwrap();
        let memory = Arc::new(crate::resource::alloc::Allocator::new(engine.device.clone(), &info, Default::default()).unwrap());
        // SAFETY: the box lives as long as `engine`.
        let clocks = Arc::clone(unsafe { &(*engine.compute).clocks });
        let title = create(&Natives::new(engine.device, &clocks), &memory, &Arc::default(), title_type).unwrap();
        Self { list: crate::console::list::try_create_pool(engine.device, kind).unwrap(), title }
    }

    fn slot(&self, offset: usize) -> *const std::ffi::c_void {
        // SAFETY: a live console list starts with its table's address.
        unsafe { *(*self.list.cast::<*const *const std::ffi::c_void>()).add(offset / 8) }
    }

    fn reset(&self) {
        type ResetX = extern "system" fn(This, This, This, usize) -> crate::object::HRESULT;
        // SAFETY: the table's `ResetX` slot.
        let reset: ResetX = unsafe { std::mem::transmute(self.slot(0x458)) };
        assert_eq!(reset(self.list.cast(), self.title.cast(), std::ptr::null(), 0), S_OK);
    }

    fn close(&self) {
        // SAFETY: the table's `Close` slot.
        let close: extern "system" fn(This) -> crate::object::HRESULT = unsafe { std::mem::transmute(self.slot(0x48)) };
        assert_eq!(close(self.list.cast()), S_OK);
    }

    fn copies(&self, from: &ID3D12Resource, to: &ID3D12Resource, at: u64) {
        // SAFETY: an open list; both buffers outlive its execution.
        unsafe { (*self.list).native().unwrap().raw().CopyBufferRegion(to, at, from, at, 4) };
    }

    fn submit(&self, engine: &Engine) {
        let entry: This = self.list.cast();
        assert_eq!(execute_command_lists_2x(engine.compute.cast(), 1, &entry, TOKEN, 0), S_OK);
    }
}

/// The title opens a list again right after its submission. While that
/// submission waits on the CPU for its label, the list records on another
/// native list: the held one reaches the queue closed and as it was.
#[test]
fn a_list_opened_again_while_its_submission_is_held_leaves_that_submission_whole() {
    const LABEL: u8 = 113;
    const ROUNDS: u64 = 6;
    let engine = Engine::new();
    let from = committed_buffer(engine.device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 64, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let mut at = std::ptr::null_mut();
    // SAFETY: a mappable upload buffer of 64 bytes.
    unsafe {
        from.Map(0, None, Some(&mut at)).unwrap();
        std::slice::from_raw_parts_mut(at.cast::<u8>(), 64).fill(0x5A);
        from.Unmap(0, None);
    }
    let (_, readback) = buffers(engine.device, 64);
    let list = Pool::compute(&engine);
    let mut writers = Vec::new();
    for round in 0..ROUNDS {
        list.reset();
        // SAFETY: a live box.
        unsafe { &*list.list }.record_label(|sync| sync.record_wait(LABEL, round + 1)).unwrap();
        list.copies(&from, &readback, 8 * round);
        list.close();
        list.submit(&engine);
        // Open again, its submission still held.
        list.reset();
        writers.push(List::direct(engine.device).writes(LABEL, round + 1));
        engine.submit_direct(writers.last().unwrap());
        list.copies(&from, &readback, 8 * round + 4);
        list.close();
        list.submit(&engine);
    }
    assert!(engine.direct_done(ROUNDS));
    assert!(engine.compute_done(2 * ROUNDS), "both recordings of every round ran");
    assert_eq!(bytes(&readback, 48), vec![0x5A; 48]);
    // SAFETY: the box made above; its submissions completed.
    unsafe {
        (*list.list).retire_after_fence();
        drop(Box::from_raw(list.list));
    }
    assert_eq!(crate::object::release_boxed::<crate::console::allocator::ConsoleAllocator>(list.title.cast_const().cast()), 0);
}

thread_local! {
    /// What the title's ring of this test's thread holds next.
    static RING: std::cell::Cell<Option<super::NextGroup>> = const { std::cell::Cell::new(None) };
}

fn ring(_: This, _: &[This]) -> super::Look {
    RING.get().map_or(super::Look::None, super::Look::Next)
}

/// Two groups of the title in a row, the second a short one that stands in the
/// ring: it is submitted with the first, the title's own call for it submits
/// nothing more, and its lists are opened again after that. A compute
/// submission waits for the label the short group writes.
#[test]
fn a_short_group_in_the_ring_goes_with_the_one_before_it() {
    const LABEL: u8 = 118;
    const ROUNDS: u64 = 6;
    // Another test of the process may have bound it: the same reader.
    let _ = super::bind_look_ahead(ring);
    let engine = Engine::new();
    let from = committed_buffer(engine.device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 64, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let mut at = std::ptr::null_mut();
    // SAFETY: a mappable upload buffer of 64 bytes.
    unsafe {
        from.Map(0, None, Some(&mut at)).unwrap();
        std::slice::from_raw_parts_mut(at.cast::<u8>(), 64).fill(0x5A);
        from.Unmap(0, None);
    }
    let (_, readback) = buffers(engine.device, 64);
    let (first, short) = (Pool::direct(&engine), Pool::direct(&engine));
    let submit = |list: &Pool| {
        let entry: This = list.list.cast();
        assert_eq!(execute_command_lists_2x(engine.direct.cast(), 1, &entry, TOKEN, 3), S_OK);
    };
    // SAFETY: live boxes.
    let value = |list: &Pool| super::submission::Submitted::submitted_value(unsafe { &*list.list });
    let mut readers = Vec::new();
    for round in 0..ROUNDS {
        for (list, at) in [(&first, 8 * round), (&short, 8 * round + 4)] {
            list.reset();
            list.copies(&from, &readback, at);
        }
        // SAFETY: a live box.
        unsafe { &*short.list }.record_label(|sync| sync.record_write(LABEL, round + 1)).unwrap();
        first.close();
        short.close();
        readers.push(List::compute(engine.device).waits(LABEL, round + 1));
        engine.submit_compute(readers.last().unwrap());
        RING.set(super::NextGroup::new(&[short.list.cast()]));
        submit(&first);
        RING.set(None);
        assert_ne!(value(&first), 0);
        assert_eq!(value(&first), value(&short), "one submission for both");
        assert!(engine.direct_done(round + 1) && engine.compute_done(round + 1), "the label comes with it");
        submit(&short);
        assert_eq!(value(&short), (round + 1) * ROOM, "its own call adds none");
    }
    assert_eq!(bytes(&readback, 48), vec![0x5A; 48]);
    // The same groups with a barrier that needs an execute of its own: the
    // short one goes by its own call; opened again it joins as before.
    for (unsynced, value_of_short) in [([true, false], (ROUNDS + 2) * ROOM), ([false, true], (ROUNDS + 3) * ROOM)] {
        for list in [&first, &short] {
            list.reset();
            list.copies(&from, &readback, 0);
        }
        // SAFETY: a live box.
        unsafe { &*short.list }.note_unsynced(unsynced);
        first.close();
        short.close();
        RING.set(super::NextGroup::new(&[short.list.cast()]));
        submit(&first);
        RING.set(None);
        let joined = value(&short) != 0;
        assert_eq!(joined, !unsynced[0]);
        submit(&short);
        assert_eq!(value(&short), value_of_short);
    }
    assert!(engine.direct_done(ROUNDS + 3));
    for list in [first, short] {
        // SAFETY: the box made above; its submissions completed.
        unsafe {
            (*list.list).retire_after_fence();
            drop(Box::from_raw(list.list));
        }
        assert_eq!(crate::object::release_boxed::<crate::console::allocator::ConsoleAllocator>(list.title.cast_const().cast()), 0);
    }
}
