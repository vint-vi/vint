//! One DirectStorage queue with its own fence, status array, batches and
//! worker. The queues for textures and buffers are
//! ([`enginehook_contract::plan::LoadLane`]), of one factory: they share its
//! D3D12 queues and staging memory, never each other's order.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use enginehook_contract::plan::{Dst, Load, LoadLane};
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::count;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Device, ID3D12Fence, ID3D12Resource};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::{Interface, PCSTR};

use super::again::Again;
use super::deferred::{self, Close, Op};
use super::entries::{Need, Open, Room};
use super::ffi::{self, IDStorageFile, IDStorageQueue2, IDStorageStatusArray};
use super::ledger::{Failed, Ledger, Record};
use super::*;

/// VINT, 2026-12-30. A queue declares one compression family. Plain
/// archive spans can share the zlib queue. Never route a converted fallback
/// onto a Direct geometry queue, or an archive request onto a Full queue.
fn format_allowed(direct: bool, lane: LoadLane, codec: StoredCodec) -> bool {
    match (direct, lane) {
        (false, _) => codec == StoredCodec::GDeflate,
        (true, LoadLane::Textures) => codec == StoredCodec::Texture,
        (true, LoadLane::TextureBc) => codec == StoredCodec::TextureBc,
        (true, LoadLane::Buffers) => matches!(codec, StoredCodec::Zlib | StoredCodec::Plain),
    }
}

pub(super) struct Input {
    pub(super) request: ffi::Request,
    pub(super) file: Option<IDStorageFile>,
    recipe: Option<Arc<memory::Source>>,
}

/// The request DirectStorage receives for `load` into `target` (pure: the
/// layout the tests check).
pub(super) fn request(load: &Load, file: &IDStorageFile, target: Target<'_>) -> ffi::Request {
    let span = [file.as_raw() as u64, load.offset, u64::from(load.stored_len)];
    make_request(load, target, ffi::SOURCE_FILE, span)
}

fn make_request(load: &Load, target: Target<'_>, source_type: u64, source: [u64; 3]) -> ffi::Request {
    let format = match load.codec {
        StoredCodec::GDeflate => ffi::FORMAT_GDEFLATE,
        StoredCodec::Zlib => ffi::FORMAT_ZLIB,
        StoredCodec::Plain => ffi::FORMAT_NONE,
        StoredCodec::Texture => ffi::FORMAT_TEXTURE,
        StoredCodec::TextureBc => ffi::FORMAT_BC,
    };
    let (kind, destination) = match target {
        Target::Buffer { resource, offset } => {
            (ffi::DESTINATION_BUFFER, [resource.as_raw() as u64, offset, u64::from(load.raw_len), 0, 0])
        }
        Target::Subresources { resource, first, count } => (
            ffi::DESTINATION_SUBRESOURCES_RANGE,
            [resource.as_raw() as u64, u64::from(first) | (u64::from(count) << 32), 0, 0, 0],
        ),
    };
    ffi::Request {
        options: [format, source_type | (kind << 1)],
        source,
        destination,
        uncompressed_size: load.raw_len,
        _pad: 0,
        // A memory source points at an ID. Preserve the same ID in the
        // error record without ever following a reported source pointer.
        cancellation_tag: if source_type == ffi::SOURCE_MEMORY { load.offset } else { 0 },
        name: std::ptr::null(),
    }
}

pub(super) struct Ordered {
    pub(super) queue: IDStorageQueue2,
    /// The newest batch value opened.
    pub(super) value: u64,
    /// The loads not yet proven, in value order.
    pub(super) ledger: Ledger,
    /// VINT, 2026-12-31. Retain recipe IDs and callbacks in proof order
    /// through deferred submission and retries, even if the guard goes.
    recipes: VecDeque<(u64, Arc<memory::Source>)>,
    /// The batch loads join until it closes.
    pub(super) open: Option<Open>,
    /// A lower bound on the queue's empty slots.
    pub(super) room: Room,
    /// Entries that did not fit, in order, for the worker.
    pub(super) backlog: VecDeque<Op>,
    /// The newest value whose signal entered the queue.
    pub(super) signalled: u64,
    /// The batch on its second try: the oldest one not proven (`again.rs`).
    pub(super) again: Option<u64>,
    /// The owner is dropping: the worker ends once nothing is deferred.
    pub(super) stopping: bool,
}

