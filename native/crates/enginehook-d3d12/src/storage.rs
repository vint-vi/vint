//! Stored content straight into GPU resources: PC DirectStorage 1.4 queues
//! bound to the device, GDeflate decompressed on the GPU, completion proven by
//! this module's own fences.
//!
//! VINT, 2026-12-31. Converted content has texture and buffer queues.
//! Direct uses two texture queues (plain/zlib and BC) from retained
//! memory recipes and one file queue for geometry. A queue signals in order,
//! so on a shared one a texture would wait for the buffers ahead of it. Queues
//! of one factory share its D3D12 queues and staging memory.
//!
//! VINT, 2026-12-30. In Direct mode the buffer queue accepts archive
//! spans. DirectStorage stages zlib, our pool inflates it into the runtime's
//! memory and DirectStorage copies it to the resource. A [`Load`] names
//! a file this module opened, the stored range, the decompressed size and the
//! destination (a buffer range, or a range of texture subresources whose
//! stored image is the `GetCopyableFootprints` layout at base offset 0, i.e.
//! `DSTORAGE_REQUEST_DESTINATION_MULTIPLE_SUBRESOURCES_RANGE`).
//!
//! **Batches** (`entries.rs`): loads join
//! the open batch and answer its fence value. The batch closes with one
//! `EnqueueStatus` (its own status entry) and one `EnqueueSignal(fence,
//! value)` when [`GpuStorage::flush`] runs (the end of a caller's drain call,
//! or any reader of the proof) or once it holds `BATCH_LOADS` loads. Values
//! are in order. DirectStorage signals the fence only after every request
//! before the signal completed, and writes the status entry before it.
//!
//! **A full queue never blocks the caller.** Every entry takes a queue slot until it
//! completes and an enqueue with no free slot blocks. A load is enqueued on
//! the caller's thread only when it fits with its batch's close reserved
//! (the queue's real empty slots, `IDStorageQueue::Query`); otherwise it and
//! every later entry go, in order, to the storage worker (`deferred.rs`),
//! which enqueues them as slots free. The value is answered at once and
//! signalled only after its request entered the queue. The one wait left is
//! a status array with every entry in an unproven batch (`Lane::free_entry`,
//! counted as `storage/status-wait`; 0 in the city flights).
//!
//! **Proof** ([`GpuStorage::proven`]): a value counts only once the fence
//! passed it **and** its batch's status is a success. A failed batch is read
//! once more (`again.rs`); a second failure is the STRICT STOP
//! `storage-request-failed` naming that batch's loads (file, offset, sizes,
//! destination of its first and last load), before any value at or past it is
//! answered: content that never arrived is never declared ready.
//!
//! **Submit.** `load` only enqueues. [`GpuStorage::flush`] closes the open
//! batch and submits; the worker submits what it enqueued.
//!
//! The DLLs are loaded from a directory the caller names (never the
//! environment); `dstoragecore.dll` must sit beside `dstorage.dll`.

mod again;
mod deferred;
mod direct;
pub use direct::{enable_direct, inflate_geometry};
pub(crate) use direct::enabled as direct_enabled;
mod entries;
mod ffi;
#[cfg(feature = "telemetry")]
mod flow;
mod lane;
mod ledger;
mod memory;
pub use memory::TextureLoad;
mod state;
mod support;
#[cfg(feature = "telemetry")]
pub(crate) use flow::line as flow_line;
pub use support::runtime_version;
#[cfg(feature = "diagnostics")]
pub(crate) use state::{error_line, state_line};
pub(crate) use state::{look, loss_report};
#[cfg(test)]
mod tests;
#[cfg(test)]
#[path = "storage/tests/again.rs"]
mod tests_again;
#[cfg(test)]
mod tests_queues;
#[cfg(test)]
mod tests_memory;

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use enginehook_contract::plan::{Dst, Load, LoadLane, StoredCodec};
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};
use windows::Win32::Foundation::{E_NOINTERFACE, FreeLibrary, HMODULE};
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Fence, ID3D12Resource};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LoadLibraryExW,
};
use windows::core::{Interface, PCSTR, PCWSTR};

use ffi::{IDStorageFactory1, IDStorageFile};
pub(crate) use lane::Lane;

use crate::resource::loads::Disk;

