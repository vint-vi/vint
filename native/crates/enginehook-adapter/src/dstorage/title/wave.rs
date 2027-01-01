//! Executes one submitted batch on its queue's worker ([`super::worker`]).
//! The worker is the batch's I/O and completion thread:
//!
//! - **I/O**: it keeps up to [`WAVE`] buffered overlapped reads of the batch
//!   in flight, in command order, and harvests them as they land. A plain read
//!   lands straight in its destination; a coded read lands in a source buffer
//!   of the shared pool ([`super::source_pool`]) and is handed to the worker pool
//!   ([`super::decode_pool`]), which inflates (zlib) and/or BCPack-unpacks it
//!   into the destination. The worker runs queued decodes itself only when
//!   it would otherwise wait on one.
//! - **Completion**: the batch's markers run in command order, each only once
//!   every read before it landed and decoded: a status completes exactly as
//!   before (after all its batch's earlier reads), a stored load's proof
//!   joins the queue's. Reads behind a load's
//!   marker are issued (and decoded) while the reads before it still land;
//!   no read behind a status is issued before that status completed.
//!
//! Measured choice:
//! buffered Win32 reads keep the OS cache (3 µs warm small read vs ~300 µs
//! through PC DirectStorage) and the in-flight window matches DirectStorage's
//! batch parallelism on cold reads.
//!
//! Per thread, created once: [`WAVE`] events and `OVERLAPPED`s, the decode
//! outcomes and one wake event the pool sets. A source buffer is held from
//! the issue of its read until the read landed and decoded.

use std::cell::RefCell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;

use enginehook_contract::proof::ProofCell;
use enginehook_contract::refusal::Refusal;

use enginehook_telemetry::{count, timed};
use windows_sys::Win32::Foundation::{ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, GetLastError, HANDLE, WAIT_FAILED};
use windows_sys::Win32::Storage::FileSystem::ReadFile;
use windows_sys::Win32::System::IO::{GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, WaitForMultipleObjects};

use super::com::{Command, File};
use super::decode_pool::{Outcome, Task};
use super::request::{Codec, Read};
use super::source_pool::{SOURCES, Source};

/// Reads in flight per queue worker: one wait covers every pending read's
/// event and the pool's wake event (`MAXIMUM_WAIT_OBJECTS` = 64).
pub const WAVE: usize = 63;

pub const READ_FAILED: Refusal = Refusal::new("dstorage-read-failed");
pub const READ_SHORT: Refusal = Refusal::new("dstorage-read-short");
const EVENT_FAILED: Refusal = Refusal::new("dstorage-event-create-failed");
/// The wait for a read or a decode failed (an OS defect, never a timeout).
const WAIT_BROKEN: Refusal = Refusal::new("dstorage-wave-wait-failed");

/// One read's hold on its file's handle ([`File::begin_read`]): released when
/// the read retires, which is only after it was waited out and decoded, so a
/// concurrent `Close` stops by name instead of closing a handle in use.
struct Lease {
    file: *const File,
    handle: HANDLE,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // SAFETY: the file is kept alive by its command's reference until
        // the batch ran, which is after every lease of it is dropped.
        unsafe { &*self.file }.end_read();
    }
}

/// A batch that did not land: the refusal and, when one read failed, that
/// read and its archive identity (the stop names them).
#[derive(Debug)]
pub struct Failed {
    pub refusal: Refusal,
    pub read: Option<(Read, u64)>,
}

impl From<Refusal> for Failed {
    fn from(refusal: Refusal) -> Failed {
        Failed { refusal, read: None }
    }
}

impl Failed {
    /// Stops by name with the failing read's fields.
    #[cold]
    pub fn stop(self) -> ! {
        match self.read {
            Some((read, file)) => super::request::refuse_read(&read, Some(file), self.refusal),
            None => crate::dstorage::refuse_with(crate::dstorage::SEAM_READ, self.refusal, &[("read", enginehook_contract::refusal::Value::Name("none: the wave context"))]),
        }
    }
}

/// Where one ring slot's read is.
enum Stage {
    Free,
    /// Issued, not landed (its event signals when it does).
    Reading,
    /// Landed, posted to the decode pool (its outcome reports).
    Decoding,
    /// Landed and decoded (or failed): waits to retire in order.
    Landed(Result<(), Refusal>),
}

struct Slot {
    stage: Stage,
    held: Option<(Read, Lease)>,
    /// Where a coded read lands: from its issue until it is [`Stage::Landed`].
    source: Option<Source>,
}

