//! The native GPU range engine node views point into: the engine's R3..R5
//! descriptor/node arena, one CPU-written / GPU-read buffer over the engine's
//! own memory. Two of the
//! engine's pools lie in card memory: the buffer
//! shows them after the RAM, the CPU has them at an address of their own
//! ([`Video`]). [`ArenaPlan::offset_of`] is the one conversion from an engine
//! CPU address to a byte of the buffer.
//!
//! Three facts, each set once and in order, all by the regions seam
//! (`create/descriptor-regions`, adapter):
//! 1. [`expect`]: where it committed R3..R5 and how wide the engine asks the
//!    slot-`0x428` buffer to be. Device slot `0x428` answers only this shape.
//! 2. [`register`]: the GPU range of the buffer it booked in the `ResourceBook`
//!    (`Plan::Arena`).
//! 3. [`register_resources`]: the booked host's three `ID3D12Resource`s in
//!    [`VIEW_BASES`] order: the arena buffer (the one slot `0x428` answers and
//!    node views are created on) and the two buffers over the same memory
//!    that start 128 KiB and 64 KiB before R3, which only typed node SRVs off their
//!    element on the arena buffer use ([`element_start`]). The pointers are
//!    borrowed: the book owns the buffers and their heaps for the process
//!    (and the engine holds the reference slot `0x428` gave).
//!
//! Before 2 every node CBV is the named refusal `descriptor-node-va-unported`:
//! the CPU address of the arena is not a GPU VA on PC.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_BUFFER, ID3D12Resource};
use windows::core::Interface;

pub use super::arena_heap::{VIEW_BASES, VIEW_LEAD};

/// A second arena registration.
pub const ARENA_SECOND: &str = "descriptor-arena-second";
/// A regions plan with a null base, an empty or overflowing range.
pub const ARENA_PLAN: &str = "regions-layout";

/// Where the regions seam placed R3..R5 (CPU) and the engine's buffer width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArenaPlan {
    pub cpu_base: usize,
    /// `R3 + R4 + R5`: the `Width` the engine's slot-`0x428` desc carries.
    pub engine_bytes: u64,
    /// The mapped RAM at `cpu_base` (R3..R5 plus the tail that keeps a
    /// 256-byte rounded CBV of the last node inside the buffer).
    pub native_bytes: u64,
    pub video: Video,
}

/// The arena's part in card memory; no bytes without one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Video {
    /// Where the CPU writes it. Never read: the memory is write-combined.
    pub cpu: usize,
    pub bytes: u64,
}

impl ArenaPlan {
    pub fn new(cpu_base: usize, engine_bytes: u64, native_bytes: u64) -> Result<Self, &'static str> {
        let end = (cpu_base as u64).checked_add(native_bytes);
        if cpu_base == 0 || engine_bytes == 0 || native_bytes < engine_bytes || end.is_none() {
            return Err(ARENA_PLAN);
        }
        Ok(Self { cpu_base, engine_bytes, native_bytes, video: Video::default() })
    }

    /// The same RAM with `video` after it in the buffer, which the engine then
    /// asks for as a whole.
    pub fn with_video(self, video: Video) -> Result<Self, &'static str> {
        let (from, ram) = (video.cpu as u64, self.cpu_base as u64);
        let apart = from.checked_add(video.bytes).is_some_and(|end| end <= ram || from >= ram + self.native_bytes);
        if video.cpu == 0 || video.bytes == 0 || !apart {
            return Err(ARENA_PLAN);
        }
        Ok(Self { engine_bytes: self.native_bytes + video.bytes, video, ..self })
    }

    /// The byte of the arena buffer the engine CPU address `cpu` names, when
    /// `[cpu, cpu + size)` lies in the RAM or in the card memory.
    #[inline]
    pub fn offset_of(&self, cpu: u64, size: u64) -> Option<u64> {
        let ram = self.cpu_base as u64;
        if within(ram, self.native_bytes, cpu, size) {
            return Some(cpu - ram);
        }
        let video = self.video.cpu as u64;
        within(video, self.video.bytes, cpu, size).then(|| self.native_bytes + (cpu - video))
    }

    /// The CPU address of the buffer's byte `offset` ([`Self::offset_of`]
    /// turned round).
    pub fn cpu_of(&self, offset: u64) -> u64 {
        match offset.checked_sub(self.native_bytes) {
            Some(at) if self.video.bytes != 0 => self.video.cpu as u64 + at,
            _ => self.cpu_base as u64 + offset,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    gpu_va: u64,
    bytes: u64,
}

static PLAN: OnceLock<ArenaPlan> = OnceLock::new();
static ARENA: OnceLock<Range> = OnceLock::new();
static RESOURCES: OnceLock<[usize; 3]> = OnceLock::new();
/// The three buffers' byte widths, beside [`RESOURCES`].
static WIDTHS: OnceLock<[u64; 3]> = OnceLock::new();

/// Records the regions plan, once.
pub fn expect(plan: ArenaPlan) -> Result<(), &'static str> {
    PLAN.set(plan).map_err(|_| ARENA_SECOND)
}

