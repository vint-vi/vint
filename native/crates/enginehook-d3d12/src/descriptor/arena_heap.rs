//! The memory of the title's descriptor and node arena (R1..R5): one D3D12
//! heap of cached system memory ([`HEAP`]) and one of card memory the CPU can
//! write, each mapped once for the whole run, and the buffer from R3 on that
//! shows both to the card, with two more buffers from 128 KiB and 64 KiB before
//! R3 for typed node views. Its one user is the
//! regions seam; the backend ([`crate::resource::D3d12Backend`]) calls [`make`].
//!
//! `Map` chooses both addresses, and the engine takes the first as R1's: R1 and
//! R2 lie in the same heap because R3 must follow them. The heaps are the
//! device's own memory, not memory of ours lent to it: a driver may check lent
//! memory page by page at every submission.
//!
//! The title names a byte by one offset from R3, in 24 bits of 16 bytes, so
//! both memories have to be one buffer: a tiled one, whose tiles are mapped
//! once, here, and never change. One call per process; nothing here runs per
//! frame.

use enginehook_contract::plan::{ArenaPlan, BufferFlags};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

/// R1+R2 are smaller than [`VIEW_LEAD`]: a view buffer would start before the heap.
pub const SHAPE: &str = "regions-heap-shape";
/// The device refused the heap in system memory (no other path).
pub const MEMORY: &str = "regions-heap";
/// The device refused the heap in card memory.
pub const VIDEO: &str = "regions-video-heap";
/// The card has no tiled buffers of tier 2, which one buffer over two
/// memories needs.
pub const TILED_TIER: &str = "regions-tiled-tier";
/// The card has no memory of its own the CPU can write (resizable BAR off).
pub const GPU_UPLOAD: &str = "regions-gpu-upload";
/// The tiles of a buffer were refused, or the device was lost before they
/// became ready.
pub const TILES: &str = "regions-tiles";
/// The queue did not reach the tile mappings within [`TILES_LIMIT_MS`]: the
/// driver holds the boot. Never a wait without an end.
pub const TILES_STALLED: &str = "regions-tiles-stalled";
/// The longest the boot waits for the tile mappings. They are the queue's
/// only work (a few thousand tiles, milliseconds on a free machine); the
/// bound is that of a loaded one, as the other boot waits.
pub const TILES_LIMIT_MS: u32 = 30_000;
/// The device refused a buffer, or gave it no GPU address.
pub const BUFFER: &str = "regions-buffer";
/// `Map` was refused, or its address is not a multiple of [`CPU_ALIGNMENT`].
pub const MAP: &str = "regions-map";

/// What the engine needs of R1's CPU address. Its allocators align from the region
/// bases (at most 256 bytes), and no code that reads the bases masks an address by
/// more than a page.
pub const CPU_ALIGNMENT: usize = 0x1000;

/// Cached system memory. The CPU reads this part back (block trailers, list
/// records, last frame's instances and bones), which a write-combined UPLOAD
/// or GPU_UPLOAD heap would make far slower.
pub const HEAP: D3D12_HEAP_PROPERTIES = D3D12_HEAP_PROPERTIES {
    Type: D3D12_HEAP_TYPE_CUSTOM,
    CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
    MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
    CreationNodeMask: 1,
    VisibleNodeMask: 1,
};

/// Card memory with a CPU address, write-combined: the CPU writes it in order
/// and never reads it.
pub const VIDEO_HEAP: D3D12_HEAP_PROPERTIES = D3D12_HEAP_PROPERTIES {
    Type: D3D12_HEAP_TYPE_GPU_UPLOAD,
    CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
    MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
    CreationNodeMask: 1,
    VisibleNodeMask: 1,
};

/// Bytes of one tile of a buffer.
pub const TILE: u64 = D3D12_TILED_RESOURCE_TILE_SIZE_IN_BYTES as u64;
const _: () = assert!(TILE == ArenaPlan::GRANULE);

/// The last bytes of R1+R2, which the buffers for typed views start in.
pub const VIEW_LEAD: u64 = 0x2_0000;

