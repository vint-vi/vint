//! The D3D12 side: heaps, dedicated heaps and placed resources.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use enginehook_contract::refusal::Refusal;
use enginehook_core::budget::MemoryUsage;
use enginehook_telemetry::count;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CLEAR_VALUE, D3D12_CPU_PAGE_PROPERTY_UNKNOWN, D3D12_HEAP_DESC, D3D12_HEAP_FLAG_CREATE_NOT_ZEROED,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAGS, D3D12_HEAP_PROPERTIES,
    D3D12_MEMORY_POOL_UNKNOWN, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESIDENCY_PRIORITY_HIGH, D3D12_RESOURCE_ALLOCATION_INFO, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_HEAP_TIER_2, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATES, ID3D12Device, ID3D12Heap, ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Direct3D12::{D3D12_BARRIER_LAYOUT, ID3D12Device10, ID3D12Device12};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::castable::{desc1, placement_info};
use super::info_cache::{Info, InfoCache, class_width};
use super::made_log::{self, Made};
use super::pool::{self, BlockSource, Pool, PoolAlloc};
use super::structure_block::{Block, Whole};
use super::{
    ALLOC_BAD_CONFIG, ALLOC_BUFFERS_ONLY, ALLOC_GPU_UPLOAD_UNSUPPORTED, ALLOC_HEAP_CREATE,
    ALLOC_INVALID_DESC, ALLOC_PLACED_CREATE, ALLOC_PRIORITY,
};
use crate::device::DeviceInfo;
use crate::heap::{HeapContents, HeapKind, RESOURCE_FLAG_USE_TIGHT_ALIGNMENT, heap_flags};
use super::range::{RANGE_BAD_ALIGNMENT, RANGE_ZERO_SIZE};

