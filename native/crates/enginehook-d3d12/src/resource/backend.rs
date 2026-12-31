//! The D3D12 implementation of the book's [`Backend`].
//!
//! `create` picks the memory from the plan's purpose; `upload` records the
//! copy into the uploader's open batch and returns its fence value without
//! waiting; `completed` is the uploader's fence and what each DirectStorage
//! queue proved; `queue_issued` /
//! `queue_completed` are the engine queues' clocks (direct and async
//! compute); `destroy` hands the book's last reference to the release
//! thread ([`super::release`]), which drops it off the frame thread. The
//! backend holds no resource table: the book is the only owner.

use std::sync::{Arc, OnceLock};

use enginehook_contract::plan::{AccelKind, AccelPlan, ArenaPlan, BufferPlan, Dst, Lifetime, Load, LoadLane, Plan, Published, Purpose};
use enginehook_contract::proof::Proof;
use enginehook_contract::refusal::Refusal;
use enginehook_core::budget::{GAUGE, MemoryUsage, engine_budget};
use enginehook_core::resources::{Backend, Measure, QueueUse};
use enginehook_telemetry::{count, counters, timed};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE, ID3D12Device,
};
use windows::core::Interface;

use super::alloc::{Allocation, Allocator, AllocatorConfig};
use crate::machine::memory::memory_detail::{Key, Placement};
use super::proven::ProofReader;
use super::recycle::Recycler;
use super::release::Releaser;
use super::buffer::HostBuffer;
use super::cpu::CpuBlock;
use super::upload::{Region, Uploader};
use crate::acceleration::Acceleration;
use crate::console::queue::RetireClocks;
use crate::queue::DirectQueue;
use crate::descriptor::arena_heap::{self, ArenaHost};
use crate::device::DeviceInfo;
use crate::residency::{Budget, BudgetNews};
use crate::texture::cpu::CpuSide;
use crate::storage::{GpuStorage, Target};
use crate::texture::{HostTexture, create_texture, stored, upload_texture_chain};

counters! {
    pub CREATE_BUFFER = "d3d12/create-buffer";
    pub CREATE_TEXTURE = "d3d12/create-texture";
    pub CREATE_CPU = "d3d12/create-cpu";
    pub UPLOAD_BYTES = "d3d12/upload-bytes";
    pub CREATE_ARENA = "d3d12/create-arena";
    pub DESTROY = "d3d12/destroy";
    // The backend's whole create of a texture / of a buffer the recycle
    // shelf did not answer (placement, view-free setup, mapping).
    pub CREATE_TEXTURE_TIME = "d3d12/create-texture-time";
    pub CREATE_BUFFER_FRESH_TIME = "d3d12/create-buffer-fresh-time";
    // `destroy` of one collect's batch: the shelf and the release hand-off.
    pub DESTROY_BATCH_TIME = "d3d12/destroy-batch-time";
    // Frames that heard from Windows that the memory budget changed.
    pub BUDGET_NEWS = "budget/news";
}