/// How many bytes before R3 each arena buffer starts: the arena buffer at R3
/// and two more 128 KiB and 64 KiB before it (whole tiles). `0x2_0000 % 12 == 8` and `0x1_0000 % 12 == 4`,
/// so every 4-aligned node offset `o >= 0` is a whole 12-byte element from
/// exactly one of the three starts (`o + lead`): a typed `R32G32B32` view of
/// any 16-aligned node is a real D3D12 typed view on one of them
/// (`node_view::native_arm`). The R1+R2 bytes under the two extra starts
/// are never read: every view starts at a node, at or after R3.
///
/// **Overlapping buffers, legal without aliasing barriers.** The D3D12
/// memory model ("Memory Aliasing and Data Inheritance"; the enhanced-barriers
/// spec, "Placed resource aliasing") gives buffers no layout and no
/// compression metadata, and lists buffers (with simultaneous-access
/// textures) as the resources whose content is inherited across aliased
/// placed resources: every buffer placed over the same bytes sees the same
/// data. An aliasing barrier exists to switch which resource's layout or
/// metadata owns the memory; buffers have neither, so overlapping placed
/// buffers may be used concurrently, the only rule being the ordinary
/// read/write hazard rule, the same as two views of one buffer. Here the GPU
/// only reads through the extra buffers (SRVs; the CPU writes the memory),
/// like the arena buffer's own SRVs. They are the same memory seen from
/// three starts: no copy, no extra memory, no per-draw cost.
pub const VIEW_BASES: [u64; 3] = [0, VIEW_LEAD, 0x1_0000];

/// One run of tiles of a buffer over a heap, all in whole tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// Over the heap in card memory, else the one in system memory.
    pub video: bool,
    /// The run's first tile in the buffer.
    pub tile: u32,
    /// Its first tile in the heap.
    pub from: u32,
    pub tiles: u32,
}

/// The runs of the buffer that starts `lead` bytes before R3: the RAM from
/// there on, then all of the card memory.
pub fn runs(plan: &ArenaPlan, lead: u64) -> Vec<Run> {
    let tiles = |bytes: u64| (bytes / TILE) as u32;
    let ram = Run { video: false, tile: 0, from: tiles(plan.before() - lead), tiles: tiles(lead + plan.ram()) };
    let video = Run { video: true, tile: ram.tiles, from: 0, tiles: tiles(plan.video()) };
    [ram, video].into_iter().filter(|run| run.tiles != 0).collect()
}

/// A heap and the buffer over all of it that is mapped for its life.
struct Mapped {
    cpu: usize,
    /// The buffer goes before its heap.
    _buffer: ID3D12Resource,
    heap: ID3D12Heap,
}

/// The arena's heaps and the buffers over them: the book's host object for a
/// [`Plan::Arena`](enginehook_contract::plan::Plan::Arena). One owner, one
/// lifetime: everything is made together in [`make`] and dropped together.
///
/// Fields drop in order, so the buffers are released before their heaps.
pub struct ArenaHost {
    /// The arena buffer, from R3 on.
    pub resource: ID3D12Resource,
    /// The buffers starting `VIEW_BASES[1]` and `VIEW_BASES[2]` bytes before
    /// R3, each to the end of the arena.
    pub offset_views: [ID3D12Resource; 2],
    pub gpu_va: u64,
    /// CPU address of R3.
    pub cpu: usize,
    /// Bytes of the arena buffer.
    pub bytes: u64,
    ram: Mapped,
    video: Option<Mapped>,
}

impl ArenaHost {
    /// The three buffers' `ID3D12Resource` pointers in [`VIEW_BASES`] order
    /// (borrowed: the host owns them).
    pub fn resources(&self) -> [usize; 3] {
        let [a, b] = &self.offset_views;
        [self.resource.as_raw() as usize, a.as_raw() as usize, b.as_raw() as usize]
    }

    /// Where the CPU writes the part in card memory; 0 without one.
    pub fn video_cpu(&self) -> usize {
        self.video.as_ref().map_or(0, |video| video.cpu)
    }

    /// The heap in system memory.
    pub fn ram(&self) -> &ID3D12Heap {
        &self.ram.heap
    }

    /// The heap in card memory.
    pub fn video(&self) -> Option<&ID3D12Heap> {
        self.video.as_ref().map(|video| &video.heap)
    }
}

/// The native buffer desc over `bytes`: row major, with the
/// plan's flags (the arena keeps the engine's UAV bit).
pub fn buffer_desc(bytes: u64, flags: BufferFlags) -> D3D12_RESOURCE_DESC {
    let mut native = D3D12_RESOURCE_FLAG_NONE;
    if flags.unordered_access {
        native |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    }
    if flags.deny_shader_resource {
        native |= D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE;
    }
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: native,
    }
}

