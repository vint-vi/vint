//! VINT, 2026-12-30. DirectStorage owns the file read, staging, copy and
//! proof. A single pump owns the factory's custom queue. It lends staging
//! spans to a bounded number of below-normal pool jobs and returns each ID
//! exactly once. The title's buffer token is never a decompression pointer.

use std::cell::RefCell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::JoinHandle;

use enginehook_contract::refusal::{Refusal, Value, hresult, stop_with};
use libdeflater::Decompressor;
use windows::Win32::Foundation::{E_FAIL, HANDLE, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::core::{HRESULT, Interface};

use super::ffi::{self, CustomRequest, CustomResult, IDStorageCustomDecompressionQueue, IDStorageFactory1};
use super::memory;
use crate::workers::{self, Job, MAX_WORKERS, Pool};

pub(super) const FORMAT: Refusal = Refusal::new("storage-direct-format");
const QUEUE: Refusal = Refusal::new("storage-custom-queue");
const DECODE: Refusal = Refusal::new("storage-geometry-zlib-invalid");
const SIZE: Refusal = Refusal::new("storage-geometry-zlib-size");
const INVALID_DATA: HRESULT = HRESULT(0x8007_000du32 as i32);
const BAD_LENGTH: HRESULT = HRESULT(0x8007_0018u32 as i32);
static DIRECT: AtomicBool = AtomicBool::new(false);

/// Called at install, before the process creates its DirectStorage factory.
/// Full and Selective never request a custom queue.
pub fn enable_direct() {
    DIRECT.store(true, Ordering::Release);
}

pub(crate) fn enabled() -> bool {
    DIRECT.load(Ordering::Acquire)
}

/// The same exact-size zlib decode for the custom queue and the offline
/// byte comparison. libdeflate verifies the zlib checksum.
pub fn inflate_geometry(decoder: &mut Decompressor, source: &[u8], dest: &mut [u8]) -> Result<(), Refusal> {
    match decoder.zlib_decompress(source, dest) {
        Ok(n) if n == dest.len() => Ok(()),
        Ok(_) | Err(libdeflater::DecompressionError::InsufficientSpace) => Err(SIZE),
        Err(libdeflater::DecompressionError::BadData) => Err(DECODE),
    }
}

#[derive(Default)]
struct Scratch {
    decoder: Decompressor,
    buffer: Vec<u8>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::default());
}

impl Scratch {
    /// SAFETY: the runtime lends both ranges, disjoint and valid, through
    /// SetRequestResults. The destination belongs exclusively to this ID.
    unsafe fn decode(&mut self, request: &CustomRequest) -> Result<(), Refusal> {
        if request.format != ffi::FORMAT_ZLIB as u8 || request.source.is_null() || request.dest.is_null() {
            return Err(DECODE);
        }
        // SAFETY: see above. The pump checked sizes before posting.
        let source = unsafe { std::slice::from_raw_parts(request.source, request.source_size as usize) };
        let len = request.dest_size as usize;
        if request.flags & ffi::DEST_IN_UPLOAD_HEAP == 0 {
            // SAFETY: see above. Ordinary RAM permits DEFLATE backreferences.
            let out = unsafe { std::slice::from_raw_parts_mut(request.dest, len) };
            return inflate_geometry(&mut self.decoder, source, out);
        }
        // Never read write-combined memory. Keep only small scratch allocations
        // between jobs so one large read cannot permanently grow every worker.
        self.buffer.resize(len, 0);
        let result = inflate_geometry(&mut self.decoder, source, &mut self.buffer);
        if result.is_ok() {
            // SAFETY: see above. The decoder wrote the full range in scratch.
            unsafe { std::ptr::copy_nonoverlapping(self.buffer.as_ptr(), request.dest, len) };
        }
        if self.buffer.capacity() > 512 << 10 {
            self.buffer = Vec::new();
        }
        result
    }
}

