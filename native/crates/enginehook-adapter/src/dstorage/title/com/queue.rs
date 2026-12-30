//! The queue `IDStorageQueueX1`: takes the engine's requests and statuses in
//! order and hands them to its worker at `Submit`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use enginehook_contract::proof::{Proof, ProofCell};
use enginehook_contract::refusal::{Refusal, Value, hex};
use enginehook_d3d12::machine::memory::live_objects;
use enginehook_telemetry::{count, timed};
use windows_sys::Win32::Foundation::HANDLE;

use super::factory::QueueDesc1;
use super::file::{File, file_release, our_file};
use super::room::{FullQueue, ROOM_SLICE_MS, ROOM_SLOW_MS, Room, room, room_busy};
use super::status::{Status, our_status, status_release};
use super::{E_INVALIDARG, E_NOINTERFACE, Guid, IUNKNOWN, QUEUE_X1, S_OK, Vtbl, iid_in, refuse};
use crate::dstorage::SEAM_READ;
use crate::dstorage::title::hooks::cpu_destination;
use crate::dstorage::title::request::{ConsoleRequest, Read, decode};

pub(super) const DESTINATION_UNPROVEN: Refusal = Refusal::new("dstorage-destination-unproven");

pub(super) const FOREIGN_FILE: Refusal = Refusal::new("dstorage-foreign-file");

pub(super) const FOREIGN_STATUS: Refusal = Refusal::new("dstorage-foreign-status");

pub(super) const QUEUE_CLOSED: Refusal = Refusal::new("dstorage-queue-closed");

pub(super) const SIGNAL_UNPORTED: Refusal = Refusal::new("dstorage-signal-unported");

pub(super) const SET_EVENT_UNPORTED: Refusal = Refusal::new("dstorage-set-event-unported");

pub(super) const CANCEL_UNPORTED: Refusal = Refusal::new("dstorage-cancel-unported");

pub(super) const ERROR_RECORD_UNPORTED: Refusal = Refusal::new("dstorage-error-record-unported");

pub(super) const QUERY_UNPORTED: Refusal = Refusal::new("dstorage-query-unported");

/// One enqueued command, in enqueue order. A `Read` and a `Status` hold one
/// reference on their object from enqueue until their batch ran
/// ([`release`]), so an engine `Release` in between frees nothing.
#[derive(Clone, Copy)]
pub enum Command {
    Read { read: Read, file: *const File },
    Status { status: *const Status, index: u32 },
    /// Stored loads (DirectStorage, GPU decompression) already enqueued:
    /// their proof gates every later status of the queue.
    Loaded { proof: Proof },
}

// SAFETY: the file and status pointers are objects of ours kept alive by the
// command's own reference; the destinations are engine memory written by one thread.
unsafe impl Send for Command {}

/// Drops the references `commands` took at enqueue, after their batch ran
/// (or with the queue, for a batch never submitted).
pub(in crate::dstorage::title) fn release(commands: &[Command]) {
    for command in commands {
        match *command {
            Command::Read { file, .. } => {
                file_release(file.cast_mut());
            }
            Command::Status { status, .. } => {
                status_release(status.cast_mut());
            }
            Command::Loaded { .. } => {}
        }
    }
}

pub(in crate::dstorage::title) struct Pending {
    pub(in crate::dstorage::title) commands: Vec<Command>,
    /// Command vectors of finished batches, reused by the next `Submit`.
    pub(in crate::dstorage::title) spares: Vec<Vec<Command>>,
    /// When the first command of `commands` was enqueued (watchdog clock).
    pub(in crate::dstorage::title) first_ms: u64,
    /// The title's entries in `commands` (requests and statuses): what the
    /// descriptor's `Capacity` counts. The seam's own `Loaded`
    /// commands are not DirectStorage entries and take no room.
    pub(in crate::dstorage::title) entries: usize,
    /// The title's entries of every submitted batch the queue's worker has
    /// not finished: they hold their room until their batch completed (an enqueue on a
    /// full queue waits until a submitted entry completes).
    pub(in crate::dstorage::title) in_flight: usize,
}