impl Ordered {
    /// `close` entered the queue.
    pub(super) fn ended(&mut self, close: Close) {
        if !close.again {
            self.signalled = close.value;
        }
    }
}

/// One queue, its fence and status, shared with the uploads (an [`Arc`]: they
/// ask it what is proven, `resource::loads`).
pub(crate) struct Lane {
    pub(super) kind: LoadLane,
    pub(super) ordered: Mutex<Ordered>,
    /// Wakes the worker when an entry is deferred or the owner drops.
    pub(super) wake: Condvar,
    /// A batch is open (the lock-free test of `flush`).
    pub(super) open_batch: AtomicBool,
    pub(super) fence: ID3D12Fence,
    pub(super) status: IDStorageStatusArray,
    pub(super) again: Again,
    /// Entries enqueued since the last `Submit`.
    pub(super) unsubmitted: AtomicU32,
    /// The highest value proven (fence passed, status a success).
    pub(super) proven: AtomicU64,
    /// Last: dropped after every COM reference above.
    pub(super) common: Arc<Common>,
}

// SAFETY: DirectStorage queue and status array objects are free-threaded
// (dstorage.h: the queue may be used from any thread); every enqueue, submit
// and status read runs under `ordered`.
unsafe impl Send for Lane {}
// SAFETY: as above.
unsafe impl Sync for Lane {}

/// What failed on `queue` since the last read, if anything did: the header
/// allows the read only once the error event is set. Reading it resets it.
pub(super) fn error_record(queue: &IDStorageQueue2) -> Option<ffi::ErrorRecord> {
    // SAFETY: a live queue; each call answers a new handle, closed here.
    let failed = unsafe {
        let event = HANDLE(queue.GetErrorEvent());
        let failed = WaitForSingleObject(event, 0) == WAIT_OBJECT_0;
        let _ = CloseHandle(event);
        failed
    };
    failed.then(|| {
        // SAFETY: an all-zero record is valid (integers and pointers), of the
        // header's layout; a live queue whose error event is set.
        unsafe {
            let mut record: ffi::ErrorRecord = std::mem::zeroed();
            queue.RetrieveErrorRecord(&mut record);
            record
        }
    })
}