pub const UPLOAD_READBACK: Refusal = Refusal::new("upload-to-readback");
pub const UPLOAD_SHAPE: Refusal = Refusal::new("upload-dst-mismatch");
pub const UPLOAD_UNSUPPORTED: Refusal = Refusal::new("upload-unsupported-host");
pub const ACCEL_CREATE: Refusal = Refusal::new("acceleration-create");
pub const GPU_UPLOAD_REQUIRED: Refusal = Refusal::new("gpu-upload-required");
pub const BUDGET_UNAVAILABLE: Refusal = Refusal::new("budget-unavailable");
/// The OS budget does not cover the margin kept free of engine content
/// ([`enginehook_core::budget::margin`]): the card is too small to stream on.
pub const BUDGET_BELOW_MARGIN: Refusal = Refusal::new("budget-below-margin");
/// Content into the arena: the engine writes its own memory.
pub const UPLOAD_ARENA: Refusal = Refusal::new("upload-to-arena");
/// A second write into a CPU-written (`Purpose::Upload`) buffer through the
/// book: no engine ordering against its GPU readers is proven for it.
pub const UPLOAD_MAPPED_REWRITE: Refusal = Refusal::new("upload-mapped-rewrite");
/// Book content into a buffer the CPU rewrites through its lock
/// (`Purpose::Upload { persistent_map: false }`): its content comes only
/// from the lock's staging copies.
pub const UPLOAD_CPU_WRITTEN: Refusal = Refusal::new("upload-to-cpu-written-buffer");
/// A stored load before [`D3d12Backend::install_storage`].
pub const STORAGE_NOT_INSTALLED: Refusal = Refusal::new("storage-not-installed");
/// A second [`D3d12Backend::install_storage`].
pub const STORAGE_INSTALLED: Refusal = Refusal::new("storage-installed-twice");
/// A stored load into a host or destination it does not fit (a CPU block,
/// a mapped buffer or the arena, a buffer range past its end, a texture range
/// into a buffer).
pub const LOAD_SHAPE: Refusal = Refusal::new("storage-load-shape");
/// The release thread ([`super::release`]) could not be started.
pub const RELEASE_THREAD: Refusal = Refusal::new("release-thread-spawn");
/// The heap reserve thread ([`super::alloc::reserve_thread`]) could not be
/// started.
pub const RESERVE_THREAD: Refusal = Refusal::new("heap-reserve-thread-spawn");

/// The host object the book owns for one resource.
pub enum HostResource {
    Buffer(HostBuffer),
    Texture(HostTexture),
    Acceleration(Acceleration),
    Cpu(CpuBlock),
    /// The title's descriptor and node arena ([`Plan::Arena`]).
    Arena(ArenaHost),
}

/// One of these lives for every live resource (about 90,000 while playing):
/// what few of them have (staging, planes, companions) is behind a box.
const _: () = assert!(size_of::<HostResource>() <= 216);

impl HostResource {
    /// The native resource's address, as published; 0 for CPU memory.
    fn object(&self) -> usize {
        match self {
            HostResource::Buffer(b) => raw(b.resource()),
            HostResource::Texture(t) => raw(t.resource()),
            HostResource::Acceleration(a) => raw(a.resource()),
            HostResource::Cpu(_) => 0,
            HostResource::Arena(a) => raw(&a.resource),
        }
    }

    /// The object's memory as a failure report sizes it: bytes held, bytes
    /// behind the published CPU pointer and GPU address. Reads fields only.
    pub fn measure(&self, plan: &Plan) -> Measure {
        let plan_bytes = match plan {
            Plan::Buffer(b) => b.size,
            Plan::Acceleration(a) => a.size,
            Plan::Arena(a) => a.size(),
            Plan::Texture(_) => 0,
        };
        // The published CPU pointer is the RAM's; the card memory has its own.
        let plan_ram = if let Plan::Arena(a) = plan { a.ram() } else { 0 };
        match self {
            HostResource::Buffer(b) => {
                let staging = b.cpu().map_or(0, |w| w.mapped_len());
                let mapped_len = if b.mapped().is_null() { staging } else { b.size() };
                // A view's bytes are its source's.
                let bytes = if b.is_view() { 0 } else { b.size() + staging };
                Measure { bytes, mapped_len, gpu_len: b.size() }
            }
            HostResource::Texture(t) => Measure { bytes: t.bytes(), mapped_len: t.mapped_len(), gpu_len: 0 },
            HostResource::Acceleration(_) => Measure { bytes: plan_bytes, mapped_len: 0, gpu_len: plan_bytes },
            HostResource::Cpu(c) => Measure { bytes: c.size(), mapped_len: c.size(), gpu_len: 0 },
            HostResource::Arena(a) => Measure { bytes: plan_bytes, mapped_len: plan_ram, gpu_len: a.bytes },
        }
    }
}