counters! {
    pub STORAGE_REQUESTS = "storage/requests";
    pub STORAGE_SUBMITTED = "storage/submitted";
    // `Submit` calls: one per caller batch, not per request.
    pub STORAGE_SUBMITS = "storage/submits";
    // Of those and of the batch closes: the ones a reader of the proof had
    // to make because no end of a batch had (`Lane::proven`).
    pub STORAGE_PROOF_FLUSH = "storage/proof-flush";
    // Loads that waited on the CPU for a free status entry.
    pub STORAGE_STATUS_WAIT = "storage/status-wait";
    // Batch closes (one status write + one signal each).
    pub STORAGE_BATCHES = "storage/batches";
    // Time inside the enqueue calls (request, status + signal).
    pub STORAGE_ENQUEUE_TIME = "storage/enqueue-time";
    // Enqueue calls that took 1 ms or more (a full queue blocked them).
    pub STORAGE_ENQUEUE_STALL = "storage/enqueue-stall";
    // Entries handed to the storage worker because they did not fit.
    pub STORAGE_DEFERRED = "storage/deferred";
    // Worker waits for DirectStorage to free queue slots.
    pub STORAGE_WORKER_WAIT = "storage/worker-wait";
    // Batches read a second time after a failure.
    pub STORAGE_AGAIN = "storage/read-again";
    pub STORAGE_REFUSED = "storage/refused";
    pub STORAGE_BYTES = "storage/raw-bytes";
    // Bytes read from disk (`raw-bytes` counts them decompressed).
    pub STORAGE_STORED = "storage/stored-bytes";
    // Time from the enqueue of a load to its proof read.
    pub STORAGE_LATENCY = "storage/load-latency";
    // A run that watches the staging (`flow.rs`): the stretches with loads on
    // their way, by who worked.
    pub STORAGE_BOTH = "storage/disk-and-gpu";
    pub STORAGE_DISK_ALONE = "storage/disk-alone";
    pub STORAGE_STAGING_FULL = "storage/gpu-alone-staging-full";
    pub STORAGE_STAGING_ROOM = "storage/gpu-alone-staging-room";
    pub STORAGE_LAST = "storage/gpu-alone-all-read";
    pub STORAGE_NEITHER = "storage/neither";
    // Loads of a range loaded before (units = stored bytes), and of those the
    // ones within `SOON_MS`: content the title dropped and asked for again.
    pub STORAGE_REPEAT = "storage/repeat";
    pub STORAGE_REPEAT_SOON = "storage/repeat-soon";
}

/// `dstorage.dll`, `dstoragecore.dll` or `DStorageGetFactory` missing.
pub const UNAVAILABLE: Refusal = Refusal::new("storage-unavailable");
/// `DStorageSetConfiguration` refused: this process already holds the runtime's
/// factory.
pub const CONFIGURE_FAILED: Refusal = Refusal::new("storage-configure-failed");
/// The DirectStorage beside the program is older than 1.4: its factory has no
/// `IDStorageFactory1`.
pub const RUNTIME_OLD: Refusal = Refusal::new("storage-runtime-older-than-1-4");
/// A zero staging size or a queue capacity outside `0x80..=0x2000`.
pub const CREATE_FAILED: Refusal = Refusal::new("storage-create-failed");
/// `SetStagingBufferSize` refused the size.
pub const STAGING_FAILED: Refusal = Refusal::new("storage-staging-size");
/// `CreateQueue1` refused the descriptor.
pub const QUEUE_FAILED: Refusal = Refusal::new("storage-queue-create");
/// `CreateFence` failed.
pub const FENCE_CREATE: Refusal = Refusal::new("storage-fence-create");
/// `OpenFile` refused the path.
pub const OPEN_FAILED: Refusal = Refusal::new("storage-open-failed");
/// A load names a file id this module never opened.
pub const UNKNOWN_FILE: Refusal = Refusal::new("storage-unknown-file");
/// A load with zero stored or decompressed bytes, or over the staging size.
pub const LOAD_SIZE: Refusal = Refusal::new("storage-load-size");
/// A batch's status is a failure on its second try too: the STRICT STOP naming
/// it.
pub const REQUEST_FAILED: Refusal = Refusal::new("storage-request-failed");
/// `CreateStatusArray` failed.
pub const STATUS_CREATE: Refusal = Refusal::new("storage-status-create");
/// The fence passed a batch and its status entry is still pending: the
/// status array and the fence disagree.
pub const STATUS_UNWRITTEN: Refusal = Refusal::new("storage-status-unwritten");
/// The host refused the event a CPU wait for a proof needs.
pub const WAIT_EVENT: Refusal = Refusal::new("storage-wait-event");
/// The storage worker thread could not be started.
pub const WORKER_SPAWN: Refusal = Refusal::new("storage-worker-spawn");
/// The fence was signalled past `u64::MAX - 1` or the device was removed.
pub const FENCE_FAILED: Refusal = Refusal::new("storage-fence-failed");