/// The STRICT STOP of a batch that failed twice: its first and last load as
/// enqueued, how many requests of the queue failed since the last report, and
/// the one of this batch that DirectStorage names as the first of them.
#[cold]
#[inline(never)]
fn request_failed(lane: LoadLane, failed: Failed, path: &Path, last_path: &Path, failures: u32, named: Option<&ffi::Request>, failed_path: &Path) -> ! {
    use enginehook_contract::refusal::{Value, hex, hresult, stop_with};
    let r = failed.first;
    let l = failed.last;
    let range = |d: Dst, raw_len: u32| match d {
        Dst::Buffer { offset } => ("buffer", offset, u64::from(raw_len)),
        Dst::Texture { first, count, .. } => ("subresources", u64::from(first), u64::from(count)),
    };
    let (kind, at, count) = range(r.dst, r.raw_len);
    let (_, last_at, last_count) = range(l.dst, l.raw_len);
    let shown = path.display();
    let last_shown = last_path.display();
    let word = |of: fn(&ffi::Request) -> u64| named.map_or(0, of);
    if matches!(r.codec, StoredCodec::Texture | StoredCodec::TextureBc) {
        stop_with(
            "d3d12/storage",
            REQUEST_FAILED,
            &[
                ("queue", Value::Name(lane.name())),
                ("hresult", hresult(failed.hresult)),
                ("value", Value::U(r.value)),
                ("batch_loads", Value::U(u64::from(failed.loads))),
                ("first_recipe", Value::U(r.offset)),
                ("last_recipe", Value::U(l.offset)),
                ("failures", Value::U(u64::from(failures))),
                ("failed_recipe", Value::U(word(|r| r.cancellation_tag))),
                ("failed_resource", hex(word(|r| r.destination[0]))),
                ("failed_first", Value::U(word(|r| r.destination[1]) & u64::from(u32::MAX))),
                ("failed_count", Value::U(word(|r| r.destination[1]) >> 32)),
            ],
        );
    }
    stop_with(
        "d3d12/storage",
        REQUEST_FAILED,
        &[
            ("queue", Value::Name(lane.name())),
            ("hresult", hresult(failed.hresult)),
            ("value", Value::U(r.value)),
            ("batch_loads", Value::U(u64::from(failed.loads))),
            ("file", Value::Show(&shown)),
            ("offset", hex(r.offset)),
            ("stored_len", Value::U(u64::from(r.stored_len))),
            ("raw_len", Value::U(u64::from(r.raw_len))),
            ("destination", Value::Name(kind)),
            ("resource", hex(r.resource as u64)),
            ("first_or_offset", Value::U(at)),
            ("count_or_len", Value::U(count)),
            ("last_file", Value::Show(&last_shown)),
            ("last_offset", hex(l.offset)),
            ("last_resource", hex(l.resource as u64)),
            ("last_first_or_offset", Value::U(last_at)),
            ("last_count_or_len", Value::U(last_count)),
            ("failures", Value::U(u64::from(failures))),
            // The one that failed; zeros when the queue recorded none of this
            // batch (another batch may fail before it is read). A
            // texture: the first subresource, their count above bit 32.
            ("failed_offset", hex(word(|r| r.source[1]))),
            ("failed_stored_len", Value::U(word(|r| r.source[2]))),
            ("failed_resource", hex(word(|r| r.destination[0]))),
            ("failed_first_or_offset", hex(word(|r| r.destination[1]))),
            ("failed_file", Value::Show(&failed_path.display())),
        ],
    )
}

/// A repeat this soon after the last load is an evict-and-reload.
const SOON_MS: u64 = 10_000;

/// Telemetry only: counts a load of a range already loaded (a lower bound:
/// the table is lossy). Decides nothing.
fn note_repeat(load: &Load) {
    use enginehook_telemetry::repeats::Repeats;
    static TABLE: Repeats = Repeats::new();
    if !enginehook_telemetry::enabled() {
        return;
    }
    let now = enginehook_contract::progress::now_ms();
    if let Some(age) = TABLE.seen(&[u64::from(load.file), load.offset], now) {
        count!(STORAGE_REPEAT, u64::from(load.stored_len));
        if age <= SOON_MS {
            count!(STORAGE_REPEAT_SOON, u64::from(load.stored_len));
        }
    }
}