impl HostResource {
    /// Where the object's memory lives, from its own fields (the measuring
    /// build's breakdown reads this; nothing else does).
    pub fn placement(&self, plan: &Plan) -> Placement {
        let placed = |kind: &'static str, a: Option<&Allocation>, cpu_bytes: u64| match a {
            Some(a) => Placement {
                key: Key { kind, class: Some(a.class()), category: Some(a.category()), dedicated: a.is_dedicated() },
                gpu_bytes: a.size(),
                cpu_bytes,
            },
            None => Placement {
                key: Key { kind, class: None, category: None, dedicated: false },
                gpu_bytes: 0,
                cpu_bytes,
            },
        };
        // A structure in the allocator's heaps is counted there; only a
        // committed one is memory outside it.
        let structure = |kind: &'static str, a: &Acceleration| {
            let (gpu, upload) = a.committed_bytes();
            match a.allocation() {
                Some(_) => placed(kind, a.allocation(), upload),
                None => Placement { key: Key { kind, class: None, category: None, dedicated: false }, gpu_bytes: gpu, cpu_bytes: upload },
            }
        };
        match (self, plan) {
            (HostResource::Buffer(b), _) => placed("buf", b.allocation(), b.cpu().map_or(0, |w| w.mapped_len())),
            (HostResource::Texture(t), _) => placed("tex", t.allocation(), t.mapped_len()),
            (HostResource::Acceleration(a), Plan::Acceleration(p)) => {
                let kind = match p.kind {
                    AccelKind::BottomLevel => "accel-bottom",
                    AccelKind::TopLevel => "accel-top",
                };
                structure(kind, a)
            }
            (HostResource::Acceleration(a), _) => structure("accel", a),
            (HostResource::Cpu(c), _) => placed("cpu", None, c.size()),
            (HostResource::Arena(_), Plan::Arena(p)) => Placement { gpu_bytes: p.video(), ..placed("arena", None, p.ram_heap()) },
            (HostResource::Arena(_), _) => placed("arena", None, self.measure(plan).bytes),
        }
    }
}

fn raw<T: Interface>(object: &T) -> usize {
    object.as_raw() as usize
}

pub struct D3d12Backend {
    /// Where retired host objects are dropped: first field, so dropping the
    /// backend drains it before anything else goes.
    releaser: Releaser<HostResource>,
    /// The heap reserve thread ([`super::alloc::reserve_thread`]): makes pool
    /// heaps and staging segments ahead of demand and gives surplus back.
    /// Stopped (joined) right after the release thread drained.
    _reserve: super::alloc::reserve_thread::ReserveThread,
    /// Retired small buffers kept for reuse ([`super::recycle`]).
    recycle: Recycler,
    device: ID3D12Device,
    info: DeviceInfo,
    /// GPU memory for every buffer (placed in pooled heaps).
    allocator: Arc<Allocator>,
    /// The OS budget of the device's adapter, for the memory gauge.
    budget: Budget,
    /// Windows' news of a changed budget.
    news: Option<BudgetNews>,
    uploader: Uploader,
    /// The engine queues' clocks (direct and async compute): the retirement
    /// fences of a released resource (its last GPU use is a list on one of
    /// those queues).
    queue: Arc<dyn RetireClocks>,
    /// The DirectStorage queue stored loads go through (installed once).
    storage: OnceLock<GpuStorage>,
}