/// The regions plan, when the regions seam ran.
pub fn plan() -> Option<ArenaPlan> {
    PLAN.get().copied()
}

/// The engine's three node regions, in address order, and the card memory
/// after them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    R3,
    R4,
    R5,
    Card,
}

static STARTS: OnceLock<[u64; 3]> = OnceLock::new();

/// Records where R4, R5 and the card memory start, in bytes from R3, once.
pub fn register_regions(starts: [u64; 3]) -> Result<(), &'static str> {
    STARTS.set(starts).map_err(|_| ARENA_SECOND)
}

/// The region of arena offset `offset` with R4, R5 and the card memory at
/// `starts`.
pub fn region_in([r4, r5, card]: [u64; 3], offset: u64) -> Region {
    if offset >= card {
        Region::Card
    } else if offset >= r5 {
        Region::R5
    } else if offset >= r4 {
        Region::R4
    } else {
        Region::R3
    }
}

/// [`region_in`] with the recorded starts (counters only: no path is chosen
/// by it).
pub fn region(offset: u64) -> Option<Region> {
    STARTS.get().map(|&starts| region_in(starts, offset))
}

/// Records the arena's native GPU range, once.
pub fn register(gpu_va: u64, bytes: u64) -> Result<(), &'static str> {
    ARENA.set(Range { gpu_va, bytes }).map_err(|_| ARENA_SECOND)
}

/// The arena's GPU VA, once registered.
pub fn gpu_va() -> Option<u64> {
    ARENA.get().map(|arena| arena.gpu_va)
}

/// Records the booked host's three buffer pointers ([`VIEW_BASES`] order,
/// `ArenaHost::resources`), once, with each buffer's byte width read here
/// once (`GetDesc`): the node view creates compare their range with it
/// instead of asking the resource per create. A resource that is not a
/// buffer is [`ARENA_PLAN`].
pub fn register_resources(resources: [usize; 3]) -> Result<(), &'static str> {
    if resources.contains(&0) {
        return Err(ARENA_PLAN);
    }
    let mut widths = [0u64; 3];
    for (width, &raw) in widths.iter_mut().zip(&resources) {
        let raw = raw as *mut core::ffi::c_void;
        // SAFETY: a non-null `ID3D12Resource` of the booked arena host,
        // alive for the process (the book owns it); borrowed for the read.
        let resource = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.ok_or(ARENA_PLAN)?;
        // SAFETY: a live resource; `GetDesc` reads its description.
        let desc = unsafe { resource.GetDesc() };
        if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER {
            return Err(ARENA_PLAN);
        }
        *width = desc.Width;
    }
    // The widths first: a reader that sees the buffers sees their widths.
    WIDTHS.set(widths).map_err(|_| ARENA_SECOND)?;
    RESOURCES.set(resources).map_err(|_| ARENA_SECOND)
}