struct Context {
    events: Vec<OwnedHandle>,
    /// Auto-reset: the pool sets it after a task of this thread reported.
    wake: Arc<OwnedHandle>,
    overlapped: Box<[OVERLAPPED; WAVE]>,
    outcomes: Box<[Outcome]>,
    slots: Vec<Slot>,
    /// Reads issued / retired in this batch (ring index = ordinal % WAVE).
    issued: usize,
    retired: usize,
    /// The first failure in command order; nothing is issued after it.
    failure: Option<Failed>,
    urgent: bool,
}

fn event(manual: bool) -> Result<OwnedHandle, Refusal> {
    // SAFETY: an unnamed event, initially unset.
    let event = unsafe { CreateEventW(std::ptr::null(), i32::from(manual), 0, std::ptr::null()) };
    if event.is_null() {
        return Err(EVENT_FAILED);
    }
    // SAFETY: CreateEventW returned a fresh handle. Each successful creation
    // has an owner even if a later event fails during Context::new.
    Ok(unsafe { OwnedHandle::from_raw_handle(event) })
}

impl Context {
    fn new() -> Result<Context, Refusal> {
        let mut events = Vec::with_capacity(WAVE);
        for _ in 0..WAVE {
            // Manual reset: ReadFile resets it at issue.
            events.push(event(true)?);
        }
        Ok(Context {
            events,
            wake: Arc::new(event(false)?),
            // SAFETY: OVERLAPPED is plain data; zero is its initial state.
            overlapped: Box::new(unsafe { std::mem::zeroed() }),
            outcomes: (0..WAVE).map(|_| Outcome::default()).collect(),
            slots: (0..WAVE).map(|_| Slot { stage: Stage::Free, held: None, source: None }).collect(),
            issued: 0,
            retired: 0,
            failure: None,
            urgent: false,
        })
    }

    fn fail(&mut self, failed: Failed) {
        if self.failure.is_none() {
            // VINT, 2026-12-30. Keep the original source location on Direct errors.
            if let Some((read, id)) = failed.read {
                crate::dstorage::piece_store::direct::report_failure(id, read.offset, failed.refusal);
            }
            self.failure = Some(failed);
        }
    }