impl D3d12Backend {
    /// A backend on `device`: the allocator, the uploader (its copy queue, and
    /// `direct` for what a copy list cannot hold) and the engine queues'
    /// clocks. The uploader's timeline is bound to those clocks here, so every
    /// engine queue runs after the uploads
    /// submitted before its lists. Nothing per resource exists until the book
    /// creates one.
    pub fn new(
        device: ID3D12Device,
        info: DeviceInfo,
        queue: Arc<dyn RetireClocks>,
        direct: &Arc<DirectQueue>,
    ) -> crate::Result<Self> {
        // CPU-written buffers live in GPU-upload (ReBAR) memory: required.
        if !info.heap_facts.gpu_upload {
            return Err(crate::error::Error::Unsupported {
                step: crate::error::Step::Heap,
                shape: GPU_UPLOAD_REQUIRED.name(),
            });
        }
        let allocator = Arc::new(
            Allocator::new(device.clone(), &info, AllocatorConfig::default())
                .map_err(|r| crate::error::Error::Unsupported {
                    step: crate::error::Step::Heap,
                    shape: r.name(),
                })?,
        );
        let budget = Budget::for_device(&device)?;
        let uploader = Uploader::new(&device, direct)?;
        queue.bind_uploads(Arc::clone(uploader.timeline()))?;
        let releaser = Releaser::spawn("enginehook-release", release_host).map_err(|_| {
            crate::error::Error::Unsupported { step: crate::error::Step::Heap, shape: RELEASE_THREAD.name() }
        })?;
        // The gauge is published before the reserve starts: the boot
        // pre-reserve is sized from its budget. The engine may also ask its
        // streaming budget before the first frame.
        publish_gauge(&budget, &allocator, false).map_err(|r| crate::error::Error::Unsupported {
            step: crate::error::Step::MemoryBudget,
            shape: r.name(),
        })?;
        let news = BudgetNews::register(&budget)
            .inspect_err(|why| tracing::warn!(why = why.name(), "Windows tells no change of the memory budget: it is read once a second"))
            .ok();
        let mut tend_staging = uploader.staging_tender(Arc::clone(allocator.reserve_wake()));
        crate::machine::memory::memory_watch::started(&budget);
        crate::machine::memory::shared_ledger::started(budget.clone());
        let mut watch = crate::machine::memory::memory_watch::Watch::new(budget.clone(), &allocator);
        let timeline = Arc::clone(uploader.timeline());
        let tend = move || {
            tend_staging();
            let now = enginehook_contract::progress::now_ms();
            crate::machine::memory::last_seconds::uploads(now, timeline.progress());
            crate::storage::look(now);
            watch.tick();
        };
        let reserve = super::alloc::reserve_thread::spawn(&allocator, tend).map_err(|_| {
            crate::error::Error::Unsupported { step: crate::error::Step::Heap, shape: RESERVE_THREAD.name() }
        })?;
        Ok(Self {
            releaser,
            _reserve: reserve,
            recycle: Recycler::default(),
            device,
            info,
            allocator,
            budget,
            news,
            uploader,
            queue,
            storage: OnceLock::new(),
        })
    }

    /// Publishes the GPU memory gauge the engine's streaming getters read
    /// ([`enginehook_core::budget`]): the OS budget of local video memory
    /// less the margin, and the process's local usage. Called once at
    /// creation and once per frame by the present path. When Windows says that the
    /// budget changed, and once per
    /// [`enginehook_core::budget::BUDGET_QUERY_INTERVAL_MS`], the OS is asked
    /// (one `QueryVideoMemoryInfo(LOCAL)`): budget and `CurrentUsage`; the
    /// frames between move `used` by the allocator's heap growth (one atomic
    /// read). An unanswerable query, or a budget under the margin, is the
    /// named refusal at the moment it is asked. The measuring build writes
    /// its memory line from the same query ([`crate::machine::memory::memory_line`]).
    pub fn publish_gauge(&self) -> Result<(), Refusal> {
        let news = self.news.as_ref().is_some_and(BudgetNews::came);
        if news {
            count!(BUDGET_NEWS);
        }
        publish_gauge(&self.budget, &self.allocator, news)
    }