#[repr(C)]
pub struct Queue {
    vtbl: &'static Vtbl<14>,
    refs: AtomicU32,
    pub(in crate::dstorage::title) desc: QueueDesc1,
    pub(in crate::dstorage::title) closed: AtomicBool,
    pub(in crate::dstorage::title) pending: Mutex<Pending>,
    /// Signalled when a running batch completed (its entries' room is free).
    pub(in crate::dstorage::title) room: Condvar,
    /// Runs the submitted batches in order ([`crate::dstorage::title::worker`]), started at
    /// the first `Submit`.
    pub(in crate::dstorage::title) worker: OnceLock<Arc<crate::dstorage::title::worker::Worker>>,
    /// The proof of every stored load of this queue so far, together (its
    /// worker raises it).
    pub(in crate::dstorage::title) loaded: ProofCell,
    /// Commands of the batch the worker is running (0 = none), and since when
    /// (watchdog clock): the stall report's in-flight batch.
    pub(in crate::dstorage::title) running: AtomicU64,
    pub(in crate::dstorage::title) running_ms: AtomicU64,
}

// SAFETY: shared state is behind the mutexes; `desc.name` is engine static data.
unsafe impl Sync for Queue {}
// SAFETY: as for `Sync`: nothing in the queue is tied to the thread that made it.
unsafe impl Send for Queue {}

impl Drop for Queue {
    /// A batch enqueued and never submitted: its references go back.
    fn drop(&mut self) {
        // Every submitted batch runs before the queue's memory goes.
        if let Some(worker) = self.worker.get() {
            worker.shut();
        }
        let pending = self.pending.get_mut().unwrap_or_else(|e| e.into_inner());
        count!(crate::dstorage::title::DROPPED_UNSUBMITTED, pending.commands.iter().filter(|c| matches!(c, Command::Read { .. })).count() as u64);
        release(&pending.commands);
        pending.commands.clear();
    }
}

pub(super) static QUEUE_VTBL: Vtbl<14> = Vtbl([
    queue_query as *const (),
    queue_add_ref as *const (),
    queue_release as *const (),
    queue_enqueue_request as *const (),
    queue_enqueue_status as *const (),
    queue_enqueue_signal as *const (),
    queue_submit as *const (),
    queue_cancel as *const (),
    queue_close as *const (),
    queue_error_event as *const (),
    queue_error_record as *const (),
    queue_query_info as *const (),
    queue_set_event as *const (),
    queue_query_info as *const (),
]);

impl Queue {
    pub(in crate::dstorage::title) fn new(desc: QueueDesc1) -> Queue {
        let capacity = usize::from(desc.capacity);
        Queue {
            vtbl: &QUEUE_VTBL,
            refs: AtomicU32::new(1),
            desc,
            closed: AtomicBool::new(false),
            pending: Mutex::new(Pending { commands: Vec::with_capacity(capacity), spares: vec![Vec::with_capacity(capacity)], first_ms: 0, entries: 0, in_flight: 0 }),
            room: Condvar::new(),
            worker: OnceLock::new(),
            loaded: ProofCell::default(),
            running: AtomicU64::new(0),
            running_ms: AtomicU64::new(0),
        }
    }

    pub(super) fn live(&self) {
        if self.closed.load(Ordering::Acquire) {
            self.refuse_here(QUEUE_CLOSED);
        }
    }

