//! The decode jobs: each turns a landed source into the destination bytes
//! the request's codec states (zlib inflate, BCPack unpack, or both). The
//! queue workers ([`super::wave`]) only issue and harvest reads and complete
//! in order; every decode runs on the host's one worker pool
//! ([`enginehook_d3d12::workers`]) at waited priority (a queue worker blocks
//! on it, so it goes ahead of any background job), several reads of one
//! batch at once. A queue worker about to wait on a decode runs queued
//! decodes itself ([`help`]).
//!
//! Each thread that decodes owns its decompressors and its intermediate
//! buffer (grown, reused). A zlib read inflates in one call into its
//! known-size destination with libdeflate (whole-buffer decoder, no window
//! copy, measured 1.15-1.33x the throughput of `zlib-rs` on `levels.rpf`
//! streams); the zlib stage before BCPack, whose size the request does not
//! state, uses the same decoder and retries with a growing buffer on overflow. Each task writes only its read's destination (the engine
//! builds one destination per request; a texture read lands inside its own
//! upgrade's staging, `engine::READ_STAGING`) and reads only its own
//! source buffer, which its queue worker does not touch until the task
//! reported. No per-task allocation: the pool moves the task into a queue
//! slot that keeps its capacity.

use std::cell::{RefCell, UnsafeCell};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::workers::{self, Job};
use enginehook_telemetry::reload::{self, Event, Op};
use enginehook_telemetry::{count, timed};
use libdeflater::{DecompressionError, Decompressor};
use windows_sys::Win32::System::Threading::SetEvent;
use zlib_rs::Inflate;

use super::request::{Codec, Read};

pub const INFLATE_FAILED: Refusal = Refusal::new("dstorage-inflate-failed");
pub const INFLATE_SIZE: Refusal = Refusal::new("dstorage-inflate-size");
/// A decode unwound (a defect in a decoder): the read did not land.
pub const DECODE_PANICKED: Refusal = Refusal::new("dstorage-decode-panicked");
/// The worker pool could not be started.
pub const POOL_SPAWN_FAILED: Refusal = Refusal::new("dstorage-decode-pool-spawn-failed");

/// A task's report to its queue worker: written once by the pool, read by
/// the queue worker after it saw `DONE`.
pub struct Outcome {
    state: AtomicU8,
    result: UnsafeCell<Result<(), Refusal>>,
}

const IDLE: u8 = 0;
const POSTED: u8 = 1;
const DONE: u8 = 2;

// SAFETY: `result` is written only by the thread running the posted task
// (before the `DONE` release) and read only by the owner after the
// matching acquire.
unsafe impl Sync for Outcome {}

impl Default for Outcome {
    fn default() -> Outcome {
        Outcome { state: AtomicU8::new(IDLE), result: UnsafeCell::new(Ok(())) }
    }
}

impl Outcome {
    /// The task's result once it reported, else `None`. Taking it makes the
    /// outcome idle for the next task.
    pub fn take(&self) -> Option<Result<(), Refusal>> {
        if self.state.load(Ordering::Acquire) != DONE {
            return None;
        }
        // SAFETY: `DONE` observed with acquire: the pool's write is visible
        // and no pool thread holds this outcome any more.
        let result = unsafe { *self.result.get() };
        self.state.store(IDLE, Ordering::Relaxed);
        Some(result)
    }

    fn report(&self, result: Result<(), Refusal>) {
        // SAFETY: this thread runs the posted task (see `Sync`).
        unsafe { *self.result.get() = result };
        self.state.store(DONE, Ordering::Release);
    }
}

/// One decode: the landed `source` (its queue worker's buffer) into the
/// read's destination.
pub struct Task {
    pub read: Read,
    pub source: *const u8,
    pub source_len: usize,
    /// VINT, 2026-12-30. Clock at pool handoff, after the source landed.
    #[cfg(feature = "telemetry")]
    pub posted: u64,
    pub outcome: *const Outcome,
    /// The owner's auto-reset event, set after `outcome` reported.
    pub wake: Arc<OwnedHandle>,
}