/// What a load writes: a buffer range or texture subresources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target<'a> {
    Buffer { resource: &'a ID3D12Resource, offset: u64 },
    Subresources { resource: &'a ID3D12Resource, first: u32, count: u32 },
}

impl<'a> Target<'a> {
    /// The target of `dst` on `resource`.
    pub fn of(resource: &'a ID3D12Resource, dst: Dst) -> Self {
        match dst {
            Dst::Buffer { offset } => Target::Buffer { resource, offset },
            Dst::Texture { first, count, .. } => Target::Subresources { resource, first, count },
        }
    }
}

/// What the queues share: the factory with its staging size, the opened files
/// and the modules.
struct Common {
    /// All lanes keep the decoder alive until their queues have closed.
    /// Its last job and COM reference go before the factory and modules.
    direct: Option<direct::Pump>,
    factory: IDStorageFactory1,
    /// Opened files and the paths they name (for a failure report).
    files: Mutex<Vec<(IDStorageFile, std::path::PathBuf)>>,
    staging: u32,
    /// Who works while content loads (`flow.rs`), in a run that asks.
    #[cfg(feature = "telemetry")]
    flow: Option<Arc<flow::Flow>>,
    /// Last: dropped after every COM reference above.
    _modules: Modules,
}

// SAFETY: DirectStorage factory and file objects are free-threaded; the
// modules are freed only in `Drop`, after every reference.
unsafe impl Send for Common {}
// SAFETY: as above.
unsafe impl Sync for Common {}

impl Drop for Common {
    /// Closes the files; the modules ([`Modules`], the last field) unload
    /// after every reference.
    fn drop(&mut self) {
        for (file, _) in self.files.get_mut().unwrap_or_else(|p| p.into_inner()).iter() {
            // SAFETY: a file of ours, closed once.
            unsafe { file.Close() };
        }
    }
}

/// A queue and the storage worker that enqueues what did not fit.
struct LaneOwner {
    lane: Arc<Lane>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl LaneOwner {
    fn start(lane: Lane) -> Result<Self, Refusal> {
        let lane = Arc::new(lane);
        state::watch(&lane);
        let name = format!("storage-{}", lane.kind.name());
        let run = Arc::clone(&lane);
        match std::thread::Builder::new().name(name).spawn(move || deferred::run(run)) {
            Ok(worker) => Ok(Self { lane, worker: Some(worker) }),
            Err(error) => {
                tracing::error!(why = WORKER_SPAWN.name(), %error, "DirectStorage worker");
                Err(WORKER_SPAWN)
            }
        }
    }
}

impl Drop for LaneOwner {
    /// Stops the worker once it enqueued everything deferred, then drops
    /// this owner's reference (the uploads may hold the queue longer).
    fn drop(&mut self) {
        if self.lane.common.direct.is_some() {
            self.lane.flush();
        }
        self.lane.lock().stopping = true;
        self.lane.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// One DirectStorage factory for the device and a queue per [`LoadLane`].
pub struct GpuStorage {
    /// First: its thread ends before the queues go.
    #[cfg(feature = "telemetry")]
    _watch: Option<flow::Watch>,
    /// At each lane's index.
    lanes: Vec<LaneOwner>,
    common: Arc<Common>,
}

fn free(module: HMODULE) {
    // SAFETY: a module loaded by `load_module`, freed once by its owner.
    let _ = unsafe { FreeLibrary(module) };
}

fn load_module(dir: &Path, name: &str) -> Result<HMODULE, Refusal> {
    let mut path: std::path::PathBuf = dir.components().collect();
    path.push(name);
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: a NUL-terminated path that outlives the call.
    unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) }
        .map_err(|_| UNAVAILABLE)
}

impl GpuStorage {
    /// Loads DirectStorage from `dll_dir`, sets its staging buffer to
    /// `staging` bytes (the largest decompressed request) and creates a
    /// queue per [`LoadLane`] on `device`, each with its fence and a status
    /// array of `capacity` entries. The configuration and the staging size
    /// belong to the process-wide DirectStorage factory: a second
    /// `GpuStorage` while one is open is refused ([`CONFIGURE_FAILED`]).
    pub fn open(dll_dir: &Path, device: &ID3D12Device, staging: u32, capacity: u16) -> Result<Self, Refusal> {
        Self::open_mode(dll_dir, device, staging, capacity, direct::enabled())
    }

    fn open_mode(dll_dir: &Path, device: &ID3D12Device, staging: u32, capacity: u16, direct: bool) -> Result<Self, Refusal> {
        let core = load_module(dll_dir, "dstoragecore.dll")?;
        let module = load_module(dll_dir, "dstorage.dll").inspect_err(|_| free(core))?;
        // On a refusal `create` dropped what it made; the modules go last.
        let modules = Modules { module, core };
        use crate::machine::memory::shared_ledger::{Item, around, made};
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::StorageOpen);
        let storage = around(Item::Storage, || Self::create(modules, device, staging, capacity, direct))?;
        made(Item::Storage, u64::from(staging));
        Ok(storage)
    }

    fn create(modules: Modules, device: &ID3D12Device, staging: u32, capacity: u16, direct: bool) -> Result<Self, Refusal> {
        if staging == 0 || !(ffi::MIN_CAPACITY..=ffi::MAX_CAPACITY).contains(&capacity) {
            return Err(CREATE_FAILED);
        }
        // Before the process's first factory: the configuration cannot change
        // while one is held.
        // SAFETY: a live module; a NUL-terminated export name.
        let proc = unsafe { GetProcAddress(modules.module, PCSTR(c"DStorageSetConfiguration".as_ptr().cast())) }.ok_or(UNAVAILABLE)?;
        // SAFETY: the export's signature in dstorage.h.
        let configure: ffi::SetConfiguration = unsafe { std::mem::transmute(proc) };
        // The runtime reports its use from the player's PC unless told not to.
        let configuration = ffi::Configuration { disable_telemetry: 1, ..Default::default() };
        // SAFETY: a record of the header's layout.
        let hr = unsafe { configure(&configuration) };
        if hr.is_err() {
            tracing::error!(why = CONFIGURE_FAILED.name(), hresult = hr.0, "DirectStorage configuration");
            return Err(CONFIGURE_FAILED);
        }
        // SAFETY: a live module; a NUL-terminated export name.
        let proc = unsafe { GetProcAddress(modules.module, PCSTR(c"DStorageGetFactory".as_ptr().cast())) }.ok_or(UNAVAILABLE)?;
        // SAFETY: the export's signature in dstorage.h.
        let get: ffi::GetFactory = unsafe { std::mem::transmute(proc) };
        let mut raw: *mut c_void = std::ptr::null_mut();
        // SAFETY: a valid out pointer and the interface we bind.
        let hr = unsafe { get(&IDStorageFactory1::IID, &mut raw) };
        if hr.is_err() || raw.is_null() {
            let why = if hr == E_NOINTERFACE { RUNTIME_OLD } else { UNAVAILABLE };
            tracing::error!(why = why.name(), hresult = hr.0, "DirectStorage factory");
            return Err(why);
        }
        // SAFETY: an owned reference to the requested interface.
        let factory = unsafe { IDStorageFactory1::from_raw(raw) };
        // SAFETY: plain calls on a live factory.
        let hr = unsafe { factory.SetStagingBufferSize(staging) };
        if hr.is_err() {
            tracing::error!(why = STAGING_FAILED.name(), hresult = hr.0, staging, "DirectStorage staging size");
            return Err(STAGING_FAILED);
        }
        let direct = direct.then(|| direct::Pump::start(&factory, staging)).transpose()?;
        let common = Arc::new(Common {
            factory,
            files: Mutex::new(Vec::new()),
            staging,
            #[cfg(feature = "telemetry")]
            // Only GPU-compressed file reads fit this disk/GPU estimator.
            flow: if direct.is_some() { None } else { flow::Flow::new(staging) },
            direct,
            _modules: modules,
        });
        let lane = |kind| Lane::create(&common, kind, device, capacity).and_then(LaneOwner::start);
        let mut lanes = vec![lane(LoadLane::Textures)?, lane(LoadLane::Buffers)?];
        if common.direct.is_some() {
            lanes.push(lane(LoadLane::TextureBc)?);
            support::log_direct(staging);
        } else {
            support::log(&lanes[0].lane.lock().queue, staging);
        }
        #[cfg(feature = "telemetry")]
        let _watch = common.flow.as_ref().map(|flow| flow.watch(lanes.iter().map(|owner| owner.lane.fence.clone()).collect()));
        Ok(Self {
            #[cfg(feature = "telemetry")]
            _watch,
            lanes,
            common,
        })
    }

    /// Opens `path` for loads; answers its file id.
    pub fn open_file(&self, path: &Path) -> Result<u32, Refusal> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut raw: *mut c_void = std::ptr::null_mut();
        // SAFETY: a NUL-terminated path and a valid out pointer.
        if unsafe { self.common.factory.OpenFile(PCWSTR(wide.as_ptr()), &IDStorageFile::IID, &mut raw) }.is_err() || raw.is_null() {
            return Err(OPEN_FAILED);
        }
        // SAFETY: an owned reference to the requested interface.
        let file = unsafe { IDStorageFile::from_raw(raw) };
        let mut files = self.common.files.lock().unwrap_or_else(|p| p.into_inner());
        files.push((file, path.to_path_buf()));
        u32::try_from(files.len() - 1).map_err(|_| OPEN_FAILED)
    }

    fn active(&self, lane: LoadLane) -> Option<&Arc<Lane>> {
        self.lanes.get(lane.index()).map(|owner| &owner.lane)
    }

    fn lane(&self, lane: LoadLane) -> &Arc<Lane> {
        &self.lanes[lane.index()].lane
    }

    /// The fence of an active lane (BC exists in Direct only); [`GpuStorage::load`] answers values on it.
    pub fn fence(&self, lane: LoadLane) -> &ID3D12Fence {
        &self.lane(lane).fence
    }

    /// The queues as the uploads ask them, by [`LoadLane::index`]
    /// (`UploadTimeline::bind_disks`).
    pub fn disks(&self) -> [Disk; LoadLane::COUNT] {
        LoadLane::ALL.map(|lane| self.active(lane).map_or_else(Disk::absent, |lane| Disk::lane(Arc::clone(lane))))
    }

    /// Waits on the CPU until the load `value` of `lane` is proven, as long as
    /// the disk takes.
    pub fn wait(&self, lane: LoadLane, value: u64) -> Result<(), Refusal> {
        if value == 0 { return Ok(()) }
        self.active(lane).ok_or(direct::FORMAT)?.wait(value)
    }

    /// The highest value the fence of `lane` completed (GPU decompression
    /// done; not yet a proof of success: [`Self::proven`]).
    pub fn completed(&self, lane: LoadLane) -> Result<u64, Refusal> {
        let Some(active) = self.active(lane) else { return Ok(0) };
        // SAFETY: a live fence.
        match unsafe { active.fence.GetCompletedValue() } {
            u64::MAX => Err(FENCE_FAILED),
            value => Ok(value),
        }
    }

    /// The highest value of `lane` proven: fence passed and every request up
    /// to it succeeded. Submits its enqueued requests first. A batch that
    /// failed twice is the STRICT STOP `storage-request-failed`.
    pub fn proven(&self, lane: LoadLane) -> u64 {
        self.active(lane).map_or(0, |lane| lane.proven())
    }

    /// [`Self::proven`] as last observed: one atomic load, no submit, no
    /// lock. For a stop or crash report.
    pub fn proven_seen(&self, lane: LoadLane) -> u64 {
        self.active(lane).map_or(0, |lane| lane.proven_seen())
    }

    /// Closes the open batches (their status and signal) and submits what was
    /// enqueued since the last submit (nothing open or enqueued: nothing).
    /// A caller's drain call ends with it.
    pub fn flush(&self) {
        for owner in &self.lanes {
            owner.lane.flush();
        }
    }

    /// Enqueues `load` into `target` in the open batch of its lane
    /// ([`Load::lane`]), or hands it to the worker when the queue has no
    /// room (module doc); does not submit. Answers the value of that lane's
    /// fence that proves the destination written (signalled when the batch
    /// closes). Checks every field before the first DirectStorage call.
    /// Never blocks in an enqueue.
    pub fn load(&self, load: &Load, target: Target<'_>) -> Result<u64, Refusal> {
        count!(STORAGE_REQUESTS);
        let result = self.active(load.lane()).ok_or(direct::FORMAT).and_then(|lane| lane.load(load, target));
        if result.is_err() {
            count!(STORAGE_REFUSED);
        }
        result
    }
}

/// The two DirectStorage modules, unloaded after every COM reference of the
/// [`Common`] state that holds them as its last field.
struct Modules {
    module: HMODULE,
    core: HMODULE,
}

impl Drop for Modules {
    fn drop(&mut self) {
        free(self.module);
        free(self.core);
    }
}