    /// Enqueues one title entry (request or status): takes a free entry,
    /// waits for a running batch to free one, or refuses a full queue nothing
    /// can drain ([`room`]).
    pub(super) fn push_entry(&self, command: Command) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match room(self.desc.capacity, pending.entries, pending.in_flight) {
                Room::Take => break,
                Room::Wait => pending = self.wait_room(pending),
                Room::Full => {
                    let fields = FullQueue::of(self, &pending);
                    drop(pending);
                    fields.stop()
                }
            }
        }
        pending.entries += 1;
        Self::append(&mut pending, command);
    }

    /// Enqueues one of the seam's own commands (`Loaded`): ordered
    /// with the title's entries, but no DirectStorage entry, so no room.
    pub(super) fn push_own(&self, command: Command) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        Self::append(&mut pending, command);
    }

    /// [`Room::Wait`]: blocks until the running batch completes (the native
    /// `Capacity` semantics, never a timeout that unblocks). The wait is
    /// listed in the stall report ([`progress::waiting`]), timed
    /// (`dstorage/queue-full-waits`), woken every [`ROOM_SLICE_MS`] to
    /// re-decide, and holds a [`progress::Busy`] guard only while the batch
    /// it waits on runs for less than [`ROOM_BUSY_MS`]: a batch stuck longer
    /// lets the watchdog stop by name, with this wait in its report.
    pub(super) fn wait_room<'a>(&'a self, mut pending: std::sync::MutexGuard<'a, Pending>) -> std::sync::MutexGuard<'a, Pending> {
        use enginehook_contract::progress;
        timed!(crate::dstorage::title::QUEUE_FULL_WAITS);
        let _kept = enginehook_telemetry::hitch::waiting(
            enginehook_telemetry::hitch::On::Thread,
            "dstorage/queue-full",
            std::ptr::from_ref(self) as usize,
        );
        let _waiting = progress::waiting("dstorage-queue-room", pending.in_flight as u64, std::ptr::from_ref(self) as usize, None);
        let started = progress::now_ms();
        let mut busy = Some(progress::Busy::enter());
        loop {
            let slice = std::time::Duration::from_millis(ROOM_SLICE_MS);
            pending = self.room.wait_timeout(pending, slice).unwrap_or_else(|e| e.into_inner()).0;
            if room(self.desc.capacity, pending.entries, pending.in_flight) != Room::Wait {
                break;
            }
            let now = progress::now_ms();
            let since = self.running_ms.load(Ordering::Relaxed);
            if busy.is_some() && !room_busy(self.running.load(Ordering::Relaxed), since, now) {
                busy = None;
                tracing::error!(
                    seam = SEAM_READ,
                    waited_ms = now.saturating_sub(started),
                    batch_ms = now.saturating_sub(since),
                    in_flight = pending.in_flight,
                    "enqueue waits on a DirectStorage batch that runs too long: the watchdog may stop"
                );
            }
        }
        let waited = progress::now_ms().saturating_sub(started);
        if waited >= ROOM_SLOW_MS {
            count!(crate::dstorage::title::QUEUE_FULL_SLOW);
            enginehook_telemetry::every!(64, {
                tracing::warn!(seam = SEAM_READ, waited_ms = waited, capacity = self.desc.capacity, "slow enqueue: the queue was full");
            });
        }
        pending
    }

    /// A queue stop with the queue as the title described it.
    #[cold]
    #[inline(never)]
    pub(super) fn refuse_here(&self, refusal: Refusal) -> ! {
        refuse(refusal, &[
            ("queue", hex(std::ptr::from_ref(self) as u64)),
            ("capacity", Value::U(u64::from(self.desc.capacity))),
            ("priority", Value::I(i64::from(self.desc.priority))),
            ("options", hex(self.desc.options)),
            ("closed", Value::Bool(self.closed.load(Ordering::Relaxed))),
            ("running_commands", Value::U(self.running.load(Ordering::Relaxed))),
            ("loads", Value::Show(&self.loaded.read())),
        ])
    }

    pub(super) fn append(pending: &mut Pending, command: Command) {
        if pending.commands.is_empty() {
            pending.first_ms = enginehook_contract::progress::now_ms();
        }
        pending.commands.push(command);
    }
}