/// The buffer starting `VIEW_BASES[index]` bytes before R3 and its byte
/// width (read once at [`register_resources`]), once registered.
#[inline]
pub fn view_buffer(index: usize) -> Option<(usize, u64)> {
    let (resources, widths) = (RESOURCES.get()?, WIDTHS.get()?);
    Some((*resources.get(index)?, widths[index]))
}

/// The byte width of `resource` when it is one of the three arena buffers
/// (read once at [`register_resources`]), else `None`.
#[inline]
pub fn buffer_width(resource: usize) -> Option<u64> {
    let (resources, widths) = (RESOURCES.get()?, WIDTHS.get()?);
    resources.iter().position(|&r| r == resource).map(|index| widths[index])
}

/// The booked arena buffer's `ID3D12Resource` pointer, once registered.
pub fn resource() -> Option<usize> {
    RESOURCES.get().map(|resources| resources[0])
}

/// The buffer starting `VIEW_BASES[index]` bytes before R3, once registered.
pub fn view_resource(index: usize) -> Option<usize> {
    RESOURCES.get().and_then(|resources| resources.get(index).copied())
}

/// The first of the [`VIEW_BASES`] buffers on which arena byte `offset`
/// starts a whole `element`: its index and the offset inside it
/// (`offset + lead`; every buffer starts at or before R3, so any arena
/// offset lies inside all three). The arena buffer (lead 0) whenever it
/// fits; a 12-byte element at `4 mod 12` lies on the buffer 128 KiB before
/// R3, at `8 mod 12` on the one 64 KiB before. `None` when no start fits (an
/// element no lead pattern covers, e.g. 24 bytes at `20 mod 24`).
/// Device-free.
#[inline]
pub fn element_start(offset: u64, element: u64) -> Option<(usize, u64)> {
    if element == 0 {
        return None;
    }
    VIEW_BASES.iter().enumerate().find_map(|(index, &lead)| {
        let start = offset.checked_add(lead)?;
        (rem(start, element) == 0).then_some((index, start))
    })
}

/// `bytes % element` (`element != 0`): a mask for the power-of-two
/// elements (every typed and raw element but the 12-byte one), no divide.
#[inline]
fn rem(bytes: u64, element: u64) -> u64 {
    if element.is_power_of_two() { bytes & (element - 1) } else { bytes % element }
}

/// The whole elements in `bytes` (`element != 0`, `bytes` a multiple of
/// it, [`element_start`]): a shift for a power-of-two element.
#[inline]
pub fn whole(bytes: u64, element: u64) -> u64 {
    if element.is_power_of_two() { bytes >> element.trailing_zeros() } else { bytes / element }
}

/// Whether `[location, location + size)` lies inside the registered arena.
#[inline]
pub fn contains(location: u64, size: u64) -> bool {
    ARENA.get().is_some_and(|arena| within(arena.gpu_va, arena.bytes, location, size))
}

/// Whether `location` starts inside the registered GPU range but
/// `[location, location + size)` leaves it (an arena address whose real
/// length overruns the buffer). Device-free given the range.
pub fn gpu_overrun_in(gpu: Option<(u64, u64)>, location: u64, size: u64) -> bool {
    gpu.is_some_and(|(va, bytes)| within(va, bytes, location, 1) && !within(va, bytes, location, size))
}

/// [`gpu_overrun_in`] against the registered arena buffer: one load, two compares.
#[inline]
pub fn gpu_overrun(location: u64, size: u64) -> bool {
    gpu_overrun_in(ARENA.get().map(|arena| (arena.gpu_va, arena.bytes)), location, size)
}