/// Logs a refused call and names it.
fn refused(why: &'static str, bytes: u64) -> impl Fn(windows::core::Error) -> &'static str {
    move |error| {
        tracing::error!(why, bytes, error = %error, "arena");
        why
    }
}

/// A zeroed heap of `bytes` and its CPU address.
fn mapped(device: &ID3D12Device, properties: D3D12_HEAP_PROPERTIES, bytes: u64, why: &'static str) -> Result<Mapped, &'static str> {
    let desc = D3D12_HEAP_DESC { SizeInBytes: bytes, Properties: properties, Alignment: 0, Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: a live device, a complete description, a local out slot.
    enginehook_telemetry::zeroed!(HEAP_ARENA, bytes, unsafe { device.CreateHeap(&desc, &mut heap) }).map_err(refused(why, bytes))?;
    let heap = heap.ok_or(why)?;
    let mut buffer: Option<ID3D12Resource> = None;
    let desc = buffer_desc(bytes, BufferFlags { unordered_access: true, deny_shader_resource: false });
    // SAFETY: the heap is `bytes` long; a complete description, a local out slot.
    unsafe { device.CreatePlacedResource(&heap, 0, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer) }.map_err(refused(BUFFER, bytes))?;
    let buffer = buffer.ok_or(BUFFER)?;
    #[cfg(feature = "diagnostics")]
    crate::measure::debug_name::set(&buffer, format_args!("arena memory bytes={bytes}"));
    let mut start = std::ptr::null_mut();
    // SAFETY: a CPU-visible buffer and a local out slot. No read range: the
    // CPU may read all of it (the card memory it does not read, by contract).
    // It stays mapped until the host is dropped.
    unsafe { buffer.Map(0, None, Some(&mut start)) }.map_err(refused(MAP, bytes))?;
    let cpu = start as usize;
    if cpu == 0 || !cpu.is_multiple_of(CPU_ALIGNMENT) {
        tracing::error!(why = MAP, address = cpu, "arena map address");
        return Err(MAP);
    }
    Ok(Mapped { cpu, _buffer: buffer, heap })
}

fn answers<T: Default>(device: &ID3D12Device, feature: D3D12_FEATURE) -> T {
    let mut out = T::default();
    // SAFETY: `T` is the feature's own structure. A runtime that does not know
    // the feature leaves it zero: not supported.
    let _ = unsafe { device.CheckFeatureSupport(feature, (&raw mut out).cast(), size_of::<T>() as u32) };
    out
}

/// Refuses a card that cannot hold `plan`, before anything is made.
fn support(device: &ID3D12Device, plan: &ArenaPlan) -> Result<(), &'static str> {
    let options: D3D12_FEATURE_DATA_D3D12_OPTIONS = answers(device, D3D12_FEATURE_D3D12_OPTIONS);
    let more: D3D12_FEATURE_DATA_D3D12_OPTIONS16 = answers(device, D3D12_FEATURE_D3D12_OPTIONS16);
    supported(plan, options.TiledResourcesTier, more.GPUUploadHeapSupported.as_bool())
}

/// [`support`] over the device's two answers. Device-free.
pub fn supported(plan: &ArenaPlan, tier: D3D12_TILED_RESOURCES_TIER, gpu_upload: bool) -> Result<(), &'static str> {
    if plan.before() < VIEW_LEAD {
        return Err(SHAPE);
    }
    if tier.0 < D3D12_TILED_RESOURCES_TIER_2.0 {
        return Err(TILED_TIER);
    }
    if plan.video() != 0 && !gpu_upload {
        return Err(GPU_UPLOAD);
    }
    Ok(())
}

/// Makes the heaps of `plan`, maps them, and makes the arena buffer and the
/// two view buffers over them, ready for every queue when this returns. The
/// memory is zeroed by the device, as fresh system memory is.
pub fn make(device: &ID3D12Device, plan: &ArenaPlan) -> Result<ArenaHost, &'static str> {
    support(device, plan)?;
    let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::DescriptorArena);
    let ram = mapped(device, HEAP, plan.ram_heap(), MEMORY)?;
    let video = (plan.video() != 0).then(|| mapped(device, VIDEO_HEAP, plan.video(), VIDEO)).transpose()?;
    if let Some(video) = &video {
        // The shaders read it at every draw: the last memory to leave the card.
        let kept = video.heap.cast::<ID3D12Pageable>().is_ok_and(|heap| {
            crate::residency::set_priority(device, &heap, D3D12_RESIDENCY_PRIORITY_HIGH).is_ok()
        });
        if !kept {
            return Err(VIDEO);
        }
    }
    let reserve = |lead: u64| -> Result<ID3D12Resource, &'static str> {
        let bytes = lead + plan.buffer();
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: a live device, a complete description, a local out slot.
        unsafe { device.CreateReservedResource(&buffer_desc(bytes, plan.flags()), D3D12_RESOURCE_STATE_COMMON, None, &mut buffer) }
            .map_err(refused(BUFFER, bytes))?;
        let buffer = buffer.ok_or(BUFFER)?;
        #[cfg(feature = "diagnostics")]
        crate::measure::debug_name::set(&buffer, format_args!("arena view lead={lead}"));
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_resource(&buffer, Some((&ram.heap, plan.before() - lead)), Default::default(), 0);
        Ok(buffer)
    };
    let buffers = [reserve(VIEW_BASES[0])?, reserve(VIEW_BASES[1])?, reserve(VIEW_BASES[2])?];
    let heap_of = |run: &Run| if run.video { video.as_ref().map(|video| &video.heap) } else { Some(&ram.heap) };
    show(device, plan, &buffers, heap_of, plan.size())?;
    let [resource, a, b] = buffers;
    // SAFETY: a live buffer.
    let gpu_va = unsafe { resource.GetGPUVirtualAddress() };
    if gpu_va == 0 {
        return Err(BUFFER);
    }
    use crate::machine::memory::shared_ledger::{Item, object};
    object(Item::Arena, &ram.heap, plan.ram_heap());
    if let Some(video) = &video {
        object(Item::ArenaCard, &video.heap, plan.video());
    }
    let cpu = ram.cpu + plan.before() as usize;
    Ok(ArenaHost { resource, offset_views: [a, b], gpu_va, cpu, bytes: plan.buffer(), ram, video })
}