impl Lane {
    /// The queue `kind` of `common`'s factory on `device`, its fence and a
    /// status array of `capacity` entries, and one for a second try. The queue declares the one format
    /// it serves: DirectStorage sets up that decompressor alone.
    pub(super) fn create(common: &Arc<Common>, kind: LoadLane, device: &ID3D12Device, capacity: u16) -> Result<Self, Refusal> {
        let name = match kind {
            LoadLane::Textures => c"enginehook-textures",
            LoadLane::Buffers => c"enginehook-buffers",
            LoadLane::TextureBc => c"vint-textures-bc",
        };
        let (source_type, format) = match (common.direct.is_some(), kind) {
            (false, _) => (ffi::SOURCE_FILE, ffi::FORMAT_GDEFLATE),
            (true, LoadLane::Buffers) => (ffi::SOURCE_FILE, ffi::FORMAT_ZLIB),
            (true, LoadLane::Textures) => (ffi::SOURCE_MEMORY, ffi::FORMAT_TEXTURE),
            (true, LoadLane::TextureBc) => (ffi::SOURCE_MEMORY, ffi::FORMAT_BC),
        };
        let desc = ffi::QueueDesc1 {
            source_type,
            capacity,
            priority: ffi::PRIORITY_NORMAL,
            name: name.as_ptr().cast(),
            device: device.as_raw(),
            compression_format: format as u8,
            uses_gacl_shuffle: 0,
        };
        let mut raw: *mut c_void = std::ptr::null_mut();
        // SAFETY: a valid descriptor and out pointer.
        let hr = unsafe { common.factory.CreateQueue1(&desc, &IDStorageQueue2::IID, &mut raw) };
        if hr.is_err() || raw.is_null() {
            tracing::error!(why = QUEUE_FAILED.name(), lane = kind.name(), hresult = hr.0, "DirectStorage queue");
            return Err(QUEUE_FAILED);
        }
        // SAFETY: an owned reference to the requested interface.
        let queue = unsafe { IDStorageQueue2::from_raw(raw) };
        let mut raw: *mut c_void = std::ptr::null_mut();
        // SAFETY: a valid out pointer; a NUL-terminated name.
        let hr = unsafe { common.factory.CreateStatusArray(u32::from(capacity) + 1, PCSTR(name.as_ptr().cast()), &IDStorageStatusArray::IID, &mut raw) };
        if hr.is_err() || raw.is_null() {
            tracing::error!(why = STATUS_CREATE.name(), lane = kind.name(), hresult = hr.0, "DirectStorage status array");
            // SAFETY: the queue is closed once, before its implementation unloads.
            unsafe { queue.Close() };
            return Err(STATUS_CREATE);
        }
        // SAFETY: an owned reference to the requested interface.
        let status = unsafe { IDStorageStatusArray::from_raw(raw) };
        // SAFETY: a live device.
        let fence = unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }.map_err(|_| FENCE_CREATE);
        let (fence, again) = match fence.and_then(|fence| Ok((fence, Again::create(device, u32::from(capacity))?))) {
            Ok(fences) => fences,
            Err(why) => {
                // SAFETY: as above.
                unsafe { queue.Close() };
                return Err(why);
            }
        };
        let ordered = Ordered {
            queue,
            value: 0,
            ledger: Ledger::new(u32::from(capacity)),
            recipes: VecDeque::new(),
            open: None,
            room: Room::default(),
            backlog: VecDeque::new(),
            signalled: 0,
            again: None,
            stopping: false,
        };
        crate::console::queue::ledger::storage_lane(kind, &fence);
        Ok(Lane {
            kind,
            ordered: Mutex::new(ordered),
            wake: Condvar::new(),
            open_batch: AtomicBool::new(false),
            fence,
            status,
            again,
            unsubmitted: AtomicU32::new(0),
            proven: AtomicU64::new(0),
            common: Arc::clone(common),
        })
    }

    pub(super) fn input(&self, load: &Load, target: Target<'_>) -> Result<Input, Refusal> {
        if matches!(load.codec, StoredCodec::Texture | StoredCodec::TextureBc) {
            let source = self.common.direct.as_ref().ok_or(direct::FORMAT)?.book.resolve(load)?;
            let Target::Subresources { first, count, .. } = target else { return Err(LOAD_SIZE) };
            if load.dst != (Dst::Texture { first, count, top: 0 }) {
                return Err(LOAD_SIZE);
            }
            let request = make_request(load, target, ffi::SOURCE_MEMORY, source.span());
            Ok(Input { request, file: None, recipe: Some(source) })
        } else {
            let file = self.file(load.file).ok_or(UNKNOWN_FILE)?;
            let request = request(load, &file, target);
            Ok(Input { request, file: Some(file), recipe: None })
        }
    }

    pub(super) fn load(&self, load: &Load, target: Target<'_>) -> Result<u64, Refusal> {
        if !format_allowed(self.common.direct.is_some(), self.kind, load.codec) {
            return Err(super::direct::FORMAT);
        }
        if matches!(load.codec, StoredCodec::Zlib | StoredCodec::Plain) && (load.stored_len > self.common.staging || !matches!(target, Target::Buffer { .. })) {
            return Err(LOAD_SIZE);
        }
        if load.codec == StoredCodec::Plain && load.stored_len != load.raw_len {
            return Err(LOAD_SIZE);
        }
        if load.stored_len == 0 || load.raw_len == 0 || load.raw_len > self.common.staging {
            return Err(LOAD_SIZE);
        }
        if let Target::Subresources { count: 0, .. } = target {
            return Err(LOAD_SIZE);
        }
        let Input { request, file, recipe } = self.input(load, target)?;
        let resource = match target {
            Target::Buffer { resource, .. } | Target::Subresources { resource, .. } => resource,
        };
        let mut ordered = self.lock();
        let value = loop {
            if let Some(open) = ordered.open {
                break open.value;
            }
            if !ordered.ledger.full() {
                let value = ordered.value.checked_add(1).filter(|&v| v != u64::MAX).ok_or(FENCE_FAILED)?;
                ordered.value = value;
                ordered.ledger.open();
                ordered.open = Some(Open { value, loads: 0 });
                self.open_batch.store(true, Ordering::Release);
                break value;
            }
            ordered = self.free_entry(ordered)?;
        };
        let slot = ordered.ledger.slot(value);
        ordered.ledger.push(Record {
            value,
            slot,
            file: load.file,
            offset: load.offset,
            stored_len: load.stored_len,
            raw_len: load.raw_len,
            codec: load.codec,
            // The backend's target includes the physical lead of a placed
            // buffer. A retry must write the very same physical bytes.
            dst: match target {
                Target::Buffer { offset, .. } => Dst::Buffer { offset },
                Target::Subresources { .. } => load.dst,
            },
            resource: resource.as_raw() as usize,
            enqueued: enginehook_telemetry::stamp(),
            at_ms: enginehook_contract::progress::now_ms(),
        });
        #[cfg(feature = "telemetry")]
        if let Some(flow) = &self.common.flow {
            flow.handed(self.kind, value, load);
        }
        if let Some(source) = recipe {
            ordered.recipes.push_back((value, source));
        }
        self.request_locked(&mut ordered, &request, file, resource);
        let full = ordered.open.as_mut().map(|open| {
            open.loads += 1;
            open.full()
        });
        if full == Some(true) {
            self.close_locked(&mut ordered);
        }
        drop(ordered);
        count!(STORAGE_SUBMITTED);
        count!(STORAGE_BYTES, u64::from(load.raw_len));
        if request.options[1] & 1 == ffi::SOURCE_FILE {
            // An eight-byte recipe is not the archive size.
            count!(STORAGE_STORED, u64::from(load.stored_len));
            note_repeat(load);
        }
        Ok(value)
    }

    pub(super) fn file(&self, id: u32) -> Option<IDStorageFile> {
        let files = self.common.files.lock().unwrap_or_else(|p| p.into_inner());
        files.get(id as usize).map(|(file, _)| file.clone())
    }

    /// The request goes to the queue when nothing is deferred and it fits
    /// with its batch's close reserved; else, in order, to the worker.
    pub(super) fn request_locked(&self, ordered: &mut Ordered, request: &ffi::Request, file: Option<IDStorageFile>, resource: &ID3D12Resource) {
        let queue = &ordered.queue;
        if ordered.backlog.is_empty() && ordered.room.take(Need::Request, || deferred::empty_slots(queue)) {
            deferred::enqueue_request(&ordered.queue, request);
            self.unsubmitted.fetch_add(1, Ordering::AcqRel);
        } else {
            ordered.backlog.push_back(Op::Request { request: *request, _file: file, _resource: resource.clone() });
            count!(STORAGE_DEFERRED);
            self.wake.notify_one();
        }
    }

    /// Closes the open batch, if there is one.
    pub(super) fn close_locked(&self, ordered: &mut Ordered) {
        let Some(open) = ordered.open.take() else {
            return;
        };
        self.open_batch.store(false, Ordering::Release);
        count!(STORAGE_BATCHES);
        let slot = ordered.ledger.slot(open.value);
        self.end_locked(ordered, Close { slot, value: open.value, again: false });
    }

    /// A batch's status entry and fence signal, on the queue (its room was
    /// reserved by its loads) or after them at the worker.
    pub(super) fn end_locked(&self, ordered: &mut Ordered, close: Close) {
        let queue = &ordered.queue;
        if ordered.backlog.is_empty() && ordered.room.take(Need::Close, || deferred::empty_slots(queue)) {
            deferred::enqueue_close(self, &ordered.queue, close);
            ordered.ended(close);
            self.unsubmitted.fetch_add(1, Ordering::AcqRel);
        } else {
            ordered.backlog.push_back(Op::Close(close));
            count!(STORAGE_DEFERRED);
            self.wake.notify_one();
        }
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, Ordered> {
        self.ordered.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Every status entry belongs to an unproven batch (none is open: the
    /// caller checked): submit, retire what is proven, and while none is free
    /// wait for the oldest batch ([`wait_passed`]).
    fn free_entry<'a>(&'a self, mut ordered: std::sync::MutexGuard<'a, Ordered>) -> Result<std::sync::MutexGuard<'a, Ordered>, Refusal> {
        self.submit_locked(&ordered);
        self.retire_locked(&mut ordered);
        if !ordered.ledger.full() {
            return Ok(ordered);
        }
        count!(STORAGE_STATUS_WAIT);
        let oldest = ordered.ledger.oldest().expect("a full ledger has an oldest request");
        let again = ordered.again;
        drop(ordered);
        self.wait_try(again, oldest)?;
        let mut ordered = self.lock();
        self.retire_locked(&mut ordered);
        // A second try that began just now is waited for on its own fence.
        if ordered.ledger.stuck_at(oldest) && ordered.again == again {
            return Err(self.unwritten());
        }
        Ok(ordered)
    }

    pub(super) fn submit_locked(&self, ordered: &Ordered) {
        if self.unsubmitted.swap(0, Ordering::AcqRel) != 0 {
            count!(STORAGE_SUBMITS);
            // SAFETY: a live queue, under `ordered`.
            enginehook_telemetry::doing::during(enginehook_telemetry::doing::Doing::Storage, || unsafe { ordered.queue.Submit() });
        }
    }

    /// Retires the requests the fence passed whose status is a success. A
    /// batch that failed is read once more; a second failure is the STRICT
    /// STOP naming it.
    fn retire_locked(&self, ordered: &mut Ordered) {
        // SAFETY: a live fence.
        let done = unsafe { self.fence.GetCompletedValue() };
        if done == u64::MAX {
            // A removed device: the upload clock reports it; nothing is proven.
            return;
        }
        self.retire_upto(ordered, done);
    }

    /// [`Self::retire_locked`] with the fence read at `done`.
    pub(super) fn retire_upto(&self, ordered: &mut Ordered, done: u64) {
        let again = ordered.again.map(|value| (ordered.ledger.slot(value), self.second_status(value)));
        let read = |slot: u32| match again {
            Some((own, second)) if own == slot => second,
            // SAFETY: entries this ledger enqueued (index < capacity).
            _ => unsafe { self.status.GetHResult(slot) }.0,
        };
        let (proven, failed) = ordered.ledger.retire(done, read);
        if let Some(value) = proven {
            self.second_done(ordered, value);
            while ordered.recipes.front().is_some_and(|(v, _)| *v <= value) {
                ordered.recipes.pop_front();
            }
            self.proven.fetch_max(value, Ordering::AcqRel);
        }
        if let Some(failed) = failed {
            // Asked after the status: a device lost since the fence was read
            // fails what was on its way, and no file is at fault.
            if self.device_lost() {
                return;
            }
            let record = error_record(&ordered.queue);
            let (path, last_path) = {
                let files = self.common.files.lock().unwrap_or_else(|p| p.into_inner());
                let path = |file: u32| {
                    if file == u32::MAX { "texture-recipe".into() } else { files.get(file as usize).map(|(_, p)| p.clone()).unwrap_or_default() }
                };
                (path(failed.first.file), path(failed.last.file))
            };
            let failures = record.as_ref().map_or(0, |r| r.failures);
            if ordered.again == Some(failed.first.value) {
                let named = record.as_ref().filter(|r| r.command == ffi::COMMAND_REQUEST).map(|r| &r.request);
                let named = named.filter(|r| {
                    let memory = r.options[1] & 1 == ffi::SOURCE_MEMORY;
                    let key = if memory { r.cancellation_tag } else { r.source[1] };
                    ordered.ledger.batch(failed.first.value).any(|l| {
                        matches!(l.codec, StoredCodec::Texture | StoredCodec::TextureBc) == memory
                            && l.offset == key && l.resource as u64 == r.destination[0]
                    })
                });
                let failed_path = named.filter(|r| r.options[1] & 1 == ffi::SOURCE_FILE).and_then(|r| {
                    let files = self.common.files.lock().unwrap_or_else(|p| p.into_inner());
                    files.iter().find(|(f, _)| f.as_raw() as u64 == r.source[0]).map(|(_, path)| path.clone())
                }).unwrap_or_default();
                request_failed(self.kind, failed, &path, &last_path, failures, named, &failed_path);
            }
            tracing::warn!(
                queue = self.kind.name(),
                value = failed.first.value,
                hresult = format_args!("{:#010x}", failed.hresult),
                batch_loads = failed.loads,
                failures,
                file = %path.display(),
                last_file = %last_path.display(),
                "DirectStorage: a batch failed, it is read once more"
            );
            self.read_again(ordered, &failed);
        }
    }

    /// Closes the open batch and submits what was enqueued (nothing: nothing).
    pub(super) fn flush(&self) {
        if self.open_batch.load(Ordering::Acquire) || self.unsubmitted.load(Ordering::Acquire) != 0 {
            let mut ordered = self.lock();
            self.close_locked(&mut ordered);
            self.submit_locked(&ordered);
        }
    }

    /// The newest value proven, its request on its way: for who waits for it.
    pub(crate) fn proven(&self) -> u64 {
        // A reader of the proof that finds work nobody sent: the net under
        // the rule "the engine's end of a batch submits", counted to know if it is used.
        if self.open_batch.load(Ordering::Acquire) || self.unsubmitted.load(Ordering::Acquire) != 0 {
            count!(STORAGE_PROOF_FLUSH);
        }
        self.flush();
        self.landed()
    }

    /// The newest value proven as last read: one load.
    pub(crate) fn proven_seen(&self) -> u64 {
        self.proven.load(Ordering::Acquire)
    }

    /// The newest value proven now, of what the queue was handed. Submits
    /// nothing.
    pub(crate) fn landed(&self) -> u64 {
        // SAFETY: a live fence.
        let done = unsafe { self.fence.GetCompletedValue() };
        let proven = self.proven.load(Ordering::Acquire);
        if done == u64::MAX || done <= proven {
            return proven;
        }
        let mut ordered = self.lock();
        self.retire_locked(&mut ordered);
        drop(ordered);
        self.proven.load(Ordering::Acquire)
    }

    /// Waits on the CPU until `proof` is proven. No bound of its own: how long
    /// the host's I/O takes is not a failure. The proof, the failed request's
    /// stop or a removed device ends it.
    pub(crate) fn wait(&self, proof: u64) -> Result<(), Refusal> {
        if self.proven() >= proof {
            return Ok(());
        }
        let mut waited = None;
        loop {
            let (proven, again) = {
                let mut ordered = self.lock();
                self.retire_locked(&mut ordered);
                (self.proven.load(Ordering::Acquire), ordered.again)
            };
            if proven >= proof {
                return Ok(());
            }
            // The fence this waited for passed and its status says nothing.
            if waited == Some(again) {
                return Err(self.unwritten());
            }
            waited = Some(again);
            self.wait_try(again, proof).inspect_err(|why| {
                tracing::error!(why = why.name(), proof, "DirectStorage proof not reached");
            })?;
        }
    }

    /// Whether the device is gone, reported if so: a removed device completes
    /// every fence, and a call that saw the loss first leaves its reason.
    fn device_lost(&self) -> bool {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: a live fence, and an out slot for the device it is of.
        let done = unsafe {
            let _ = self.fence.GetDevice(&mut device);
            self.fence.GetCompletedValue()
        };
        let reason = device.map_or(0, |device| crate::removal::report(&device, "a DirectStorage status"));
        done == u64::MAX || reason != 0
    }

    /// Why a fence that passed proved nothing: the device is gone, or its
    /// status entry says nothing.
    #[cold]
    fn unwritten(&self) -> Refusal {
        if self.device_lost() { FENCE_FAILED } else { STATUS_UNWRITTEN }
    }

    /// Waits for the next answer on the way to the batch `value`: the second
    /// try in front of it (`again`), else its own signal.
    fn wait_try(&self, again: Option<u64>, value: u64) -> Result<(), Refusal> {
        match again {
            Some(again) => wait_passed(&self.again.fence, again),
            None => wait_passed(&self.fence, value),
        }
    }
}

/// Waits on the CPU until `fence` passes `value`.
///
/// Not timed: how long a disk takes (a drive that spins up, a scan, a full
/// request queue) is not a failure, and a PC title waits for it. DirectStorage
/// itself ends the wait: it signals the fence after a failed request too
/// (the batch's status then tells), and a removed device completes every
/// fence ([`FENCE_FAILED`]). The wait is listed for the watchdog, which stops
/// by name when the title makes no progress behind it.
pub(super) fn wait_passed(fence: &ID3D12Fence, value: u64) -> Result<(), Refusal> {
    let _waiting = enginehook_contract::progress::waiting(
        enginehook_contract::progress::STORAGE_WAIT,
        value,
        fence.as_raw() as usize,
        Some(crate::fence::completed_of_raw),
    );
    crate::fence::block_until(fence, value).map_err(|_| WAIT_EVENT)?;
    // SAFETY: a live fence.
    match unsafe { fence.GetCompletedValue() } {
        u64::MAX => Err(FENCE_FAILED),
        _ => Ok(()),
    }
}

impl Drop for Lane {
    /// Closes the queue; the COM references then drop in field order and
    /// [`Common`] (the last field) after them.
    fn drop(&mut self) {
        let ordered = self.ordered.get_mut().unwrap_or_else(|p| p.into_inner());
        if let Some(pump) = &self.common.direct {
            // Close may cancel unfinished requests. The owner submitted all
            // work before joining the deferred worker. Let its signals pass
            // and end every loan of staging memory before closing the queue.
            // Every active lane borrows the pump. Normally it joins only
            // after all of them have closed. A removed device completes
            // every fence early; drain outstanding loans before any close.
            let settle = |fence: &ID3D12Fence, value: u64| {
                if wait_passed(fence, value).is_err() {
                    // SAFETY: a live fence. Even an event creation failure
                    // must not release a staging pointer before its signal.
                    while unsafe { fence.GetCompletedValue() } < value {
                        std::thread::yield_now();
                    }
                    // SAFETY: same fence.
                    if unsafe { fence.GetCompletedValue() } == u64::MAX {
                        pump.finish();
                    }
                }
            };
            if ordered.signalled != 0 {
                settle(&self.fence, ordered.signalled);
            }
            if let Some(value) = ordered.again && ordered.backlog.is_empty() {
                settle(&self.again.fence, value);
            }
        }
        // SAFETY: the queue is closed once, before its implementation unloads.
        unsafe { ordered.queue.Close() };
    }
}