    /// Issues `read` of `file` into the next ring slot (the caller checked
    /// there is room and no failure).
    fn issue(&mut self, read: Read, file: *const File) {
        // SAFETY: our file object (checked at enqueue), alive through the
        // command's own reference.
        let file_ref = unsafe { &*file };
        let handle = match file_ref.begin_read() {
            Ok(handle) => handle,
            Err(refusal) => return self.fail(Failed { refusal, read: Some((read, file_ref.identity())) }),
        };
        super::reread::trace(file_ref.identity(), &read);
        let slot = self.issued % WAVE;
        self.issued += 1;
        self.slots[slot].held = Some((read, Lease { file, handle }));
        let target = match read.codec {
            Codec::Plain => read.destination,
            Codec::Zlib | Codec::Bcpack { .. } | Codec::ZlibBcpack { .. } | Codec::Lz4 => {
                self.slots[slot].source.insert(SOURCES.take(read.source_size as usize)).as_mut_ptr()
            }
        };
        let overlapped = &mut self.overlapped[slot];
        // SAFETY: plain data reset for this read.
        *overlapped = unsafe { std::mem::zeroed() };
        overlapped.Anonymous.Anonymous.Offset = read.offset as u32;
        overlapped.Anonymous.Anonymous.OffsetHigh = (read.offset >> 32) as u32;
        overlapped.hEvent = self.events[slot].as_raw_handle();
        // SAFETY: `target` holds `source_size` bytes (the engine's destination
        // of that size for a plain read, our buffer otherwise, which the slot
        // keeps until the read landed); the OVERLAPPED outlives the read (the
        // slot is reused only after it retired).
        let ok = timed!(super::READ_ISSUE, unsafe { ReadFile(handle, target, read.source_size, std::ptr::null_mut(), overlapped) });
        enginehook_contract::progress::note(enginehook_contract::progress::Signal::FileRead);
        // SAFETY: trivially.
        if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            self.land(slot, Err(READ_FAILED));
            return;
        }
        self.slots[slot].stage = Stage::Reading;
        self.harvest(slot);
    }

    /// The read of `slot` is over (landed and decoded, or failed): neither the
    /// OS nor the decode pool uses its source buffer any more.
    fn land(&mut self, slot: usize, result: Result<(), Refusal>) {
        let slot = &mut self.slots[slot];
        slot.stage = Stage::Landed(result);
        if let Some(source) = slot.source.take() {
            SOURCES.give(source);
        }
    }

    /// Moves `slot` on if its read landed (non-blocking): a plain read is
    /// done, a coded one goes to the decode pool.
    fn harvest(&mut self, slot: usize) {
        let Some((read, handle)) = self.slots[slot].held.as_ref().map(|(read, lease)| (*read, lease.handle)) else {
            return;
        };
        let mut got = 0u32;
        // SAFETY: the read issued on this OVERLAPPED; no wait.
        let ok = unsafe { GetOverlappedResult(handle, &self.overlapped[slot], &mut got, 0) };
        let landed = if ok == 0 {
            // SAFETY: trivially.
            if unsafe { GetLastError() } == ERROR_IO_INCOMPLETE {
                return;
            }
            Err(READ_FAILED)
        } else if got != read.source_size {
            Err(READ_SHORT)
        } else {
            count!(super::BYTES_READ, got);
            if read.codec == Codec::Plain {
                Ok(())
            } else {
                if let Some((_, lease)) = &self.slots[slot].held {
                    // SAFETY: the leased file is alive until the lease drops.
                    super::reread::note(unsafe { &*lease.file }.identity(), &read);
                }
                let source = self.slots[slot].source.as_ref().expect("a coded read holds its source").as_ptr();
                super::decode_pool::post(Task {
                    read,
                    source,
                    source_len: read.source_size as usize,
                    // VINT, 2026-12-30. Pool wait excludes overlapped I/O.
                    #[cfg(feature = "telemetry")]
                    posted: enginehook_telemetry::stamp(),
                    outcome: &self.outcomes[slot],
                    wake: Arc::clone(&self.wake),
                }, self.urgent);
                self.slots[slot].stage = Stage::Decoding;
                return;
            }
        };
        self.land(slot, landed);
    }

    /// Moves every in-flight read on (non-blocking), then retires the landed
    /// ones in command order.
    fn advance(&mut self) {
        for ordinal in self.retired..self.issued {
            let slot = ordinal % WAVE;
            match self.slots[slot].stage {
                Stage::Reading => self.harvest(slot),
                Stage::Decoding => {
                    if let Some(result) = self.outcomes[slot].take() {
                        self.land(slot, result);
                    }
                }
                Stage::Free | Stage::Landed(_) => {}
            }
        }
        while self.retired < self.issued {
            let slot = self.retired % WAVE;
            let Stage::Landed(result) = self.slots[slot].stage else { break };
            self.slots[slot].stage = Stage::Free;
            let (read, lease) = self.slots[slot].held.take().expect("an issued read holds its lease");
            match result {
                Ok(()) => {
                    count!(super::APPLIED);
                    enginehook_contract::progress::note(enginehook_contract::progress::Signal::Load);
                }
                Err(refusal) => {
                    // SAFETY: the file is alive through its command's reference.
                    let identity = unsafe { &*lease.file }.identity();
                    self.fail(Failed { refusal, read: Some((read, identity)) });
                }
            }
            drop(lease);
            self.retired += 1;
        }
    }

    /// Blocks until a pending read lands or a decode of this thread reports
    /// (the caller saw the oldest read still in flight); with a decode owed,
    /// first runs one queued decode of the pool instead, if there is one.
    fn wait(&self) {
        let mut handles = [std::ptr::null_mut(); WAVE + 1];
        let mut count = 0;
        let mut decoding = false;
        for ordinal in self.retired..self.issued {
            let slot = ordinal % WAVE;
            match self.slots[slot].stage {
                Stage::Reading => {
                    handles[count] = self.events[slot].as_raw_handle();
                    count += 1;
                }
                Stage::Decoding => decoding = true,
                Stage::Free | Stage::Landed(_) => {}
            }
        }
        // A decode is owed: run queued decodes here rather than sleep behind
        // a busy pool (the caller re-checks every slot before it waits).
        if decoding && super::decode_pool::help(self.urgent) {
            return;
        }
        handles[count] = self.wake.as_raw_handle();
        count += 1;
        // SAFETY: live events of this thread; `count` <= 64.
        let wait = || unsafe { WaitForMultipleObjects(count as u32, handles.as_ptr(), 0, INFINITE) };
        enginehook_telemetry::by_role!(ReadWait);
        let _waiting = enginehook_telemetry::hitch::waiting(enginehook_telemetry::hitch::On::Disk, "dstorage/read-or-decode", 0);
        let waited = if decoding { timed!(super::DECODE_WAIT, wait()) } else { timed!(super::READ_WAIT, wait()) };
        if waited == WAIT_FAILED {
            // Reads are in flight into buffers an unwind would free: stop here.
            crate::dstorage::refuse_with(crate::dstorage::SEAM_READ, WAIT_BROKEN, &[]);
        }
    }

    /// Issues the batch's reads from `*issue_at` while the ring has room and
    /// nothing failed. Load markers are passed (their reads land
    /// in other destinations); a status is passed only once completed
    /// (`index < marker`).
    fn pump(&mut self, commands: &[Command], issue_at: &mut usize, marker: usize) {
        while *issue_at < commands.len() && self.issued - self.retired < WAVE && self.failure.is_none() {
            match commands[*issue_at] {
                Command::Read { read, file } => self.issue(read, file),
                Command::Status { .. } if *issue_at >= marker => return,
                Command::Status { .. } | Command::Loaded { .. } => {}
            }
            *issue_at += 1;
        }
    }

    /// Runs until the first `reads` reads of the batch retired (or one failed).
    fn until(&mut self, commands: &[Command], issue_at: &mut usize, marker: usize, reads: usize) {
        // The title polls a batch's status while waiting. A poll can
        // arrive during I/O, so resample at every harvest. Never follow a
        // status outside its owned command vector.
        let trace = if crate::dstorage::piece_store::direct::installed() {
            commands[marker..].iter().find_map(|cmd| match *cmd {
                // SAFETY: the owning batch holds the status through retirement.
                Command::Status { status, index: 0 } => Some(unsafe { &(*status).trace }),
                _ => None,
            })
        } else { None };
        loop {
            self.urgent = trace.is_some_and(super::trace::Trace::waiting);
            self.pump(commands, issue_at, marker);
            self.advance();
            if self.retired >= reads || self.failure.is_some() {
                return;
            }
            // Every issued read retired (warm reads land inside `ReadFile`):
            // issue the next ones instead of waiting on nothing.
            if self.retired < self.issued {
                self.wait();
            }
        }
    }

    /// Waits out every issued read and decode (they write buffers the caller
    /// may free once this returns).
    fn drain(&mut self) {
        loop {
            self.advance();
            if self.retired == self.issued {
                return;
            }
            self.wait();
        }
    }
}