    pub fn device(&self) -> &ID3D12Device {
        &self.device
    }

    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }

    pub fn allocator(&self) -> &Arc<Allocator> {
        &self.allocator
    }

    pub fn uploader(&self) -> &Uploader {
        &self.uploader
    }

    /// Installs the DirectStorage queue stored loads use; once.
    pub fn install_storage(&self, storage: GpuStorage) -> Result<(), Refusal> {
        self.uploader.timeline().bind_disks(storage.disks())?;
        self.storage.set(storage).map_err(|_| STORAGE_INSTALLED)
    }

    /// The installed DirectStorage queue (`None` before the install).
    pub fn storage(&self) -> Option<&GpuStorage> {
        self.storage.get()
    }

    /// The producers of streamed content, for the readers of its proof.
    pub fn proofs(&self) -> ProofReader<'_> {
        ProofReader { uploader: &self.uploader, storage: self.storage.get() }
    }

    /// Waits until every host object `destroy` handed over so far is
    /// dropped (its memory freed and accounted). Shutdown and tests only:
    /// never on the frame path. Dropping the backend drains as well.
    pub fn drain_releases(&self) {
        let mut kept = Vec::new();
        self.recycle.clear(&mut |b| kept.push(HostResource::Buffer(b)));
        self.releaser.queue(kept);
        self.releaser.drain();
    }

    /// Waits until the release thread dropped everything handed to it: inside
    /// the title's frame reset, which stands still anyway, so the old targets'
    /// memory is back before the next ones are made. Never in a frame.
    pub fn settle_releases(&self) {
        self.releaser.drain();
    }

    /// A stored load: checks the destination, enqueues it on DirectStorage,
    /// and names the part it writes to the uploader (`UploadTimeline::loading`),
    /// so a later upload that meets it runs after it. No queue waits for it.
    /// Answers the load's own proof, which the book retires the resource by.
    fn load_stored(&self, host: &HostResource, plan: &Plan, load: &Load) -> Result<Proof, Refusal> {
        let storage = self.storage.get().ok_or(STORAGE_NOT_INSTALLED)?;
        let (value, resource, region) = match (host, plan, load.dst) {
            (HostResource::Buffer(h), Plan::Buffer(p), Dst::Buffer { offset }) => {
                let end = offset.checked_add(u64::from(load.raw_len)).ok_or(LOAD_SHAPE)?;
                if p.purpose != Purpose::GpuOnly || end > h.size() {
                    return Err(LOAD_SHAPE);
                }
                let offset = h.lead() + offset;
                let value = storage.load(load, Target::of(h.resource(), Dst::Buffer { offset }))?;
                (value, h.resource(), Region::bytes(offset, u64::from(load.raw_len)))
            }
            // Stored bytes are host footprints: no reduced source chain.
            (HostResource::Texture(h), Plan::Texture(p), Dst::Texture { first, count, top: 0 }) => {
                stored::admit(h, p, first, count)?;
                let value = storage.load(load, Target::of(h.resource(), load.dst))?;
                stored::loaded(h);
                (value, h.resource(), h.region(first, count))
            }
            _ => return Err(LOAD_SHAPE),
        };
        // VINT, 2026-12-31. Track the queue that actually owns the load.
        let lane = load.lane();
        self.uploader.timeline().loading(lane, value, resource, region);
        Ok(Proof::load(lane, value))
    }

    fn create_buffer(&self, plan: &BufferPlan) -> Result<(HostResource, Published), Refusal> {
        if plan.purpose == Purpose::CpuOnly {
            count!(CREATE_CPU, plan.size);
            let block = CpuBlock::new(plan.size)?;
            let mapped = block.as_ptr() as usize;
            return Ok((
                HostResource::Cpu(block),
                Published { resource: 0, gpu_va: 0, mapped },
            ));
        }
        count!(CREATE_BUFFER, plan.size);
        let buffer = match self.recycle.take(plan) {
            Some(kept) => kept,
            None => timed!(CREATE_BUFFER_FRESH_TIME, HostBuffer::create(&self.allocator, plan))?,
        };
        let published = Published {
            resource: raw(buffer.resource()),
            gpu_va: buffer.gpu_va(),
            mapped: buffer.published_mapped(),
        };
        Ok((HostResource::Buffer(buffer), published))
    }

    fn create_acceleration(&self, plan: &AccelPlan) -> Result<(HostResource, Published), Refusal> {
        // Storage only: the build inputs (geometry, instances) reach the
        // backend at the build decision, not at create.
        let host = Acceleration::create_destination(
            &self.allocator,
            &self.info,
            plan.size,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
        )
        .map_err(|e| {
            tracing::error!(why = ACCEL_CREATE.name(), step = e.step().name(), "acceleration create");
            e.refusal()
        })?;
        let published = Published { resource: raw(host.resource()), gpu_va: host.gpu_va(), mapped: 0 };
        Ok((HostResource::Acceleration(host), published))
    }

    fn create_arena(&self, plan: &ArenaPlan) -> Result<(HostResource, Published), Refusal> {
        // Process lifetime: the book holds the host until it is dropped with
        // the device owner; nothing else releases it.
        let Lifetime::Process = plan.lifetime();
        count!(CREATE_ARENA, plan.size());
        let host = arena_heap::make(&self.device, plan).map_err(Refusal::new)?;
        let published = Published { resource: raw(&host.resource), gpu_va: host.gpu_va, mapped: host.cpu };
        Ok((HostResource::Arena(host), published))
    }

    fn upload_buffer(
        &self,
        host: &HostBuffer,
        plan: &BufferPlan,
        bytes: &[u8],
        offset: u64,
    ) -> Result<u64, Refusal> {
        let end = offset.checked_add(bytes.len() as u64).ok_or(super::buffer::RANGE)?;
        if end > plan.size {
            return Err(super::buffer::RANGE);
        }
        match plan.purpose {
            // Written only through its lock (`super::cpu_write`): no content
            // through the book.
            Purpose::Upload { persistent_map: false } => Err(UPLOAD_CPU_WRITTEN),
            Purpose::Upload { persistent_map: true } => {
                // The mapped upload allocation is the destination: one write,
                // visible to every later submission. The create-time content is
                // written before the GPU has the address, so it needs no
                // fence; later CPU writes go through the engine's lock seam
                // into the mapping, ordered by the engine's own N-copy
                // rotation (holders) or frame ring. Nothing proves that
                // ordering for a write through this entry, so only the first
                // content is taken and any later one is refused by name (an
                // overwrite here would land on bytes a queued list may still
                // read; the CPU never waits). The marker gives the book a
                // fence value ordered after earlier queue work.
                // Marked written only once the checks passed (a refused
                // write leaves no content claimed).
                if !host.copy_in_first(offset, bytes)? {
                    return Err(UPLOAD_MAPPED_REWRITE);
                }
                Ok(self.uploader.marker())
            }
            Purpose::GpuOnly => {
                // Content already there: the copy is an overwrite, ordered
                // before every later engine submission and behind no engine
                // queue (`upload`, "Overwrites"). Decided under the batch
                // lock (`record_live`) and marked by the recording itself, so
                // a refused staging or record marks nothing and two
                // concurrent first uploads cannot both record as first
                // content.
                // A buffer copy, no barrier: the copy queue.
                let offset = host.lead() + offset;
                let mut lease = self.uploader.lease_for(host.resource(), super::upload::Region::bytes(offset, bytes.len() as u64), crate::resource::upload::Class::Visible).on(super::upload::Engine::Copy);
                let mut stage = lease.alloc(bytes.len() as u64, 16)?;
                stage.bytes_mut().copy_from_slice(bytes);
                let record = |list: &crate::resource::upload::UploadList<'_>| {
                    // SAFETY: the stage slice is reserved until the batch's
                    // fence; the destination stays alive until then because
                    // the book holds its host while it books the copy value
                    // and frees it only after the copy clock passed it. The
                    // range was checked above. A buffer in COMMON is promoted
                    // to COPY_DEST implicitly and decays back after the
                    // batch executes.
                    unsafe {
                        list.raw().CopyBufferRegion(
                            host.resource(),
                            offset,
                            stage.resource(),
                            stage.offset(),
                            bytes.len() as u64,
                        );
                    }
                    host.mark_written();
                    Ok(None)
                };
                self.uploader.record_live(lease, || host.written(), record)
            }
            Purpose::Readback => Err(UPLOAD_READBACK),
            Purpose::CpuOnly => Err(UPLOAD_UNSUPPORTED),
        }
    }
}