// SAFETY: the pointers name the owner's source buffer and outcome and
// the engine's destination, all kept alive and untouched by the owner until
// the outcome reported (`super::wave` drains before it returns or unwinds).
unsafe impl Send for Task {}

thread_local! {
    /// The decoding thread's inflater and intermediate buffer.
    static DECODER: RefCell<Decoder> = RefCell::new(Decoder::default());
}

impl Job for Task {
    fn run(self) {
        // SAFETY: see `Task`'s `Send`.
        let source = unsafe { std::slice::from_raw_parts(self.source, self.source_len) };
        let read = self.read;
        let began = enginehook_telemetry::stamp();
        let result = DECODER.with_borrow_mut(|decoder| {
            timed_on(workers::worker_index(), || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decoder.decode(source, read))).unwrap_or(Err(DECODE_PANICKED))
            })
        });
        reload::record(Event {
            who: read.destination as u64,
            #[cfg(feature = "telemetry")]
            what: began.saturating_sub(self.posted),
            b: u64::from(read.destination_size),
            d: enginehook_telemetry::stamp().wrapping_sub(began),
            ..Event::new(Op::Unpacked)
        });
        // SAFETY: the owner's outcome, alive until it reported.
        unsafe { &*self.outcome }.report(result);
        // SAFETY: publish first so a woken queue sees DONE. The queue may also
        // observe DONE on another wake and exit before this call. The task's
        // own Arc keeps the event live without touching its outcome again.
        unsafe { SetEvent(self.wake.as_raw_handle()) };
    }
}

/// Starts the worker pool (install: once, before the title runs; the first
/// post otherwise, in unit tests). Answers its thread count.
pub fn start() -> Result<usize, Refusal> {
    workers::shared().map(workers::Pool::workers).map_err(|_| POOL_SPAWN_FAILED)
}

/// Hands `task` to the pool; its outcome reports when it ran.
pub fn post(task: Task, urgent: bool) {
    let pool = workers::shared().unwrap_or_else(|_| crate::dstorage::refuse_with(crate::dstorage::SEAM_READ, POOL_SPAWN_FAILED, &[]));
    // SAFETY: the owner's outcome, idle until now.
    unsafe { &*task.outcome }.state.store(POSTED, Ordering::Relaxed);
    // VINT, 2026-12-30. A pending poll gives the next CPU decodes
    // priority. It never changes the order of queue statuses.
    if crate::dstorage::piece_store::direct::installed() {
        let bytes = task.read.destination_size;
        pool.post_decode(task, bytes, urgent);
    } else {
        pool.post(task);
    }
    count!(super::DECODE_POSTED);
}

/// Runs one queued waited job (a decode of any queue, or a detile batch) on
/// the calling queue worker, which was about to wait on a decode. Answers
/// whether it ran one.
pub fn help(urgent: bool) -> bool {
    // Called only by the title's I/O queue worker, never the submitting thread.
    workers::shared().is_ok_and(|pool| {
        if crate::dstorage::piece_store::direct::installed() {
            urgent && pool.help_urgent()
        } else {
            pool.help()
        }
    })
}

/// Runs `decode` timed on worker `index`'s counter (`dstorage/decode-w<index>`),
/// or on `dstorage/decode-helped` on a queue worker that helps.
fn timed_on<R>(index: Option<usize>, decode: impl FnOnce() -> R) -> R {
    match index {
        None => timed!(super::DECODE_HELPED, decode()),
        Some(0) => timed!(super::DECODE_W0, decode()),
        Some(1) => timed!(super::DECODE_W1, decode()),
        Some(2) => timed!(super::DECODE_W2, decode()),
        Some(3) => timed!(super::DECODE_W3, decode()),
        Some(4) => timed!(super::DECODE_W4, decode()),
        Some(5) => timed!(super::DECODE_W5, decode()),
        Some(6) => timed!(super::DECODE_W6, decode()),
        Some(_) => timed!(super::DECODE_W7, decode()),
    }
}