/// Maps the tiles of the three buffers and waits until every queue sees them.
fn show<'h>(
    device: &ID3D12Device,
    plan: &ArenaPlan,
    buffers: &[ID3D12Resource; 3],
    heap_of: impl Fn(&Run) -> Option<&'h ID3D12Heap>,
    bytes: u64,
) -> Result<(), &'static str> {
    // It lives until the wait below ends its only work: D3D12 does not keep a
    // released queue for the work still on it.
    // SAFETY: a live device.
    let queue: ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()) }.map_err(refused(TILES, bytes))?;
    // SAFETY: a live device and queue. Each run lies in its buffer and in its
    // heap (`runs`), and every array has one entry and lives for the call.
    let fence = unsafe {
        for (buffer, lead) in buffers.iter().zip(VIEW_BASES) {
            for run in runs(plan, lead) {
                queue.UpdateTileMappings(
                    buffer,
                    1,
                    Some(&D3D12_TILED_RESOURCE_COORDINATE { X: run.tile, ..Default::default() }),
                    Some(&D3D12_TILE_REGION_SIZE { NumTiles: run.tiles, ..Default::default() }),
                    heap_of(&run),
                    1,
                    None,
                    Some(&run.from),
                    Some(&run.tiles),
                    D3D12_TILE_MAPPING_FLAG_NONE,
                );
            }
        }
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(refused(TILES, bytes))?;
        queue.Signal(&fence, 1).map_err(refused(TILES, bytes))?;
        fence
    };
    // A bounded wait as every other one: a lost device and a queue that does
    // not move are told apart and both named.
    match crate::fence::wait_raw(&fence, 1, 1, TILES_LIMIT_MS) {
        Ok(()) => {}
        Err(error) if error.is_timeout() => {
            tracing::error!(why = TILES_STALLED, bytes, limit_ms = TILES_LIMIT_MS, "arena");
            return Err(TILES_STALLED);
        }
        Err(error) => {
            tracing::error!(why = TILES, bytes, error = ?error, "arena");
            return Err(TILES);
        }
    }
    drop(queue);
    // SAFETY: a live device.
    unsafe { device.GetDeviceRemovedReason() }.map_err(refused(TILES, bytes))
}