impl Backend for D3d12Backend {
    type Host = HostResource;

    fn measure(&self, host: &HostResource, plan: &Plan) -> Measure {
        host.measure(plan)
    }

    fn create(&self, plan: &Plan) -> Result<(HostResource, Published), Refusal> {
        let made = match plan {
            Plan::Buffer(b) => self.create_buffer(b),
            Plan::Texture(t) => {
                count!(CREATE_TEXTURE);
                let host = timed!(CREATE_TEXTURE_TIME, create_texture(&self.allocator, t))?;
                // A CPU-access texture publishes its persistent staging or
                // readback mapping (`Purpose::mapped`); a GPU-only one 0.
                let mapped = match host.cpu() {
                    CpuSide::Write(write) => write.mapped(),
                    CpuSide::Plane(plane) => plane.mapped(),
                    CpuSide::Readback(readback) => readback.mapped(),
                    CpuSide::Source(source) => source.mapped(),
                    CpuSide::None => 0,
                };
                let published = Published { resource: raw(host.resource()), gpu_va: 0, mapped };
                Ok((HostResource::Texture(host), published))
            }
            Plan::Acceleration(a) => self.create_acceleration(a),
            Plan::Arena(a) => self.create_arena(a),
        };
        #[cfg(feature = "diagnostics")]
        if let Ok((host, _)) = &made {
            crate::measure::va_check::host_created(host);
        }
        if enginehook_telemetry::enabled()
            && let Ok((host, published)) = &made
        {
            let placed = host.placement(plan);
            if crate::machine::memory::target_log::follows(&placed) {
                crate::machine::memory::target_use::made(published.resource, placed.gpu_bytes);
            }
        }
        made
    }