pub(super) fn queue<'a>(this: *mut Queue) -> &'a Queue {
    // SAFETY: the engine calls our vtable with our object.
    unsafe { &*this }
}

pub(super) extern "system" fn queue_query(this: *mut Queue, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let ok = iid_in(iid, &[IUNKNOWN, QUEUE_X1]);
    if ok {
        queue_add_ref(this);
    }
    // SAFETY: caller's out pointer.
    unsafe { out.write(if ok { this.cast() } else { std::ptr::null_mut() }) };
    if ok { S_OK } else { E_NOINTERFACE }
}

pub(super) extern "system" fn queue_add_ref(this: *mut Queue) -> u32 {
    queue(this).refs.fetch_add(1, Ordering::Relaxed) + 1
}

pub(super) extern "system" fn queue_release(this: *mut Queue) -> u32 {
    let left = queue(this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        crate::dstorage::title::inflight::remove_queue(this);
        // SAFETY: the last reference; made by `Box::into_raw`.
        drop(unsafe { Box::from_raw(this) });
        live_objects::freed("storage-queue");
    }
    left
}

/// Refuses outside a CPU call site; decodes once; stores.
pub(in crate::dstorage::title) extern "system" fn queue_enqueue_request(this: *mut Queue, request: *const ConsoleRequest) {
    count!(crate::dstorage::title::REQUESTS);
    let q = queue(this);
    q.live();
    // SAFETY: the engine's 72-byte stack request.
    let request = unsafe { &*request };
    if !cpu_destination() {
        destination_unproven(request);
    }
    crate::dstorage::textures::capture::note_queue(this);
    let Some(file) = our_file(request.file) else { crate::dstorage::title::request::refuse_request(request, FOREIGN_FILE) };
    let read = decode(request).unwrap_or_else(|refusal| crate::dstorage::title::request::refuse_request(request, refusal));
    // VINT, 2026-12-30. Keep the title's request before Full substitutes
    // its own pack, offset and codec. GPU and texture hits are traced there.
    #[cfg(feature = "telemetry")]
    let original = (file.identity(), read);
    // A class-A or fiDevice zlib piece is read from the `pieces` store; a
    // piece at a GPU chunk's token address is loaded into its VRAM buffer,
    // and the batch's status waits for that load.
    let (read, file) = match crate::dstorage::piece_store::pieces::serve(read, file).unwrap_or_else(|refusal| crate::dstorage::title::request::refuse_request(request, refusal)) {
        crate::dstorage::piece_store::pieces::Served::Read(read, file) => (read, file),
        crate::dstorage::piece_store::pieces::Served::Loaded(proof) => {
            count!(crate::dstorage::title::SERVED_UNREAD);
            return q.push_own(Command::Loaded { proof });
        }
        crate::dstorage::piece_store::pieces::Served::Nothing => {
            count!(crate::dstorage::title::SERVED_UNREAD);
            return;
        }
    };
    // SAFETY: the title's file object or the store's, both alive.
    let file = unsafe { &*file };
    file.add_ref();
    // An upgrade's reads are held by the texture-stream seam until it knows
    // whether the converted-asset cache serves them (no read) or they fill it.
    if crate::dstorage::textures::capture::capture_read(read, file) {
        return;
    }
    #[cfg(feature = "telemetry")]
    crate::dstorage::piece_store::pieces::cpu_demand(original.0, &original.1);
    q.push_entry(Command::Read { read, file });
}

/// Drops the file references of captured reads the cache served (never read:
/// counted as served, so requests = applied + served + unsubmitted-dropped).
pub(in crate::dstorage) fn drop_reads(reads: &[(Read, *const File)]) {
    count!(crate::dstorage::title::SERVED_UNREAD, reads.len() as u64);
    for &(_, file) in reads {
        file_release(file.cast_mut());
    }
}

/// Enqueues the proof of stored loads behind what `this` holds: a later
/// status completes only after it.
pub(in crate::dstorage) fn push_loaded(this: *mut Queue, proof: Proof) {
    let q = queue(this);
    q.live();
    q.push_own(Command::Loaded { proof });
}