/// A node CPU address inside the arena: the buffer and the byte offset of
/// `node` in it, when `[node, node + size)` lies inside the registered buffer.
#[inline]
pub fn node(node: usize, size: u64) -> Option<(usize, u64)> {
    let (plan, resources) = (PLAN.get()?, RESOURCES.get()?);
    plan.offset_of(node as u64, size).map(|offset| (resources[0], offset))
}

/// Range arithmetic, device-free.
pub fn within(start: u64, bytes: u64, location: u64, size: u64) -> bool {
    let offset = location.wrapping_sub(start);
    offset < bytes && size <= bytes - offset
}

/// The arena offset of `address` when it lies inside the CPU memory the
/// regions seam recorded ([`ArenaPlan::offset_of`]). Device-free.
#[inline]
pub fn cpu_offset_in(plan: Option<ArenaPlan>, address: u64) -> Option<u64> {
    plan?.offset_of(address, 1)
}

/// [`cpu_offset_in`] against the recorded regions plan: `Some` names an
/// engine CPU address handed to a call that takes a GPU VA (on the console
/// the R3..R5 CPU and GPU addresses are equal; on PC they are not). One
/// atomic load and one compare: a guard for the slots that pass an engine
/// GPU address through to D3D12 unchanged.
#[inline]
pub fn cpu_offset(address: u64) -> Option<u64> {
    cpu_offset_in(PLAN.get().copied(), address)
}

/// The GPU VA of the arena byte the engine CPU address `cpu` names, when
/// `[cpu, cpu + size)` lies inside the registered buffer: the buffer shows the
/// very memory the engine writes (`Plan::Arena`). Device-free.
#[inline]
pub fn gpu_address_in(plan: Option<ArenaPlan>, gpu: Option<(u64, u64)>, cpu: u64, size: u64) -> Option<u64> {
    let (plan, (gpu_va, bytes)) = (plan?, gpu?);
    plan.offset_of(cpu, size).filter(|&offset| within(0, bytes, offset, size)).map(|offset| gpu_va + offset)
}

/// [`gpu_address_in`] against the recorded plan and registered range: the GPU
/// address the engine's identity "CPU to GPU address" step stands for on PC
/// for memory it carved out of the arena. Two atomic loads and one compare.
#[inline]
pub fn gpu_address(cpu: u64, size: u64) -> Option<u64> {
    gpu_address_in(plan(), ARENA.get().map(|arena| (arena.gpu_va, arena.bytes)), cpu, size)
}

/// Where an engine `BufferLocation` lies relative to the arena, for a stop
/// report only (never a path choice).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Inside the registered GPU range, at this offset.
    Gpu(u64),
    /// In the arena's CPU memory, the byte at this offset: a CPU address the
    /// engine handed over as a GPU VA (the console's R3 CPU and GPU bases are
    /// equal; on PC they are not).
    Cpu(u64),
    /// Neither.
    Outside,
}

impl Place {
    /// The stop field name.
    pub fn name(self) -> &'static str {
        match self {
            Place::Gpu(_) => "arena-gpu",
            Place::Cpu(_) => "arena-cpu",
            Place::Outside => "outside-arena",
        }
    }

    /// The offset inside the arena (0 when outside).
    pub fn offset(self) -> u64 {
        match self {
            Place::Gpu(offset) | Place::Cpu(offset) => offset,
            Place::Outside => 0,
        }
    }
}

/// [`place`] over explicit facts. Device-free.
pub fn place_in(plan: Option<ArenaPlan>, gpu: Option<(u64, u64)>, location: u64) -> Place {
    if let Some((gpu_va, bytes)) = gpu
        && within(gpu_va, bytes, location, 1)
    {
        return Place::Gpu(location - gpu_va);
    }
    cpu_offset_in(plan, location).map_or(Place::Outside, Place::Cpu)
}

/// Where `location` lies against the registered arena (report only).
pub fn place(location: u64) -> Place {
    place_in(plan(), ARENA.get().map(|arena| (arena.gpu_va, arena.bytes)), location)
}