/// One thread's decode state: its one-shot zlib decompressor, its streaming
/// inflater (zlib stage of zlib + BCPack) and the BCPack stream inflated from
/// such a source (grown, reused).
pub struct Decoder {
    whole: Decompressor,
    inflate: Inflate,
    intermediate: Vec<u8>,
}

impl Default for Decoder {
    fn default() -> Decoder {
        Decoder { whole: Decompressor::new(), inflate: Inflate::new(true, 15), intermediate: Vec::new() }
    }
}

impl Decoder {
    // VINT 2026-12-30. The final BC size is only a hint. Some small streams
    // expand beyond it. Retry only insufficient space, never bad checksums.
    fn packed(&mut self, source: &[u8], hint: usize) -> Result<&[u8], Refusal> {
        if self.intermediate.len() < hint {
            enginehook_telemetry::zeroed!(INFLATE_SCRATCH, hint - self.intermediate.len(), self.intermediate.resize(hint, 0));
        }
        match self.whole.zlib_decompress(source, &mut self.intermediate) {
            Ok(n) => Ok(&self.intermediate[..n]),
            Err(DecompressionError::BadData) => Err(super::bcpack::INFLATE_FAILED),
            Err(DecompressionError::InsufficientSpace) =>
                super::bcpack::inflate_to_end(&mut self.inflate, source, &mut self.intermediate, hint),
        }
    }

    /// Turns the landed `source` into the destination bytes per the codec
    /// the request stated (a plain read already landed in place).
    pub fn decode(&mut self, source: &[u8], read: Read) -> Result<(), Refusal> {
        match read.codec {
            Codec::Plain => Ok(()),
            Codec::Zlib => inflate(&mut self.whole, source, read),
            Codec::Bcpack { bc } => super::bcpack::unpack(bc, source, destination(read)),
            Codec::ZlibBcpack { bc } => {
                let packed = self.packed(source, read.destination_size as usize)?;
                super::bcpack::unpack(bc, packed, destination(read))
            }
            Codec::Lz4 => crate::dstorage::piece_store::lz4::decode_exact(source, destination(read)),
        }
    }
}

/// The engine's destination of `read`: `destination_size` bytes written only
/// by this read.
fn destination<'a>(read: Read) -> &'a mut [u8] {
    // SAFETY: decoded non-null with its size at enqueue; the engine does not
    // touch it until the status completes.
    unsafe { std::slice::from_raw_parts_mut(read.destination, read.destination_size as usize) }
}

/// Inflates one RFC 1950 stream into exactly `read.destination_size` bytes
/// (bytes after the stream's Adler-32 are not read, as before).
fn inflate(decompressor: &mut Decompressor, source: &[u8], read: Read) -> Result<(), Refusal> {
    let out = destination(read);
    let result = inflate_exact(decompressor, source, out);
    if result.is_ok() {
        count!(super::BYTES_INFLATED, read.destination_size);
    }
    result
}

/// Inflates the zlib stream `source` into `out`, which it must fill exactly
/// (pure): a shorter stream or one that does not fit is [`INFLATE_SIZE`], a
/// corrupt one (header, data or Adler-32) [`INFLATE_FAILED`].
pub fn inflate_exact(decompressor: &mut Decompressor, source: &[u8], out: &mut [u8]) -> Result<(), Refusal> {
    match decompressor.zlib_decompress(source, out) {
        Ok(written) if written == out.len() => Ok(()),
        Ok(_) | Err(DecompressionError::InsufficientSpace) => Err(INFLATE_SIZE),
        Err(DecompressionError::BadData) => Err(INFLATE_FAILED),
    }
}

#[cfg(test)]
#[path = "tests_decode_pool.rs"]
mod tests;