/// [`DESTINATION_UNPROVEN`] with the request as the engine built it and the
/// engine chain that enqueued it: the log alone names the call site to port.
#[cold]
#[inline(never)]
pub(super) fn destination_unproven(request: &ConsoleRequest) -> ! {
    use enginehook_contract::refusal::{Value, hex, stop_with};
    count!(crate::dstorage::REFUSED);
    let frames = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        SEAM_READ,
        DESTINATION_UNPROVEN,
        &[
            ("options", hex(request.options)),
            ("destination", hex(request.destination as u64)),
            ("destination_size", Value::U(u64::from(request.destination_size))),
            ("source_offset", hex(request.offset)),
            ("source_size", Value::U(u64::from(request.source_size))),
            ("our_file", Value::Bool(our_file(request.file).is_some())),
            ("tag", hex(request.tag)),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}

pub(super) extern "system" fn queue_enqueue_status(this: *mut Queue, status: *mut c_void, index: u32) {
    let q = queue(this);
    q.live();
    let Some(s) = our_status(status) else {
        refuse(FOREIGN_STATUS, &[("queue", hex(this as u64)), ("status", hex(status as u64)), ("index", Value::U(u64::from(index)))])
    };
    s.enqueue(index);
    s.add_ref();
    q.push_entry(Command::Status { status: s, index });
}

pub(super) extern "system" fn queue_enqueue_signal(this: *mut Queue, fence: *mut c_void, value: u64) {
    refuse(SIGNAL_UNPORTED, &[("queue", hex(this as u64)), ("fence", hex(fence as u64)), ("value", Value::U(value))]);
}

/// Hands every command enqueued so far to the queue's worker
/// ([`crate::dstorage::title::worker`]: in order; `Submit` never waits, completion is polled).
/// The pieces it loads leave with it: their open DirectStorage batches are
/// closed and submitted here, not at the title's first poll.
pub(super) extern "system" fn queue_submit(this: *mut Queue) {
    let q = queue(this);
    q.live();
    if let Some(storage) = crate::device::owner().and_then(|owner| owner.book().backend().storage()) {
        storage.flush();
    }
    q.submit_batch();
}

pub(super) extern "system" fn queue_cancel(this: *mut Queue, mask: u64, value: u64) {
    refuse(CANCEL_UNPORTED, &[("queue", hex(this as u64)), ("mask", hex(mask)), ("value", hex(value))]);
}

/// The engine's only teardown call; it never releases.
pub(super) extern "system" fn queue_close(this: *mut Queue) {
    queue(this).closed.store(true, Ordering::Release);
}

/// A failure never completes a status (it stops), so there is no error event.
pub(super) extern "system" fn queue_error_event(this: *mut Queue) -> HANDLE {
    refuse(ERROR_RECORD_UNPORTED, &[("queue", hex(this as u64)), ("slot", Value::Name("GetErrorEvent"))]);
}

pub(super) extern "system" fn queue_error_record(this: *mut Queue, record: *mut c_void) {
    refuse(ERROR_RECORD_UNPORTED, &[("queue", hex(this as u64)), ("slot", Value::Name("RetrieveErrorRecord")), ("record", hex(record as u64))]);
}

/// Vtable slots 11 (`Query`) and 13: one function, both slots named.
pub(super) extern "system" fn queue_query_info(this: *mut Queue, info: *mut c_void) {
    refuse(QUERY_UNPORTED, &[("queue", hex(this as u64)), ("info", hex(info as u64))]);
}

pub(super) extern "system" fn queue_set_event(this: *mut Queue, event: HANDLE) {
    refuse(SET_EVENT_UNPORTED, &[("queue", hex(this as u64)), ("event", hex(event as u64))]);
}

#[cfg(test)]
#[path = "tests_fence.rs"]
mod tests_fence;