    fn create_view(&self, source: &HostResource, plan: &Plan, offset: u64) -> Result<(HostResource, Published), Refusal> {
        let (HostResource::Buffer(source), Plan::Buffer(plan)) = (source, plan) else {
            return Err(super::buffer_view::VIEW_SOURCE);
        };
        let view = super::buffer_view::view_of(&self.allocator, source, plan, offset)?;
        let published = Published { resource: raw(view.resource()), gpu_va: view.gpu_va(), mapped: 0 };
        Ok((HostResource::Buffer(view), published))
    }

    fn upload(
        &self,
        host: &HostResource,
        plan: &Plan,
        bytes: &[u8],
        dst: Dst,
    ) -> Result<u64, Refusal> {
        count!(UPLOAD_BYTES, bytes.len());
        match (host, plan, dst) {
            (HostResource::Buffer(h), Plan::Buffer(p), Dst::Buffer { offset }) => {
                self.upload_buffer(h, p, bytes, offset)
            }
            (HostResource::Texture(h), Plan::Texture(p), Dst::Texture { first, count, top }) => {
                upload_texture_chain(&self.uploader, h, p, bytes, top, first, count)
            }
            (HostResource::Buffer(_), Plan::Buffer(_), _)
            | (HostResource::Texture(_), Plan::Texture(_), _) => Err(UPLOAD_SHAPE),
            (HostResource::Arena(_), Plan::Arena(_), _) => Err(UPLOAD_ARENA),
            _ => Err(UPLOAD_UNSUPPORTED),
        }
    }

    fn load(&self, host: &HostResource, plan: &Plan, load: &Load) -> Result<Proof, Refusal> {
        self.load_stored(host, plan, load)
    }

    fn completed(&self) -> Proof {
        let loads = LoadLane::ALL.map(|lane| self.storage.get().map_or(0, |storage| storage.proven(lane)));
        // A reader of the copy clock (the frame's `collect`, a readiness
        // query) needs every recorded copy on its way: the open batch is
        // submitted first, or the clock would never pass its value without an
        // engine submission, and with it the records whose loads just landed.
        // A few atomic loads when nothing is open. A faulted uploader refuses
        // its next upload and engine wait by name.
        if let Err(why) = self.uploader.timeline().submit_for_look() {
            tracing::error!(why = why.name(), "the open upload batch was not submitted");
        }
        let uploads = self.uploader.completed();
        Proof { copy: uploads.copy, direct: uploads.direct, loads }
    }