/// D3D12's default placement alignment, and the granule of every pool but
/// the small sampled-texture pools.
pub const PLACEMENT_ALIGN: u64 = 64 * 1024;
/// `D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT`: a sampled texture whose most
/// detailed level fits in 64 KiB may be placed at 4 KiB when the device
/// grants it (`GetResourceAllocationInfo` answers 4 KiB). Buffers never.
pub const SMALL_PLACEMENT_ALIGN: u64 = 4 * 1024;
/// Placement of a tight buffer:
/// `D3D12_TIGHT_ALIGNMENT_MAX_PLACED_BUFFER_ALIGNMENT`, the largest alignment
/// the device may answer for a tight buffer, and the alignment a constant
/// buffer view and a shader table need from the buffer's GPU address. The
/// granule of the buffer pools when the device grants tight placement.
pub const TIGHT_BUFFER_ALIGN: u64 = 256;
/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BYTE_ALIGNMENT`: the granule of
/// the structure pools, whose ranges are addresses inside a block's buffer.
pub const STRUCTURE_ALIGN: u64 = 256;
/// MSAA texture placement alignment.
pub const MSAA_ALIGN: u64 = 4 * 1024 * 1024;
/// Default heap block size of the medium pools; small pools use an eighth.
pub const DEFAULT_BLOCK_BYTES: u64 = 64 * 1024 * 1024;
/// Largest small-pool request, as a fraction of the small block (1/32: 256
/// KiB in 8 MiB blocks).
const SMALL_REQUEST_DIV: u64 = 32;
/// Largest medium-pool request, as a fraction of the medium block (1/16: 4
/// MiB in 64 MiB blocks), but for the two categories below. Anything bigger
/// gets a heap of its own.
const MEDIUM_REQUEST_DIV: u64 = 16;
/// The same for ray-tracing memory ([`HeapCategory::Accel`] and
/// [`HeapCategory::Build`]; 1/2: 32 MiB in 64 MiB blocks). The
/// engine makes and frees structures of 4 to 28 MiB while it streams, on the
/// thread that records them: a heap of its own for each is a kernel
/// video-memory allocation there (about 2 ms), a range of a block is not.
const ACCEL_REQUEST_DIV: u64 = 2;
/// The same for sampled textures (1/4: 16 MiB in 64 MiB blocks, a 4096x4096
/// block-compressed chain at 4 bits a texel). Streaming makes and frees
/// textures of 5 to 16 MiB on the render thread during play: a range of a
/// block the reserve made ahead, not a heap made there.
const TEXTURE_REQUEST_DIV: u64 = 4;
/// The medium blocks of the pools that hold little, as a fraction of the
/// medium block (1/4: 16 MiB). A pool in use keeps one spare block, so 64 MiB
/// ones hold 64 to 128 MiB for nothing: the title reads back about 20 MiB in
/// all, writes about 80 MiB of buffers straight into the card's memory, and
/// makes about 10 MiB of multisampled targets below 4 MiB each.
const LITTLE_BLOCK_DIV: u64 = 4;
/// The medium blocks of the card's buffers, as a fraction of the medium block
/// (1/2: 32 MiB). Streamed geometry comes and goes there, and what is left of
/// a block after a burst stays empty: over a recorded city play smaller blocks
/// hold 96 MiB less. 1/4 would hold only 27 MiB less than that for three times
/// the extra heaps.
const BUFFER_BLOCK_DIV: u64 = 2;
/// The medium blocks of the ray-tracing build outputs, as a fraction of the
/// medium block (1/2: 32 MiB, the largest request: it takes one whole). The
/// outputs are 4 MiB each (97 of 100) and live about 0.4 s, and the reserve
/// keeps the blocks of two busy ticks empty: 64 MiB ones held 460 MiB for 190
/// in use. 1/4 would hold 45 MiB less and send the requests past 16 MiB to
/// heaps of their own on the recording thread.
const BUILD_BLOCK_DIV: u64 = 2;
/// A texture at most this many texels in its most detailed level can be a
/// small-placement texture at all (64 KiB at one bit per texel); bigger ones
/// skip the 4 KiB query.
const SMALL_TEXELS_MAX: u64 = 64 * 1024 * 8;

const CLASSES: usize = 4;
pub(crate) const CATEGORIES: usize = 7;
const SIZES: usize = 2;

/// Which kinds of resource a heap holds, and with them how long they live
/// and how hot they are. A heap is never shared between GPU-written memory
/// and sampled or vertex memory, even on resource heap tier 2 where D3D12
/// would allow it:
///
/// - GPU-written memory (render targets, depth, UAVs) is made at the
///   engine's setup, lives long and is read and written every frame: its
///   heaps ask for a high residency priority, so the OS demotes streamed
///   content first under pressure.
/// - Sampled textures are the streaming churn class (thousands made and
///   released a second): kept away from long-lived memory, their blocks can
///   empty and go back.
///
/// On tier 1 GPU-written textures without RT/DS and UAV buffers share the
/// sampled heaps (the tier forbids mixing kinds); render targets and depth
/// keep [`HeapCategory::RtDs`]. MSAA textures are always their own category:
/// their heaps are 4 MiB aligned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeapCategory {
    /// Buffers the GPU only reads (and every CPU-visible class).
    Buffers,
    /// Sampled textures (no RT, DS or UAV).
    Textures,
    /// Tier 2: everything the GPU writes (RT, DS, UAV textures and buffers).
    Written,
    /// Tier 1: render-target and depth-stencil textures.
    RtDs,
    Msaa,
    /// Acceleration structures: ranges of a block's one buffer
    /// ([`Allocator::create_structure`]), which stays in the structure state
    /// for life. The GPU writes and traces them every frame (so the high
    /// residency priority), but the engine's streaming makes and frees them:
    /// kept away from the long-lived written memory, so their blocks empty
    /// and are reused. Never chosen from a desc.
    Accel,
    /// What a ray-tracing build needs beside the structure: its scratch and
    /// the decode outputs it reads. Placed buffers in other states, gone in
    /// about a second. Never chosen from a desc: the caller states it
    /// ([`Allocator::create_build_buffer`]).
    Build,
}

impl HeapCategory {
    const fn index(self) -> usize {
        self as usize
    }

    /// Whether the category's heaps ask for a high residency priority.
    pub const fn written(self) -> bool {
        matches!(self, HeapCategory::Written | HeapCategory::RtDs | HeapCategory::Msaa | HeapCategory::Accel | HeapCategory::Build)
    }
}

/// The pool a request goes to by its size: small requests in small blocks
/// with the small granule where it applies, medium ones in big blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SizeClass {
    Small,
    Medium,
}

#[derive(Clone, Copy, Debug)]
pub struct AllocatorConfig {
    /// Medium heap block size; a multiple of 4 MiB. Small blocks are an
    /// eighth of it. Default 64 MiB.
    pub block_bytes: u64,
}

impl Default for AllocatorConfig {
    fn default() -> Self {
        Self { block_bytes: DEFAULT_BLOCK_BYTES }
    }
}

enum Kind {
    Pooled(PoolAlloc, SizeClass),
    Dedicated,
}

/// A range of GPU memory. Not `Clone`: free it exactly once, after the GPU
/// is done with every resource placed in it.
#[must_use = "an allocation that is dropped without free() leaks its range"]
pub struct Allocation {
    class: HeapKind,
    category: HeapCategory,
    kind: Kind,
    heap: ID3D12Heap,
    offset: u64,
    size: u64,
    /// Bytes of the heap this allocation charges when it is dedicated.
    heap_bytes: u64,
}

impl Allocation {
    pub fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }
    /// Byte offset in [`Allocation::heap`], a multiple of the requested alignment.
    pub fn offset(&self) -> u64 {
        self.offset
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn class(&self) -> HeapKind {
        self.class
    }
    pub fn category(&self) -> HeapCategory {
        self.category
    }
    pub fn is_dedicated(&self) -> bool {
        matches!(self.kind, Kind::Dedicated)
    }
}

/// How a placed resource starts: a legacy state, or an enhanced-barrier
/// layout and its one castable format.
#[derive(Clone, Copy)]
pub(super) enum Placement {
    State(D3D12_RESOURCE_STATES),
    Layout(D3D12_BARRIER_LAYOUT, Option<DXGI_FORMAT>),
}

impl Placement {
    fn cast(&self) -> Option<DXGI_FORMAT> {
        match *self {
            Self::State(_) => None,
            Self::Layout(_, cast) => cast,
        }
    }
}

/// A placed resource and the memory it lives in.
pub struct PlacedResource {
    pub resource: ID3D12Resource,
    pub allocation: Allocation,
}

pub struct Allocator {
    device: ID3D12Device,
    /// The same device as `ID3D12Device10` (placed textures), queried once.
    device10: Option<ID3D12Device10>,
    device12: Option<ID3D12Device12>,
    tier2: bool,
    gpu_upload: bool,
    /// The device grants tight buffer placement ([`HeapFacts::tight_buffers`](crate::heap::HeapFacts)).
    tight_buffers: bool,
    block_bytes: u64,
    /// The device's placement answers by description.
    infos: InfoCache,
    pools: Vec<crate::locks::NativeMutex<Pool<Block>>>,
    local_bytes: AtomicU64,
    /// Dedicated heap bytes per class (measuring build only).
    dedicated_bytes: [AtomicU64; CLASSES],
    /// The heap reserve thread's wake-up ([`super::reserve_thread`]).
    wake: Arc<super::reserve_thread::ReserveWake>,
    /// Placed resources the GPU is done with, for the reserve thread to free
    /// ([`Allocator::free_later`]).
    retired: Mutex<Vec<PlacedResource>>,
    /// The build outputs' blocks no console allocator has.
    build_blocks: super::build_blocks::BuildBlocks,
}

fn local(class: HeapKind) -> bool {
    matches!(class, HeapKind::Default | HeapKind::GpuUpload)
}

const fn class_index(class: HeapKind) -> usize {
    match class {
        HeapKind::Default => 0,
        HeapKind::Upload => 1,
        HeapKind::GpuUpload => 2,
        HeapKind::Readback => 3,
    }
}

const CLASS_ORDER: [HeapKind; CLASSES] = [HeapKind::Default, HeapKind::Upload, HeapKind::GpuUpload, HeapKind::Readback];
const CATEGORY_ORDER: [HeapCategory; CATEGORIES] = [
    HeapCategory::Buffers,
    HeapCategory::Textures,
    HeapCategory::Written,
    HeapCategory::RtDs,
    HeapCategory::Msaa,
    HeapCategory::Accel,
    HeapCategory::Build,
];

pub(crate) fn pool_index(class: HeapKind, category: HeapCategory, size: SizeClass) -> usize {
    (class_index(class) * CATEGORIES + category.index()) * SIZES + size as usize
}

/// The (class, category, size class) of pool `i`: the inverse of
/// [`pool_index`].
pub(crate) fn pool_key(i: usize) -> (HeapKind, HeapCategory, SizeClass) {
    let size = if i % SIZES == SizeClass::Small as usize { SizeClass::Small } else { SizeClass::Medium };
    (CLASS_ORDER[i / (SIZES * CATEGORIES)], CATEGORY_ORDER[(i / SIZES) % CATEGORIES], size)
}

/// A live pool range's name in the trace: its block and its offset.
fn range_place(a: &PoolAlloc) -> u64 {
    u64::from(a.block) << 32 | a.offset / 256
}

/// The trace's pool byte of a heap of its own.
fn own_heap(class: HeapKind, category: HeapCategory) -> u8 {
    pool_index(class, category, SizeClass::Medium) as u8 | super::trace::DEDICATED
}

fn heap_alignment(category: HeapCategory) -> u64 {
    if category == HeapCategory::Msaa { MSAA_ALIGN } else { PLACEMENT_ALIGN }
}

/// The smallest placement a pool of `class`/`category` hands out: 4 KiB in
/// the default sampled-texture pools (small placement), 256 B in the buffer
/// pools of every class when the device grants tight placement (`tight`) and
/// in the structure pools, 64 KiB elsewhere.
pub(crate) fn min_align(class: HeapKind, category: HeapCategory, tight: bool) -> u64 {
    match category {
        HeapCategory::Textures if class == HeapKind::Default => SMALL_PLACEMENT_ALIGN,
        HeapCategory::Buffers if tight => TIGHT_BUFFER_ALIGN,
        HeapCategory::Accel => STRUCTURE_ALIGN,
        _ => PLACEMENT_ALIGN,
    }
}

/// Whether a buffer of `desc` in `category` is placed tight: the device
/// grants it, the buffer goes to the buffer pools (GPU-written buffers share
/// the 64 KiB pools of [`HeapCategory::Written`] and would gain nothing), it
/// asks for no alignment of its own and is not cross-adapter (D3D12 keeps
/// 64 KiB there).
pub(crate) fn tight_candidate(tight: bool, category: HeapCategory, desc: &D3D12_RESOURCE_DESC) -> bool {
    tight
        && category == HeapCategory::Buffers
        && desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER
        && desc.Alignment == 0
        && desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER.0 == 0
}

/// The pool shape of each size class for medium blocks of `block_bytes`:
/// (block bytes, largest request). The ray-tracing pools and
/// [`HeapCategory::Textures`] take bigger medium requests ([`medium_max`]).
pub(crate) fn size_class_shape(block_bytes: u64) -> [(u64, u64); SIZES] {
    let small = block_bytes / 8;
    [(small, small / SMALL_REQUEST_DIV), (block_bytes, block_bytes / MEDIUM_REQUEST_DIV)]
}

/// The block size of one pool: its size class's, but for the medium blocks of
/// the pools that hold little (1/[`LITTLE_BLOCK_DIV`]): readback and
/// CPU-written card buffers, and multisampled targets; and those of the card's
/// buffers (1/[`BUFFER_BLOCK_DIV`]) and of the build outputs (1/[`BUILD_BLOCK_DIV`]).
/// The largest request stays the same.
pub(crate) fn pool_block_bytes(block_bytes: u64, (class, category, size): (HeapKind, HeapCategory, SizeClass)) -> u64 {
    let block = size_class_shape(block_bytes)[size as usize].0;
    match (class, category, size) {
        (HeapKind::Readback | HeapKind::GpuUpload, HeapCategory::Buffers, SizeClass::Medium)
        | (HeapKind::Default, HeapCategory::Msaa, SizeClass::Medium) => block / LITTLE_BLOCK_DIV,
        (HeapKind::Default, HeapCategory::Buffers, SizeClass::Medium) => block / BUFFER_BLOCK_DIV,
        (HeapKind::Default, HeapCategory::Build, SizeClass::Medium) => block / BUILD_BLOCK_DIV,
        _ => block,
    }
}

/// Largest medium-pool request of `category` in blocks of `block_bytes`.
pub(crate) fn medium_max(block_bytes: u64, category: HeapCategory) -> u64 {
    match category {
        HeapCategory::Accel | HeapCategory::Build => block_bytes / ACCEL_REQUEST_DIV,
        HeapCategory::Textures => block_bytes / TEXTURE_REQUEST_DIV,
        _ => block_bytes / MEDIUM_REQUEST_DIV,
    }
}

/// Where a request of `rounded` bytes at `align` goes: a size class, or
/// `None` for a heap of its own. MSAA never uses the small pools (a 4 MiB
/// placement in an 8 MiB block wastes half of it).
pub(crate) fn size_class(block_bytes: u64, category: HeapCategory, rounded: u64, align: u64) -> Option<SizeClass> {
    let [(_, small_max), _] = size_class_shape(block_bytes);
    let medium_max = medium_max(block_bytes, category);
    if category != HeapCategory::Msaa && rounded <= small_max && align <= small_max {
        Some(SizeClass::Small)
    } else if rounded <= medium_max && align <= medium_max {
        Some(SizeClass::Medium)
    } else {
        None
    }
}

/// Whether `desc` may ask for the 4 KiB small placement: a single-sample
/// texture with no RT or DS flag whose most detailed level is small enough
/// for any format to fit 64 KiB. The device has the last word
/// ([`Allocator::allocation_info`]).
pub(crate) fn small_placement_candidate(desc: &D3D12_RESOURCE_DESC) -> bool {
    let rt_ds = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0;
    let depth = if desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { u64::from(desc.DepthOrArraySize) } else { 1 };
    desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER
        && desc.SampleDesc.Count <= 1
        && desc.Flags.0 & rt_ds == 0
        && desc.Width.saturating_mul(u64::from(desc.Height)).saturating_mul(depth) <= SMALL_TEXELS_MAX
}

/// Whether a heap is a pool block (ranges reused by many resources over its
/// life) or a dedicated heap (one resource, released with it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Backing {
    Pooled,
    Dedicated,
}

/// `D3D12_HEAP_FLAG_CREATE_NOT_ZEROED` where no reader can depend on a fresh
/// heap reading zero:
///
/// - every pool block: its ranges are reused, and a placed resource over a
///   reused range already starts with the previous resource's bytes (D3D12
///   leaves placed contents undefined), so only the first resource of a
///   range would ever see zero; nothing may rely on that;
/// - a dedicated default heap of sampled textures: every subresource is
///   copied in before the book reports it ready;
/// - a dedicated render-target, depth or MSAA heap: D3D12 requires a placed
///   RT/DS texture to be initialised by a clear, discard or copy before any
///   other use, zero memory or not.
///
/// Dedicated buffer and other GPU-written heaps keep the zeroed default: a
/// GPU-only buffer with no content at create is not proven written before
/// its first reader.
pub(crate) fn not_zeroed(class: HeapKind, category: HeapCategory, backing: Backing) -> D3D12_HEAP_FLAGS {
    let skip = match backing {
        Backing::Pooled => true,
        Backing::Dedicated => {
            class == HeapKind::Default
                && matches!(category, HeapCategory::Textures | HeapCategory::RtDs | HeapCategory::Msaa)
        }
    };
    if skip { D3D12_HEAP_FLAG_CREATE_NOT_ZEROED } else { D3D12_HEAP_FLAG_NONE }
}

/// The place a heap's create is measured under, by [`not_zeroed`].
#[cfg_attr(not(feature = "telemetry"), allow(dead_code))]
fn zero_site(class: HeapKind, category: HeapCategory, backing: Backing) -> enginehook_telemetry::zeroed::Site {
    use enginehook_telemetry::zero_site;
    if not_zeroed(class, category, backing) != D3D12_HEAP_FLAG_NONE {
        return zero_site!(HEAP_NOT_ZEROED);
    }
    match (class, category) {
        (HeapKind::Default, HeapCategory::Buffers) => zero_site!(HEAP_BUFFERS),
        (HeapKind::Default, HeapCategory::Written) => zero_site!(HEAP_WRITTEN),
        (HeapKind::Default, HeapCategory::Accel | HeapCategory::Build) => zero_site!(HEAP_ACCELERATION),
        (HeapKind::Default, _) => zero_site!(HEAP_OTHER),
        _ => zero_site!(HEAP_CPU_VISIBLE),
    }
}

/// Creates and accounts the blocks of one (class, category, size) pool.
struct HeapMaker<'a> {
    a: &'a Allocator,
    class: HeapKind,
    category: HeapCategory,
    block_bytes: u64,
    /// The request's bytes (0: a free, which makes none).
    asked: u64,
}

impl BlockSource for HeapMaker<'_> {
    type Block = Block;

    fn create(&self) -> Result<Block, Refusal> {
        // A block made on the requesting thread: the reserve had none left.
        count!(super::RESERVE_MISS, self.block_bytes);
        enginehook_telemetry::timed!(super::HEAP_CREATE_CALLER_TIME);
        made_log::timed((Made::Pool, self.class, self.category), self.asked, self.block_bytes, || {
            self.a.create_block(self.class, self.category, self.block_bytes, Backing::Pooled)
        })
    }

    fn destroyed(&self, _block: &Block) {
        self.a.account_destroy(self.class, self.category, self.block_bytes);
    }

    fn short(&self) {
        self.a.wake.plan();
    }
}

/// Heap and allocated bytes of one (class, category), measuring build.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CategoryStats {
    pub class: Option<HeapKind>,
    pub category: Option<HeapCategory>,
    /// Pool blocks' bytes.
    pub heap_bytes: u64,
    /// Bytes allocated inside the pool blocks.
    pub used_bytes: u64,
    pub blocks: u64,
    /// Blocks nothing is placed in.
    pub empty_blocks: u64,
    /// Blocks less than a quarter used, and their free bytes.
    pub sparse_blocks: u64,
    pub sparse_free_bytes: u64,
}

impl Allocator {
    pub fn new(device: ID3D12Device, info: &DeviceInfo, config: AllocatorConfig) -> Result<Self, Refusal> {
        if config.block_bytes == 0 || !config.block_bytes.is_multiple_of(MSAA_ALIGN) {
            return Err(ALLOC_BAD_CONFIG);
        }
        let shapes = size_class_shape(config.block_bytes);
        let mut pools = Vec::with_capacity(CLASSES * CATEGORIES * SIZES);
        for class in CLASS_ORDER {
            for category in CATEGORY_ORDER {
                for (size, (block, max)) in shapes.into_iter().enumerate() {
                    let max = if size == SizeClass::Medium as usize { medium_max(block, category) } else { max };
                    let block = pool_block_bytes(config.block_bytes, pool_key(pools.len()));
                    // The small granule is the small pools' (a medium request
                    // is past what small placement may grant) and that of
                    // every structure pool, where nothing is placed.
                    let granule = if size == SizeClass::Small as usize || category == HeapCategory::Accel {
                        min_align(class, category, info.heap_facts.tight_buffers)
                    } else {
                        PLACEMENT_ALIGN
                    };
                    pools.push(crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::new(block, granule, max)));
                }
            }
        }
        Ok(Self {
            device10: device.cast().ok(),
            device12: device.cast().ok(),
            device,
            tier2: info.resource_heap_tier.0 >= D3D12_RESOURCE_HEAP_TIER_2.0,
            gpu_upload: info.heap_facts.gpu_upload,
            tight_buffers: info.heap_facts.tight_buffers,
            block_bytes: config.block_bytes,
            infos: InfoCache::default(),
            pools,
            local_bytes: AtomicU64::new(0),
            dedicated_bytes: Default::default(),
            wake: Default::default(),
            retired: Mutex::new(Vec::new()),
            build_blocks: Default::default(),
        })
    }

    /// Pools in [`pool_index`] order.
    pub(super) fn pool_count(&self) -> usize {
        self.pools.len()
    }

    /// Pool `i`, locked.
    pub(super) fn pool(&self, i: usize) -> crate::locks::NativeGuard<'_, Pool<Block>> {
        self.pools[i].lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Bytes free inside the default-memory sampled-texture blocks. Two pool
    /// locks for two reads: the memory reader, once a second.
    pub fn free_texture_bytes(&self) -> u64 {
        [SizeClass::Small, SizeClass::Medium]
            .map(|size| self.pool(pool_index(HeapKind::Default, HeapCategory::Textures, size)).free_bytes())
            .iter()
            .sum()
    }

    /// Bytes free inside the default-memory blocks of `category`, and those of
    /// its empty blocks. Two pool locks: the memory reader, once a second.
    pub fn free_and_empty_bytes(&self, category: HeapCategory) -> (u64, u64) {
        [SizeClass::Small, SizeClass::Medium].iter().fold((0, 0), |(free, empty), &size| {
            let pool = self.pool(pool_index(HeapKind::Default, category, size));
            (free + pool.free_bytes(), empty + u64::from(pool.empty_blocks()) * pool.block_bytes())
        })
    }

    pub(super) fn build_blocks(&self) -> &super::build_blocks::BuildBlocks {
        &self.build_blocks
    }

    /// The medium block size ([`AllocatorConfig::block_bytes`]).
    pub(super) fn block_bytes(&self) -> u64 {
        self.block_bytes
    }

    /// Resource heap tier 2, and GPU-upload memory granted.
    pub(super) fn reserve_facts(&self) -> (bool, bool) {
        (self.tier2, self.gpu_upload)
    }

    pub(in crate::resource) fn reserve_wake(&self) -> &Arc<super::reserve_thread::ReserveWake> {
        &self.wake
    }

    pub fn device(&self) -> &ID3D12Device {
        &self.device
    }

    /// Whether buffers of the buffer pools are placed tight.
    pub fn tight_buffers(&self) -> bool {
        self.tight_buffers
    }

    /// The category `desc` needs in `class`. Non-default classes are buffers.
    /// Read from the resource's own D3D12 flags: what the GPU may write is
    /// what the desc allows, nothing is guessed from its size or content.
    pub fn category_for(&self, class: HeapKind, desc: &D3D12_RESOURCE_DESC) -> Result<HeapCategory, Refusal> {
        let is_buffer = desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER;
        if class != HeapKind::Default {
            return if is_buffer { Ok(HeapCategory::Buffers) } else { Err(ALLOC_BUFFERS_ONLY) };
        }
        if desc.SampleDesc.Count > 1 {
            return Ok(HeapCategory::Msaa);
        }
        let rt_ds = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0;
        let written = rt_ds | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0;
        Ok(match (self.tier2, desc.Flags.0 & written != 0, desc.Flags.0 & rt_ds != 0, is_buffer) {
            (true, true, _, _) => HeapCategory::Written,
            (false, _, true, _) => HeapCategory::RtDs,
            (_, _, _, true) => HeapCategory::Buffers,
            (_, _, _, false) => HeapCategory::Textures,
        })
    }

    fn contents(&self, class: HeapKind, category: HeapCategory) -> HeapContents {
        if class != HeapKind::Default {
            return HeapContents::Buffers;
        }
        match category {
            HeapCategory::Buffers | HeapCategory::Accel | HeapCategory::Build => HeapContents::Buffers,
            HeapCategory::Textures => HeapContents::Textures,
            HeapCategory::Written => HeapContents::Any,
            HeapCategory::RtDs => HeapContents::RenderTargets,
            HeapCategory::Msaa if self.tier2 => HeapContents::Any,
            HeapCategory::Msaa => HeapContents::RenderTargets,
        }
    }

    fn check_class(&self, class: HeapKind) -> Result<(), Refusal> {
        if class == HeapKind::GpuUpload && !self.gpu_upload {
            return Err(ALLOC_GPU_UPLOAD_UNSUPPORTED);
        }
        Ok(())
    }

    pub(super) fn create_heap(
        &self,
        class: HeapKind,
        category: HeapCategory,
        bytes: u64,
        backing: Backing,
    ) -> Result<ID3D12Heap, Refusal> {
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: bytes,
            Properties: D3D12_HEAP_PROPERTIES {
                Type: class.heap_type(),
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
                MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
                CreationNodeMask: 1,
                VisibleNodeMask: 1,
            },
            Alignment: heap_alignment(category),
            Flags: heap_flags(self.contents(class, category)) | not_zeroed(class, category, backing),
        };
        let mut heap: Option<ID3D12Heap> = None;
        enginehook_telemetry::timed!(super::HEAP_CREATE_TIME);
        let _doing = enginehook_telemetry::doing::enter(match class {
            HeapKind::Upload => enginehook_telemetry::doing::Doing::HeapUpload,
            HeapKind::Readback => enginehook_telemetry::doing::Doing::HeapReadback,
            HeapKind::Default | HeapKind::GpuUpload => enginehook_telemetry::doing::Doing::Heap,
        });
        // SAFETY: `desc` is an initialised C struct that outlives the call
        // and `heap` is a valid out slot.
        enginehook_telemetry::zeroed!(at zero_site(class, category, backing), bytes, unsafe { self.device.CreateHeap(&desc, &mut heap as *mut Option<ID3D12Heap>) })
            .map_err(|error| {
                tracing::error!(
                    target: "enginehook::resource",
                    hresult = format_args!("{:#010x}", error.code().0),
                    class = ?class,
                    bytes,
                    "[alloc] the driver refused a heap"
                );
                ALLOC_HEAP_CREATE
            })?;
        let heap = heap.ok_or(ALLOC_HEAP_CREATE)?;
        // GPU-written memory stays on the card before streamed content:
        // one priority per heap, set where the heap is made.
        if class == HeapKind::Default && category.written() {
            let pageable: ID3D12Pageable = heap.cast().map_err(|_| ALLOC_PRIORITY)?;
            crate::residency::set_priority(&self.device, &pageable, D3D12_RESIDENCY_PRIORITY_HIGH)
                .map_err(|_| ALLOC_PRIORITY)?;
        }
        if local(class) {
            self.local_bytes.fetch_add(bytes, Ordering::Relaxed);
            crate::machine::memory::held::made(category, bytes);
        }
        count!(super::HEAP_CREATE, bytes);
        #[cfg(feature = "diagnostics")]
        crate::measure::debug_name::set(&heap, format_args!("heap {class:?} {category:?} {bytes:#x}"));
        Ok(heap)
    }

    pub(super) fn account_destroy(&self, class: HeapKind, category: HeapCategory, bytes: u64) {
        if local(class) {
            self.local_bytes.fetch_sub(bytes, Ordering::Relaxed);
            crate::machine::memory::held::gone(category, bytes);
        }
        count!(super::HEAP_DESTROY, bytes);
    }

    /// Reserves `size` bytes aligned to `align` in `class`.
    ///
    /// The request goes to the small or medium pool of its category by size
    /// ([`size_class`]); one larger than the medium limit gets a heap of its
    /// own, freed with it. The smallest alignment is [`min_align`]'s.
    pub fn allocate(
        &self,
        class: HeapKind,
        category: HeapCategory,
        size: u64,
        align: u64,
    ) -> Result<Allocation, Refusal> {
        self.allocate_in_block(class, category, size, align).map(|(range, _)| range)
    }

    /// [`Allocator::allocate`] with the buffer over the range's block, which
    /// only structure memory has: an [`Allocation`] lives in every resource
    /// and does not carry it.
    pub(super) fn allocate_in_block(
        &self,
        class: HeapKind,
        category: HeapCategory,
        size: u64,
        align: u64,
    ) -> Result<(Allocation, Option<Whole>), Refusal> {
        if size == 0 {
            return Err(RANGE_ZERO_SIZE);
        }
        if !align.is_power_of_two() {
            return Err(RANGE_BAD_ALIGNMENT);
        }
        self.check_class(class)?;
        let align = align.max(min_align(class, category, self.tight_buffers));
        let rounded = size.checked_next_multiple_of(align.min(PLACEMENT_ALIGN)).ok_or(RANGE_BAD_ALIGNMENT)?;
        if let Some(sc) = size_class(self.block_bytes, category, rounded, align) {
            let pool = &self.pools[pool_index(class, category, sc)];
            let block_bytes = pool_block_bytes(self.block_bytes, (class, category, sc));
            let src = HeapMaker { a: self, class, category, block_bytes, asked: rounded };
            let (a, block) = pool::alloc(pool, &src, rounded, align)?;
            super::trace::record(pool_index(class, category, sc) as u8, true, rounded, align, range_place(&a));
            count!(super::ALLOC, a.size);
            let kind = Kind::Pooled(a, sc);
            let range = Allocation { class, category, kind, heap: block.heap, offset: a.offset, size: a.size, heap_bytes: 0 };
            return Ok((range, block.whole));
        }
        let rounded = rounded.checked_next_multiple_of(PLACEMENT_ALIGN).ok_or(RANGE_BAD_ALIGNMENT)?;
        let heap_bytes =
            rounded.checked_next_multiple_of(heap_alignment(category)).ok_or(RANGE_BAD_ALIGNMENT)?;
        let block = enginehook_telemetry::timed!(
            super::HEAP_CREATE_CALLER_TIME,
            made_log::timed((Made::Own, class, category), rounded, heap_bytes, || {
                self.create_block(class, category, heap_bytes, Backing::Dedicated)
            })
        )?;
        if enginehook_telemetry::enabled() {
            self.dedicated_bytes[class_index(class)].fetch_add(heap_bytes, Ordering::Relaxed);
        }
        super::trace::record(own_heap(class, category), true, rounded, align, block.heap.as_raw() as u64);
        count!(super::DEDICATED, heap_bytes);
        count!(super::ALLOC, rounded);
        let kind = Kind::Dedicated;
        Ok((Allocation { class, category, kind, heap: block.heap, offset: 0, size: rounded, heap_bytes }, block.whole))
    }

    /// Returns the range now. The caller guarantees the GPU is done with it
    /// and that every resource placed in it has been released. A pool block
    /// left empty goes back at once unless it is its pool's one spare.
    pub fn free(&self, a: Allocation) -> Result<(), Refusal> {
        count!(super::FREE, a.size);
        match a.kind {
            Kind::Pooled(p, sc) => {
                super::trace::record(pool_index(a.class, a.category, sc) as u8, false, a.size, 1, range_place(&p));
                let pool = &self.pools[pool_index(a.class, a.category, sc)];
                let block_bytes = pool_block_bytes(self.block_bytes, (a.class, a.category, sc));
                let src = HeapMaker { a: self, class: a.class, category: a.category, block_bytes, asked: 0 };
                pool::free(pool, &src, &p)
            }
            Kind::Dedicated => {
                super::trace::record(own_heap(a.class, a.category), false, a.size, 1, a.heap.as_raw() as u64);
                self.account_destroy(a.class, a.category, a.heap_bytes);
                if enginehook_telemetry::enabled() {
                    self.dedicated_bytes[class_index(a.class)].fetch_sub(a.heap_bytes, Ordering::Relaxed);
                }
                drop(a.heap);
                Ok(())
            }
        }
    }

    /// The pools' heap and allocated bytes per (class, category), and the
    /// dedicated heap bytes per class. Locks each pool once: the measuring
    /// build's memory line only, never an allocation path.
    pub fn stats(&self) -> (Vec<CategoryStats>, [(HeapKind, u64); CLASSES]) {
        let mut out = Vec::new();
        for class in CLASS_ORDER {
            for category in CATEGORY_ORDER {
                let mut row = CategoryStats { class: Some(class), category: Some(category), ..Default::default() };
                for sc in [SizeClass::Small, SizeClass::Medium] {
                    let st = self.pools[pool_index(class, category, sc)].lock().unwrap_or_else(|p| p.into_inner()).stats();
                    row.heap_bytes += st.block_bytes;
                    row.used_bytes += st.used_bytes;
                    row.blocks += st.blocks;
                    row.empty_blocks += st.empty_blocks;
                    row.sparse_blocks += st.sparse_blocks;
                    row.sparse_free_bytes += st.sparse_free_bytes;
                }
                if row.blocks != 0 {
                    out.push(row);
                }
            }
        }
        let dedicated = CLASS_ORDER.map(|c| (c, self.dedicated_bytes[class_index(c)].load(Ordering::Relaxed)));
        (out, dedicated)
    }

    /// The size and alignment `desc` takes, and the desc to place it with: a
    /// tight candidate is placed with `D3D12_RESOURCE_FLAG_USE_TIGHT_ALIGNMENT`
    /// and the device's answer for it (no second query: the device granted
    /// the tier, an invalid answer is refused by [`Allocator::place`]); a
    /// small-placement candidate asks for 4 KiB first and keeps it when the
    /// device grants it (the D3D12 protocol: the answer's alignment says);
    /// otherwise the default alignment. The answers are the device's
    /// constants, remembered ([`InfoCache`]); a buffer is asked by the unit its
    /// range is rounded to ([`class_width`]) and keeps its own `Width`.
    pub(super) fn allocation_info(
        &self,
        category: HeapCategory,
        desc: &D3D12_RESOURCE_DESC,
        cast: Option<DXGI_FORMAT>,
    ) -> (D3D12_RESOURCE_DESC, D3D12_RESOURCE_ALLOCATION_INFO) {
        let tight = tight_candidate(self.tight_buffers, category, desc);
        let mut placed = *desc;
        if tight {
            placed.Flags |= RESOURCE_FLAG_USE_TIGHT_ALIGNMENT;
        }
        let granule = if tight { TIGHT_BUFFER_ALIGN } else { PLACEMENT_ALIGN };
        let asked = D3D12_RESOURCE_DESC { Width: class_width(desc, granule), ..placed };
        let info = self.infos.get(&asked, cast, || self.ask_allocation_info(&asked, cast));
        placed.Alignment = info.placed;
        if enginehook_telemetry::enabled() && info.size != u64::MAX {
            if tight {
                count!(super::TIGHT_PLACEMENT, info.size.next_multiple_of(TIGHT_BUFFER_ALIGN));
                count!(
                    super::TIGHT_SAVED,
                    desc.Width
                        .next_multiple_of(PLACEMENT_ALIGN)
                        .saturating_sub(info.size.next_multiple_of(TIGHT_BUFFER_ALIGN))
                );
            } else if desc.Alignment == 0 && info.placed == SMALL_PLACEMENT_ALIGN {
                count!(super::SMALL_PLACEMENT, info.size);
            }
        }
        (placed, D3D12_RESOURCE_ALLOCATION_INFO { SizeInBytes: info.size, Alignment: info.alignment })
    }

    /// The device's answer for `desc`: a small-placement candidate at 4 KiB
    /// when the device grants it, else as it stands.
    ///
    /// A castable texture is asked with its `cast`: the size and alignment a
    /// driver gives it may be others than those of the same description alone.
    fn ask_allocation_info(&self, desc: &D3D12_RESOURCE_DESC, cast: Option<DXGI_FORMAT>) -> Info {
        count!(super::ALLOCATION_INFO_ASKED);
        let ask = |desc: &D3D12_RESOURCE_DESC| {
            let info = placement_info(&self.device, self.device12.as_ref(), desc, cast);
            Info { size: info.SizeInBytes, alignment: info.Alignment, placed: desc.Alignment }
        };
        if desc.Alignment == 0 && small_placement_candidate(desc) {
            let info = ask(&D3D12_RESOURCE_DESC { Alignment: SMALL_PLACEMENT_ALIGN, ..*desc });
            if info.alignment == SMALL_PLACEMENT_ALIGN && info.size != u64::MAX {
                return info;
            }
        }
        ask(desc)
    }

    /// Places a resource of `desc` in `class` memory.
    ///
    /// `initial_state` applies to default memory; upload memory is created
    /// `GENERIC_READ` and readback `COPY_DEST`, the only states D3D12 allows
    /// there. GPU-upload memory is created `GENERIC_READ` too; a UAV buffer
    /// there transitions to `UNORDERED_ACCESS` and back (`tests_uav`).
    pub fn create_placed_resource(
        &self,
        class: HeapKind,
        desc: &D3D12_RESOURCE_DESC,
        initial_state: D3D12_RESOURCE_STATES,
        clear: Option<&D3D12_CLEAR_VALUE>,
    ) -> Result<PlacedResource, Refusal> {
        let state = match class {
            HeapKind::Default => initial_state,
            HeapKind::Upload | HeapKind::GpuUpload => D3D12_RESOURCE_STATE_GENERIC_READ,
            HeapKind::Readback => D3D12_RESOURCE_STATE_COPY_DEST,
        };
        let category = self.category_for(class, desc)?;
        self.place_state(class, category, desc, state, clear)
    }

    /// Places a GPU-only buffer of `bytes` for what ray-tracing builds use
    /// beside the structures ([`HeapCategory::Build`]: scratch, decode
    /// outputs) with `ALLOW_UNORDERED_ACCESS`, in `state`. Its content is
    /// undefined until the build or the decode pass writes it; its GPU address
    /// is a multiple of 64 KiB.
    pub fn create_build_buffer(&self, bytes: u64, state: D3D12_RESOURCE_STATES) -> Result<PlacedResource, Refusal> {
        let desc = crate::resource::buffer::buffer_desc(bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        self.place_state(HeapKind::Default, HeapCategory::Build, &desc, state, None)
    }

    fn place_state(
        &self,
        class: HeapKind,
        category: HeapCategory,
        desc: &D3D12_RESOURCE_DESC,
        state: D3D12_RESOURCE_STATES,
        clear: Option<&D3D12_CLEAR_VALUE>,
    ) -> Result<PlacedResource, Refusal> {
        let placed = self.place(class, category, desc, Placement::State(state), |heap, offset, desc, out| {
            // SAFETY: `place` hands a heap range of at least the resource's
            // size, aligned as the device asked; `desc`, `clear` and the out
            // slot outlive the call.
            enginehook_telemetry::timed!(super::PLACED_CREATE_TIME);
            let _inside = Inside::enter();
            let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::Resource);
            unsafe {
                self.device.CreatePlacedResource(
                    heap,
                    offset,
                    desc,
                    state,
                    clear.map(|c| c as *const D3D12_CLEAR_VALUE),
                    out as *mut Option<ID3D12Resource>,
                )
            }
        })?;
        // A placed buffer is named for the address report until it is freed;
        // a booked one is a live range besides (`Backend::create`).
        #[cfg(feature = "diagnostics")]
        crate::measure::va_check::name_created(
            &placed.resource,
            match class {
                HeapKind::Default => "placed-default",
                HeapKind::Upload => "placed-upload",
                HeapKind::GpuUpload => "placed-gpu-upload",
                HeapKind::Readback => "placed-readback",
            },
        );
        Ok(placed)
    }

    /// Places a default-memory texture of `desc` in the enhanced-barrier
    /// layout `layout` (`CreatePlacedResource2`): the texture has no legacy
    /// state, so every barrier on it is a layout barrier. `cast` is the one
    /// castable format views may read it as (relaxed format casting decides
    /// which pairs the device accepts), or `None`. `clear` is the optimized
    /// clear value of a render or depth target, or `None`.
    pub fn create_placed_texture(
        &self,
        desc: &D3D12_RESOURCE_DESC,
        layout: D3D12_BARRIER_LAYOUT,
        cast: Option<DXGI_FORMAT>,
        clear: Option<&D3D12_CLEAR_VALUE>,
    ) -> Result<PlacedResource, Refusal> {
        let device = self.device10.as_ref().ok_or(ALLOC_PLACED_CREATE)?;
        if cast.is_some() && self.device12.is_none() {
            return Err(ALLOC_PLACED_CREATE);
        }
        let casts: &[DXGI_FORMAT] = match &cast {
            Some(format) => std::slice::from_ref(format),
            None => &[],
        };
        let category = self.category_for(HeapKind::Default, desc)?;
        self.place(HeapKind::Default, category, desc, Placement::Layout(layout, cast), |heap, offset, desc, out| {
            // The placed desc: its alignment is the one the range was sized for.
            let desc1 = desc1(desc);
            // SAFETY: as in `create_placed_resource`; `desc1`, `clear` and
            // `casts` outlive the call.
            enginehook_telemetry::timed!(super::PLACED_CREATE_TIME);
            let _inside = Inside::enter();
            let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::Resource);
            unsafe {
                device.CreatePlacedResource2(
                    heap,
                    offset,
                    &desc1,
                    layout,
                    clear.map(|c| c as *const D3D12_CLEAR_VALUE),
                    (!casts.is_empty()).then_some(casts),
                    out,
                )
            }
        })
    }

    /// Allocates the range for `desc` in `class` memory and lets `create`
    /// place the resource there; rolls the range back when it fails. A
    /// refusal logs the `HRESULT`, the device's removal reason and the whole
    /// placement ([`refused`]).
    fn place(
        &self,
        class: HeapKind,
        category: HeapCategory,
        desc: &D3D12_RESOURCE_DESC,
        placement: Placement,
        create: impl FnOnce(&ID3D12Heap, u64, &D3D12_RESOURCE_DESC, &mut Option<ID3D12Resource>) -> windows::core::Result<()>,
    ) -> Result<PlacedResource, Refusal> {
        self.check_class(class)?;
        let (desc, info) = enginehook_telemetry::timed!(super::ALLOCATION_INFO_TIME, self.allocation_info(category, desc, placement.cast()));
        if info.SizeInBytes == 0 || info.SizeInBytes == u64::MAX {
            // A build with stand-in formats names the use of the format its card refuses.
            let why = if crate::gpu_build::STAND_IN_TARGETS { crate::target_format::refused_use(&self.device, &desc) } else { None };
            let why = why.unwrap_or(ALLOC_INVALID_DESC);
            self.refused(why, 0, class, &desc, placement, (0, info.Alignment, info.SizeInBytes));
            return Err(why);
        }
        let align = info.Alignment.max(min_align(class, category, self.tight_buffers));
        let allocation = enginehook_telemetry::timed!(super::RANGE_TIME, self.allocate(class, category, info.SizeInBytes, align))?;
        let mut resource: Option<ID3D12Resource> = None;
        let made = create(allocation.heap(), allocation.offset(), &desc, &mut resource);
        match (made, resource) {
            (Ok(()), Some(resource)) => {
                #[cfg(feature = "shader-capture")]
                {
                    let (layout, cast) = match placement {
                        Placement::Layout(layout, cast) => (layout, cast.map_or(0, |f| f.0)),
                        Placement::State(_) => (Default::default(), 0),
                    };
                    crate::measure::capture::note_resource(&resource, Some((allocation.heap(), allocation.offset())), layout, cast);
                }
                #[cfg(feature = "diagnostics")]
                crate::measure::debug_name::set(
                    &resource,
                    format_args!(
                        "placed {category:?} dim={} {}x{}x{} mips={} fmt={} flags={:#x} at {:?}+{:#x}",
                        desc.Dimension.0,
                        desc.Width,
                        desc.Height,
                        desc.DepthOrArraySize,
                        desc.MipLevels,
                        desc.Format.0,
                        desc.Flags.0,
                        allocation.heap().as_raw(),
                        allocation.offset()
                    ),
                );
                Ok(PlacedResource { resource, allocation })
            }
            (made, _) => {
                let hr = made.err().map_or(0, |e| e.code().0);
                self.refused(ALLOC_PLACED_CREATE, hr, class, &desc, placement, (allocation.offset(), info.Alignment, info.SizeInBytes));
                // Roll back: the range was never used.
                let _ = self.free(allocation);
                Err(ALLOC_PLACED_CREATE)
            }
        }
    }

    /// The refused placement, in one line: the call's `HRESULT` (0: the call
    /// succeeded with no resource), the device's removal reason at this
    /// moment (0: alive; a removed device is also reported once by
    /// [`crate::removal`]), the desc, the initial state or layout and cast,
    /// and the heap offset, alignment and size of the range.
    #[cold]
    #[inline(never)]
    pub(super) fn refused(
        &self,
        why: Refusal,
        hr: i32,
        class: HeapKind,
        desc: &D3D12_RESOURCE_DESC,
        placement: Placement,
        (offset, alignment, size): (u64, u64, u64),
    ) {
        use enginehook_contract::refusal::hresult_name;
        let removed = crate::removal::report(&self.device, "placed-create");
        let (state, layout, cast) = match placement {
            Placement::State(s) => (s.0, -1, 0),
            Placement::Layout(l, c) => (-1, l.0, c.map_or(0, |c| c.0)),
        };
        tracing::error!(
            seam = "enginehook-d3d12/alloc",
            why = why.name(),
            hr = format_args!("{:#x}:{}", hr as u32, hresult_name(hr)),
            removed = format_args!("{:#x}:{}", removed as u32, hresult_name(removed)),
            ?class,
            dimension = desc.Dimension.0,
            width = desc.Width,
            height = desc.Height,
            depth_or_array = desc.DepthOrArraySize,
            mips = desc.MipLevels,
            format = desc.Format.0,
            samples = desc.SampleDesc.Count,
            flags = format_args!("{:#x}", desc.Flags.0),
            state = format_args!("{:#x}", state),
            layout,
            cast,
            offset = format_args!("{:#x}", offset),
            alignment = format_args!("{:#x}", alignment),
            size = format_args!("{:#x}", size),
            "placed resource refused"
        );
    }

    /// Releases the resource, then returns its memory.
    pub fn free_placed(&self, placed: PlacedResource) -> Result<(), Refusal> {
        let PlacedResource { resource, allocation } = placed;
        #[cfg(feature = "diagnostics")]
        crate::measure::va_check::name_destroyed(&resource);
        drop(resource);
        self.free(allocation)
    }

    /// [`Allocator::free_placed`] on the reserve thread, woken for it: for a
    /// caller on a title thread, where the resource's release and an emptied
    /// surplus block's heap release (a kernel video-memory free) do not
    /// belong. The caller guarantees the same as for `free`: the GPU is done
    /// with every item. The bytes count as used until the thread frees them.
    /// Without the thread (tests) they wait for [`Allocator::free_retired`]
    /// or the allocator's own drop.
    pub fn free_later(&self, items: impl IntoIterator<Item = PlacedResource>) {
        self.retired.lock().unwrap_or_else(PoisonError::into_inner).extend(items);
        self.wake.wake();
    }

    /// Frees everything [`Allocator::free_later`] took so far: the reserve
    /// thread, at each wake and tick.
    pub(crate) fn free_retired(&self) {
        self.free_now(std::mem::take(&mut *self.retired.lock().unwrap_or_else(PoisonError::into_inner)));
    }

    /// Frees `items` here: the reserve thread.
    pub(super) fn free_now(&self, items: Vec<PlacedResource>) {
        for item in items {
            count!(super::RETIRED_FREE, item.allocation.size());
            if let Err(why) = self.free_placed(item) {
                // The range came from this allocator and is freed once: a
                // bookkeeping defect, never a GPU hazard.
                tracing::error!(why = why.name(), "retired range not returned");
            }
        }
    }
}

impl MemoryUsage for Allocator {
    #[inline]
    fn local_bytes(&self) -> u64 {
        self.local_bytes.load(Ordering::Relaxed)
    }
}

/// Threads inside a placed create now (measuring build).
static INSIDE_PLACED_CREATE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A placed create longer than this is counted as long.
const LONG_PLACED_CREATE: std::time::Duration = std::time::Duration::from_micros(50);

/// One placed create, for the counters that say what its time is made of
/// (`alloc/placed-create-alone-time` and the three after it): how many
/// threads were inside one when it entered, and whether it was long. Nothing
/// without telemetry. Cost: two atomic adds, one clock read beside the timer's.
struct Inside {
    // Read only by the counters, which a plain build does not have.
    #[cfg_attr(not(feature = "telemetry"), allow(dead_code))]
    stamp: u64,
    began: Option<std::time::Instant>,
    others: u32,
}

impl Inside {
    #[inline]
    fn enter() -> Self {
        if !enginehook_telemetry::enabled() {
            return Self { stamp: 0, began: None, others: 0 };
        }
        let others = INSIDE_PLACED_CREATE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self { stamp: enginehook_telemetry::stamp(), began: Some(std::time::Instant::now()), others }
    }
}

impl Drop for Inside {
    #[inline]
    fn drop(&mut self) {
        let Some(began) = self.began else { return };
        INSIDE_PLACED_CREATE.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        match self.others {
            0 => enginehook_telemetry::since!(super::PLACED_CREATE_ALONE_TIME, self.stamp),
            1 => enginehook_telemetry::since!(super::PLACED_CREATE_BESIDE_ONE_TIME, self.stamp),
            _ => enginehook_telemetry::since!(super::PLACED_CREATE_BESIDE_MORE_TIME, self.stamp),
        };
        if began.elapsed() >= LONG_PLACED_CREATE {
            enginehook_telemetry::since!(super::PLACED_CREATE_LONG_TIME, self.stamp);
        }
    }
}