struct Decode {
    request: CustomRequest,
    texture: Option<Arc<memory::Source>>,
    done: SyncSender<(CustomResult, u64)>,
    wake: Arc<OwnedHandle>,
}

// SAFETY: only this job may touch the leased spans until it returns the
// result. The pump retains the queue and drains every job before exiting.
unsafe impl Send for Decode {}

impl Job for Decode {
    fn run(self) {
        let r = self.request;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Some(source) = &self.texture {
                // SAFETY: lookup checked both lengths, class and recipe ID.
                unsafe { source.run(&r) }
            } else {
                // SAFETY: the pump validates both lengths and lends this ID once.
                SCRATCH.with_borrow_mut(|decoder| unsafe { decoder.decode(&r) })
            }
        }));
        drop(self.texture);
        let result = match result {
            Ok(Ok(())) => S_OK,
            Ok(Err(SIZE)) => BAD_LENGTH,
            Ok(Err(_)) => INVALID_DATA,
            Err(_) => E_FAIL,
        };
        // Publish before waking. Even if the pump has already consumed
        // this result and dropped its Arc, ours keeps the event alive.
        if self.done.send((CustomResult { id: r.id, result }, r.dest_size)).is_ok() {
            // SAFETY: the owned auto-reset event outlives this signal.
            if let Err(error) = unsafe { SetEvent(HANDLE(self.wake.as_raw_handle())) } {
                failed("completion signal", error.code());
            }
        }
    }
}

struct Queue(IDStorageCustomDecompressionQueue);

// SAFETY: factory interfaces are free-threaded. One pump exclusively owns
// this one, including every GetRequests and SetRequestResults call.
unsafe impl Send for Queue {}

#[cold]
fn failed(operation: &'static str, hr: HRESULT) -> ! {
    stop_with("d3d12/storage", QUEUE, &[("operation", Value::Name(operation)), ("hresult", hresult(hr.0))])
}

impl Queue {
    fn report(&self, result: &CustomResult) {
        // SAFETY: a single completed ID, with no outstanding buffer access.
        let hr = unsafe { self.0.SetRequestResults(1, result) };
        if hr.is_err() {
            failed("SetRequestResults", hr);
        }
    }