    fn completed_seen(&self) -> Proof {
        // A stop or crash report: `completed` submits the open batch, which
        // takes the lanes and the submit lock; a refusal raised while
        // recording holds its lane, so that would deadlock the stop.
        let loads = LoadLane::ALL.map(|lane| self.storage.get().map_or(0, |storage| storage.proven_seen(lane)));
        let uploads = self.uploader.completed_seen();
        Proof { copy: uploads.copy, direct: uploads.direct, loads }
    }

    fn queue_issued(&self) -> QueueUse {
        self.queue.issued_all()
    }

    fn queue_completed(&self) -> QueueUse {
        self.queue.completed_all()
    }

    fn queue_retired(&self) -> QueueUse {
        self.queue.retired_all()
    }

    fn destroy(&self, hosts: Vec<HostResource>) {
        // A retired small buffer is kept for the next create of its shape
        // ([`super::recycle`]); everything else, and what the shelf evicts,
        // goes to the release thread in one batch, in this order. Its ranges
        // leave the address report while it waits (a second removal at a
        // later drop finds nothing).
        timed!(DESTROY_BATCH_TIME);
        let mut batch = Vec::with_capacity(hosts.len());
        let mut buffers = Vec::with_capacity(hosts.len());
        for host in hosts {
            crate::machine::memory::target_use::gone(host.object());
            #[cfg(feature = "diagnostics")]
            if matches!(&host, HostResource::Buffer(b) if b.recycle_key().is_some()) {
                crate::measure::va_check::host_destroyed(&host);
            }
            match host {
                HostResource::Buffer(buffer) if buffer.recycle_key().is_some() => buffers.push(buffer),
                other => batch.push(other),
            }
        }
        self.recycle.keep(buffers, &mut |b| batch.push(HostResource::Buffer(b)));
        self.releaser.queue(batch);
    }
}

/// [`D3d12Backend::publish_gauge`] on its parts, so the backend's
/// constructor can publish before the reserve thread starts.
fn publish_gauge(budget: &Budget, allocator: &Allocator, news: bool) -> Result<(), Refusal> {
    static CLOCK: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let now_ms = CLOCK.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64;
    let heap_now = allocator.local_bytes();
    if !GAUGE.budget_due(now_ms, news) {
        GAUGE.publish_heap(heap_now);
        return Ok(());
    }
    let local = budget.read_local().map_err(|_| BUDGET_UNAVAILABLE)?;
    if local.budget == 0 {
        return Err(BUDGET_UNAVAILABLE);
    }
    if engine_budget(local.budget) == 0 {
        return Err(BUDGET_BELOW_MARGIN);
    }
    GAUGE.publish_query(local.budget, local.usage, heap_now);
    if enginehook_telemetry::ab_on!("memory-reservation", false) {
        crate::residency::reserve::follow(budget, &local);
    }
    if enginehook_telemetry::enabled() {
        crate::machine::memory::os_memory::sample();
        if let Ok(video) = budget.read() {
            crate::machine::memory::os_memory::note_video(&video);
        }
        crate::machine::memory::memory_line::maybe_emit(now_ms, budget, allocator, heap_now);
    }
    Ok(())
}

/// The release thread's drop of one host object ([`super::release`]): the
/// COM releases, pool ranges and emptied heaps, and their accounting.
fn release_host(host: HostResource) {
    count!(DESTROY);
    #[cfg(feature = "diagnostics")]
    crate::measure::va_check::host_destroyed(&host);
    drop(host);
}

impl std::fmt::Debug for D3d12Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("D3d12Backend").finish_non_exhaustive()
    }
}