thread_local! {
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
}

/// Runs `commands` in order. A refusal means the batch did not land; the
/// caller stops (no status after the failing read completes).
pub fn run(commands: &[Command], loaded: &ProofCell) -> Result<(), Failed> {
    CONTEXT.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.is_none() {
            *cell = Some(Context::new()?);
        }
        let context = cell.as_mut().expect("just made");
        context.issued = 0;
        context.retired = 0;
        context.failure = None;
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_in(context, commands, loaded)));
        // Every read and decode is waited out before a result or an unwind
        // leaves: their buffers belong to this thread and the engine.
        context.drain();
        let failure = context.failure.take();
        match ran {
            Err(stop) => std::panic::resume_unwind(stop),
            Ok(Err(failed)) => Err(failed),
            Ok(Ok(())) => failure.map_or(Ok(()), Err),
        }
    })
}

fn run_in(context: &mut Context, commands: &[Command], loaded: &ProofCell) -> Result<(), Failed> {
    let mut issue_at = 0;
    let mut reads = 0;
    for (at, command) in commands.iter().enumerate() {
        if let Command::Read { .. } = command {
            reads += 1;
            continue;
        }
        // Every read before this marker landed and decoded.
        context.until(commands, &mut issue_at, at, reads);
        if context.failure.is_some() {
            return Ok(());
        }
        match *command {
            Command::Read { .. } => {}
            Command::Status { status, index } => {
                // SAFETY: our status object, alive while its batch is pending.
                let status = unsafe { &*status };
                let proof = loaded.read();
                if proof.is_none() {
                    status.complete(index);
                } else {
                    status.complete_after(index, proof);
                }
            }
            Command::Loaded { proof } => loaded.raise(proof),
        }
    }
    context.until(commands, &mut issue_at, commands.len(), reads);
    Ok(())
}

#[cfg(test)]
#[path = "tests_wave.rs"]
mod tests;