    fn run(self, pool: &Pool, limit: u64, stop: &AtomicBool, book: &memory::Book, wake: Arc<OwnedHandle>) {
        workers::below_normal();
        // SAFETY: the queue remains alive for the duration of every wait.
        let event = HANDLE(unsafe { self.0.GetEvent() });
        if event.is_invalid() {
            failed("GetEvent", E_FAIL);
        }
        // VINT, 2026-12-31. One long BC job must not delay a new read
        // when the pool has room. Events coalesce, so drain all results
        // on every wake. The channel, not the event, counts completions.
        let events = [event, HANDLE(wake.as_raw_handle())];
        let width = pool.workers().min(MAX_WORKERS);
        let (done, answers) = sync_channel::<(CustomResult, u64)>(width);
        let mut requests = [CustomRequest::default(); MAX_WORKERS];
        let mut active = 0usize;
        let mut bytes = 0;
        let retire = |(result, len): (CustomResult, u64), active: &mut usize, bytes: &mut u64| {
            self.report(&result);
            *active -= 1;
            *bytes -= len;
        };
        let finish = |active: &mut usize, bytes: &mut u64| {
            let answer = answers.recv().unwrap_or_else(|_| failed("worker", E_FAIL));
            retire(answer, active, bytes);
        };
        loop {
            while let Ok(answer) = answers.try_recv() {
                retire(answer, &mut active, &mut bytes);
            }
            if active == width {
                finish(&mut active, &mut bytes);
            }
            let mut ready = 0;
            let room = (width - active) as u32;
            // SAFETY: room entries fit in the array. No built-in decompression
            // is disabled, so this interface receives only custom formats.
            let hr = unsafe { self.0.GetRequests(room, requests.as_mut_ptr(), &mut ready) };
            if hr.is_err() || ready > room {
                failed("GetRequests", hr);
            }
            if ready == 0 {
                if active == 0 && stop.load(Ordering::Acquire) {
                    return;
                }
                // SAFETY: this thread retains the queue and our event
                // through every wait. Timeout only polls for shutdown.
                let signal = unsafe { WaitForMultipleObjects(&events, false, 50) };
                if signal == WAIT_TIMEOUT || signal == WAIT_OBJECT_0 || signal.0 == WAIT_OBJECT_0.0 + 1 {
                    continue;
                }
                failed("wait", E_FAIL);
            }
            for &request in &requests[..ready as usize] {
                if !(1..=limit).contains(&request.source_size) || !(1..=limit).contains(&request.dest_size) {
                    self.report(&CustomResult { id: request.id, result: BAD_LENGTH });
                    continue;
                }
                // Runtime staging already bounds the upload bytes. Give
                // simultaneous scratch decodes the same independent ceiling.
                while request.dest_size > limit - bytes {
                    finish(&mut active, &mut bytes);
                }
                let texture = if u64::from(request.format) == ffi::FORMAT_ZLIB {
                    None
                } else {
                    // SAFETY: a live request from the runtime, held until report().
                    let Ok(source) = (unsafe { book.lookup(&request) }) else {
                        self.report(&CustomResult { id: request.id, result: INVALID_DATA });
                        continue;
                    };
                    Some(source)
                };
                let coarse = texture.as_ref().map(|source| source.coarse);
                let job = Decode { request, texture, done: done.clone(), wake: Arc::clone(&wake) };
                if let Some(coarse) = coarse {
                    if pool.enqueue_texture(job, request.dest_size as u32, coarse, true).is_err() {
                        self.report(&CustomResult { id: request.id, result: E_FAIL });
                        continue;
                    }
                } else {
                    pool.post_geometry(job, request.dest_size as u32);
                }
                bytes += request.dest_size;
                active += 1;
            }
        }
    }
}

pub(super) struct Pump {
    pub(super) book: Arc<memory::Book>,
    stop: Arc<AtomicBool>,
    thread: std::sync::Mutex<Option<JoinHandle<()>>>,
}

impl Pump {
    pub(super) fn start(factory: &IDStorageFactory1, staging: u32) -> Result<Self, Refusal> {
        #[cfg(not(test))]
        let pool = workers::shared()?;
        #[cfg(test)]
        let pool = workers::archive_test_pool()?;
        if pool.texture_limit() == 0 {
            return Err(FORMAT);
        }
        let book = Arc::new(memory::Book::default());
        let recipes = Arc::clone(&book);
        let queue = Queue(factory.cast().map_err(|_| QUEUE)?);
        // SAFETY: unnamed, auto-reset, initially nonsignalled. Convert
        // the new handle to a single owner before any spawn can fail.
        let event = unsafe { CreateEventW(None, false, false, None) }.map_err(|_| super::WAIT_EVENT)?;
        // SAFETY: fresh owned event from CreateEventW.
        let wake = Arc::new(unsafe { OwnedHandle::from_raw_handle(event.0) });
        let stop = Arc::new(AtomicBool::new(false));
        let end = Arc::clone(&stop);
        let thread = std::thread::Builder::new().name("vint-archive-inflate".into())
            .spawn(move || queue.run(pool, u64::from(staging), &end, &recipes, wake)).map_err(|_| super::WORKER_SPAWN)?;
        Ok(Self { book, stop, thread: std::sync::Mutex::new(Some(thread)) })
    }

    /// Join after all queues drain or before any close on device loss. Never
    /// invalidate custom pointers while a worker can still touch them.
    pub(super) fn finish(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.lock().unwrap_or_else(|p| p.into_inner()).take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
#[path = "tests_direct.rs"]
mod tests;

impl Drop for Pump {
    fn drop(&mut self) {
        // Also covers a factory that failed before it could make a lane.
        self.finish();
    }
}
