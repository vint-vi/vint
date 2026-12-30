//! Seam `create/descriptor-regions`: the engine's R1..R5 graphics memory
//! created natively.
//!
//! - Arguments: the five sizes R1..R5 (rcx, rdx, r8, r9, stack), returns `al = 1`.
//! - **Object**: R1+R2 CPU-only engine memory (descriptor index space and the
//!   R1 free-list links); R3..R5 CPU-written / GPU-read node data, the
//!   engine's own per-submission arena.
//! - **Allocation**: one [`Plan::Arena`] of the device owner's
//!   `ResourceBook`: one heap of cached system memory for R1..R5, less what of
//!   R4 lies in card memory, and a 64 KiB
//!   [`TAIL`] (a 256-byte rounded CBV of the last node stays inside the
//!   buffer), and one heap of card memory for the rest of R4, each mapped
//!   once. The first one's `Map` address is R1 base, so R3 sits exactly at
//!   R1 base + R1 + R2 (identity heap arithmetic). The buffer from R3 on and
//!   the two for typed views (`arena_heap::VIEW_BASES`, inside the last
//!   128 KiB of R2) are registered with `descriptor::arena`, then the engine's
//!   own device slot `0x428` call answers that booked resource
//!   (`enginehook-d3d12` `console/device/arena_slot.rs`; it creates nothing).
//! - **Outputs**: the globals the engine body writes, in its order: R1 base, R1+R2, R3 CPU/GPU base, R4 base, R5 base; after the slot the buffer's GPU
//!   VA, the engine's `descriptor_write` of the buffer record, the resource and the GPU VA.
//! - **Completion**: synchronous; the memory exists and the buffer is placed
//!   when the call returns.
//! - **Retirement**: process lifetime. The book entry (`Lifetime::Process`, keyed in the owner's resource keys) is never released by the engine; the
//!   book drops the buffers and the heaps when the device owner is dropped.
//! - **Failure**: `regions-layout`, `regions-offset-range`, `regions-second`, `regions-view-limit`,
//!   `regions-r4-parts`, `regions-device`, `regions-heap-shape`, `regions-heap`, `regions-video-heap`,
//!   `regions-tiled-tier`, `regions-gpu-upload`, `regions-tiles`, `regions-tiles-stalled`, `regions-buffer`, `regions-map` and the book's own refusals:
//!   named refusal and `STRICT STOP`.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_contract::plan::{ArenaPlan, BufferFlags, Lifetime, Plan};
use enginehook_contract::refusal::{Refusal, stop};
use enginehook_core::resources::QueueUse;
use enginehook_d3d12::descriptor::arena;
use enginehook_d3d12::gpu_build::view_slots;
use enginehook_d3d12::resource::HostResource;
use enginehook_telemetry::count;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAGS,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

use super::convert;
use super::frame_pools::{self, Parts, Places, Spot, Tables};

/// Seam of the regions create.
pub const SEAM: &str = "create/descriptor-regions";

enginehook_telemetry::counters! {
    pub REQUESTS = "descriptor-regions/requests";
    pub APPLIED = "descriptor-regions/applied";
    pub REFUSED = "descriptor-regions/refused";
}

/// Sizes not 64 KiB multiples, R1 or R3 empty, or a sum that overflows.
pub const LAYOUT: Refusal = Refusal::new("regions-layout");
/// A second regions create.
pub const SECOND: Refusal = Refusal::new("regions-second");
/// The engine's device pointer is null when the regions are created.
pub const DEVICE: Refusal = Refusal::new("regions-device");
/// The booked arena has no GPU VA, or slot `0x428` answered no buffer (it
/// stops by name itself on refusal).
pub const BUFFER: Refusal = Refusal::new("regions-buffer");
/// The device owner (and its `ResourceBook`) does not exist yet.
pub const NO_OWNER: Refusal = Refusal::new("regions-no-owner");
/// The arena's GPU range or resource was already registered.
pub const REGISTERED: Refusal = Refusal::new("regions-arena-registered");
/// The engine's slot-`0x428` answer is not the booked buffer.
pub const ANSWER: Refusal = Refusal::new("regions-arena-answer");
/// The arena buffer is larger than the engine's arena offsets can name
/// ([`OFFSET_LIMIT`]).
pub const OFFSET_RANGE: Refusal = Refusal::new("regions-offset-range");
/// The title's R4 is smaller than what leaves it for card memory.
pub const R4_PARTS: Refusal = Refusal::new("regions-r4-parts");
/// R1..R3 have more descriptor slots than the build's view heap
/// ([`Layout::check_views`]).
pub const VIEW_LIMIT: Refusal = Refusal::new("regions-view-limit");
/// The hook ran before the install recorded its facts.
pub const NOT_INSTALLED: Refusal = Refusal::new("regions-not-installed");

pub const GRANULE: u64 = 0x1_0000;
/// The tail after R5: one granule, so the last node's rounded CBV
/// (≤ 240 bytes past its end) stays inside the placed buffer.
pub const TAIL: u64 = GRANULE;
/// The last bytes of R1+R2, which the two typed-view buffers start in (the
/// backend's `VIEW_LEAD`).
pub const LEAD: u64 = arena::VIEW_LEAD;

/// The bytes past the R3 base an engine arena offset can name: the engine packs `(ptr - R3 base) >> 4` into
/// 24-bit fields of GPU-read records (words 1 and 2), so the arena buffer, the card memory included, must stay
/// within 2^28 bytes. Past it the engine's own arithmetic truncates the offsets.
pub const OFFSET_LIMIT: u64 = 1 << 28;

/// The five sizes in system memory and the card memory after them, checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub sizes: [u64; 5],
    pub card: u64,
}

impl Layout {
    /// The title's five sizes with the pools of `parts` in their places: this
    /// and [`Self::places`] are where a pool's memory is chosen.
    pub fn carved(mut sizes: [u64; 5], parts: &Parts) -> Result<Self, Refusal> {
        sizes[3] = sizes[3].checked_sub(parts.moved()).ok_or(R4_PARTS)?;
        Self::new(sizes, parts.card())
    }

    /// The pools' places in a [`Self::carved`] layout whose card memory the CPU
    /// has at `card`, `r4` being the title's own size.
    pub fn places(&self, card: usize, r4: u64, parts: &Parts) -> Places {
        let lists = Spot { cpu: card, offset: self.native_arena() };
        let constants = Spot { cpu: card + parts.lists as usize, offset: lists.offset + parts.lists };
        let batches = Spot { cpu: constants.cpu + parts.constants as usize, offset: constants.offset + parts.constants };
        Places { lists, constants, batches, r4, moved: parts.moved() }
    }

    pub fn new(sizes: [u64; 5], card: u64) -> Result<Self, Refusal> {
        if sizes.iter().chain([&card]).any(|size| size % GRANULE != 0) || sizes[0] == 0 || sizes[2] == 0 {
            return Err(LAYOUT);
        }
        // A view buffer starts `LEAD` bytes before R3, inside R1+R2.
        if sizes[0].saturating_add(sizes[1]) < LEAD {
            return Err(LAYOUT);
        }
        let total = sizes.iter().chain([&card]).try_fold(TAIL, |sum, size| sum.checked_add(*size));
        if total.is_none_or(|total| usize::try_from(total).is_err()) {
            return Err(LAYOUT);
        }
        let layout = Self { sizes, card };
        if layout.engine_arena() > OFFSET_LIMIT {
            return Err(OFFSET_RANGE);
        }
        Ok(layout)
    }

    /// R1 + R2: the CPU-only part, and R3's offset from R1 base.
    pub fn low(&self) -> u64 {
        self.sizes[0] + self.sizes[1]
    }

    /// The arena buffer from R3 on: the `Width` of the engine's slot-`0x428`
    /// desc.
    pub fn engine_arena(&self) -> u64 {
        self.native_arena() + self.card
    }

    /// The 32-byte descriptor slots of R1, R2 and R3, which the title makes
    /// its one view heap of.
    pub fn slots(&self) -> [u64; 3] {
        [0, 1, 2].map(|region| self.sizes[region] / 32)
    }

    /// The boot line of the view heap: the three parts, the slots of one of
    /// the arena's `blocks`, and what the title `configured`. A block of
    /// another size than the site table's shows here.
    pub fn line(&self, limit: u32, blocks: u32, configured: u32) -> String {
        let [persistent, sets, arena] = self.slots();
        format!(
            "view heap layout: persistent {persistent} + binding sets {sets} + node arena {arena} ({blocks} blocks of {}) = {} slots, \
             the heap takes {limit}; the title configured {configured} arena blocks",
            arena / u64::from(blocks.max(1)),
            persistent + sets + arena,
        )
    }

    /// Whether every slot is before the last one of a heap of `limit`, the
    /// null view (`gpu_build::view_slots`; `u32::MAX` is no limit). The title
    /// uses all of R3 in turn, so a part of it past the end is a stop at the
    /// first frame that comes round to it: refused here instead.
    pub fn check_views(&self, limit: u32) -> Result<(), Refusal> {
        let fits = limit == u32::MAX || self.slots().iter().sum::<u64>() < u64::from(limit);
        fits.then_some(()).ok_or(VIEW_LIMIT)
    }

    /// The arena buffer's part in system memory: R3..R5 and the tail.
    pub fn native_arena(&self) -> u64 {
        self.sizes[2] + self.sizes[3] + self.sizes[4] + TAIL
    }

    /// The memory of the five regions.
    pub fn plan(&self) -> Result<ArenaPlan, Refusal> {
        let ram = ArenaPlan::new(self.low(), self.native_arena(), arena_flags(ENGINE_FLAGS)?, Lifetime::Process);
        ram.and_then(|plan| plan.with_video(self.card)).ok_or(LAYOUT)
    }

    /// Every base the engine publishes, from R1 base.
    pub fn bases(&self, r1: usize) -> [usize; 5] {
        let mut bases = [r1; 5];
        for index in 1..5 {
            bases[index] = bases[index - 1] + self.sizes[index - 1] as usize;
        }
        bases
    }
}

/// The six immediates of the engine's `descriptor_write` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteArgs {
    pub element: u32,
    pub a3: u32,
    pub usage: u32,
    pub s1: u32,
    pub format: u32,
    pub s3: u32,
}

/// The engine addresses the replacement reads and writes, all from verified
/// rows (absolute).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub r1_base: usize,
    pub r12_size: usize,
    pub r3_cpu: usize,
    pub r3_gpu: usize,
    pub r4_base: usize,
    pub r5_base: usize,
    pub device: usize,
    pub iid: usize,
    pub record: usize,
    pub resource: usize,
    pub resource_va: usize,
    /// The device slot byte offset of the arena create (`0x428`).
    pub slot: usize,
    pub descriptor_write: usize,
    pub args: WriteArgs,
    pub constants_record: usize,
    pub constants_record_b: usize,
    /// The instance constants pool's limit in units and its bitmap pointer
    /// (rows `pool-global`; read only by the telemetry census).
    pub pool_limit: usize,
    pub pool_bitmap: usize,
    /// The frame pools' tables and layout, and what of them moves.
    pub frame_pools: Tables,
}

pub(crate) static FACTS: OnceLock<Facts> = OnceLock::new();
static CREATED: AtomicBool = AtomicBool::new(false);
/// Bytes of the regions' heap in system memory, once at boot (the memory report's row).
static COMMITTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Where they start.
static BASE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Whether `address` lies in the descriptor and constants regions.
pub fn holds(address: usize) -> bool {
    address.wrapping_sub(BASE.load(Ordering::Relaxed)) < committed_bytes()
}

/// Bytes of system memory the descriptor and constants regions hold.
pub fn committed_bytes() -> usize {
    COMMITTED.load(Ordering::Relaxed)
}

type SlotFn = unsafe extern "system" fn(
    usize,
    usize,
    *const D3D12_RESOURCE_DESC,
    u32,
    *const c_void,
    *const u8,
    *mut usize,
) -> i32;
type DescriptorWriteFn = unsafe extern "system" fn(usize, u32, u32, u32, u32, u32, u32, u32);

/// The engine's flags on its arena desc.
const ENGINE_FLAGS: i32 = 0x0002_0004;
/// `D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS` in [`ENGINE_FLAGS`].
const ENGINE_UAV: i32 = 0x4;
/// The console bit `0x20000` in [`ENGINE_FLAGS`]: no PC meaning.
const ENGINE_CONSOLE_BIT: i32 = 0x2_0000;

/// The plan flags of the engine's arena desc flags, decoded once: the UAV
/// bit, the console bit dropped, anything else refused (`regions-layout`).
pub fn arena_flags(engine: i32) -> Result<BufferFlags, Refusal> {
    if engine & !(ENGINE_UAV | ENGINE_CONSOLE_BIT) != 0 {
        return Err(LAYOUT);
    }
    Ok(BufferFlags { unordered_access: engine & ENGINE_UAV != 0, deny_shader_resource: false })
}
/// The engine's state argument.
const ENGINE_STATE: u32 = 0xFFFF_FFFF;

/// The desc the engine builds for slot `0x428`.
pub fn engine_desc(width: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: width,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAGS(ENGINE_FLAGS),
    }
}

pub extern "system" fn regions_create(r1: u64, r2: u64, r3: u64, r4: u64, r5: u64) -> u8 {
    count!(REQUESTS);
    let outcome = (|| {
        let facts = FACTS.get().ok_or(NOT_INSTALLED)?;
        // SAFETY: the engine's create call, once, before any region is used.
        unsafe { create(facts, [r1, r2, r3, r4, r5]) }
    })();
    match outcome {
        Ok(()) => {
            count!(APPLIED);
            1
        }
        Err(refusal) => {
            count!(REFUSED);
            stop(SEAM, refusal)
        }
    }
}

/// # Safety
/// `facts` are the verified addresses of the loaded image; the engine's
/// device global holds its live console device.
unsafe fn create(facts: &Facts, sizes: [u64; 5]) -> Result<(), Refusal> {
    if CREATED.swap(true, Ordering::AcqRel) {
        return Err(SECOND);
    }
    let parts = &facts.frame_pools.parts;
    let layout = Layout::carved(sizes, parts)?;
    let (blocks, configured) = (crate::title_capacity::blocks::count(), crate::title_capacity::blocks::configured());
    enginehook_contract::elog!(boot, info, "{}", layout.line(view_slots(), blocks, configured));
    layout.check_views(view_slots())?;
    // SAFETY: the device global the engine reads.
    let device = unsafe { (facts.device as *const usize).read() };
    if device == 0 {
        return Err(DEVICE);
    }
    let owner = crate::device::owner().ok_or(NO_OWNER)?;
    let plan = layout.plan()?;
    let Booked { resource, gpu_va, r3, card_cpu } = book_arena(owner, &plan)?;
    let r1 = r3 - layout.low() as usize;
    let [_, _, _, r4, r5] = layout.bases(r1);
    BASE.store(r1, Ordering::Relaxed);
    COMMITTED.store(plan.ram_heap() as usize, Ordering::Relaxed);
    enginehook_contract::elog!(
        boot,
        info,
        "descriptor regions: {} MiB of RAM mapped at {r1:#x}, node arena at {r3:#x}; {} MiB of card memory at {card_cpu:#x}; one buffer at {gpu_va:#x}",
        plan.ram_heap() >> 20,
        plan.video() >> 20,
    );
    // SAFETY: the engine's globals (verified rows); the engine's order.
    unsafe {
        put(facts.r1_base, r1 as u64);
        put(facts.r12_size, layout.low());
        put(facts.r3_cpu, r3 as u64);
        put(facts.r3_gpu, r3 as u64);
        put(facts.r4_base, r4 as u64);
        put(facts.r5_base, r5 as u64);
    }
    let expected = arena::ArenaPlan::new(r3, layout.native_arena(), layout.native_arena())
        .and_then(|plan| plan.with_video(arena::Video { cpu: card_cpu, bytes: layout.card }))
        .map_err(|_| LAYOUT)?;
    arena::expect(expected).map_err(|_| SECOND)?;
    arena::register_regions([(r4 - r3) as u64, (r5 - r3) as u64, layout.native_arena()]).map_err(|_| SECOND)?;
    // The title gets its first address there from its pools' layout, later.
    convert::publish(&expected, NOT_INSTALLED)?;
    frame_pools::place(layout.places(card_cpu, sizes[3], parts))?;
    let desc = engine_desc(layout.engine_arena());
    let mut out = 0usize;
    // The engine's own slot-0x428 call on its device: answered with the booked
    // buffer. SAFETY: a console device object: its first word is its table, whose
    // entry at the verified slot offset is the arena create (same arguments as
    // the engine's call).
    let hr = unsafe {
        let table = (device as *const *const usize).read();
        let slot: SlotFn = std::mem::transmute(table.add(facts.slot / 8).read());
        slot(device, r3, &desc, ENGINE_STATE, std::ptr::null(), facts.iid as *const u8, &mut out)
    };
    if hr < 0 || out == 0 {
        return Err(BUFFER);
    }
    if out != resource {
        return Err(ANSWER);
    }
    let args = facts.args;
    // SAFETY: the engine's globals and its own descriptor writer with the
    // engine's arguments.
    unsafe {
        put(facts.r3_gpu, gpu_va);
        let write: DescriptorWriteFn = std::mem::transmute(facts.descriptor_write);
        write(
            facts.record,
            (layout.engine_arena() as u32) >> 2,
            args.element,
            args.a3,
            args.usage,
            args.s1,
            args.format,
            args.s3,
        );
        put(facts.resource, out as u64);
        put(facts.resource_va, gpu_va);
    }
    Ok(())
}

/// The booked arena.
pub(super) struct Booked {
    pub resource: usize,
    pub gpu_va: u64,
    /// CPU address of R3.
    pub r3: usize,
    /// CPU address of the card memory; 0 without any.
    pub card_cpu: usize,
}

/// Books `plan` in the owner's `ResourceBook`, keys its resource pointer and
/// registers the GPU range and the host's buffers with `descriptor::arena`.
/// A failure after the booking retires the entry (nothing used it).
pub(super) fn book_arena(owner: &crate::device::DeviceOwner, plan: &ArenaPlan) -> Result<Booked, Refusal> {
    let book = owner.book();
    let (key, published) = book.create(Plan::Arena(*plan))?;
    let publish = || -> Result<usize, Refusal> {
        if published.gpu_va == 0 || published.resource == 0 {
            return Err(BUFFER);
        }
        owner.keys().insert(published.resource, key)?;
        // Set once for the process: after this the arena is published. The
        // regions seam runs once (`regions-second`), so a second
        // registration is only reachable by a defect.
        // The host's three buffers (the arena buffer and the two typed-view
        // starts), read once from the booked host.
        let (resources, card_cpu) = book
            .with(key, |host, _| match host {
                HostResource::Arena(host) => Some((host.resources(), host.video_cpu())),
                _ => None,
            })?
            .filter(|(resources, _)| resources[0] == published.resource)
            .ok_or(BUFFER)?;
        let registered = arena::register(published.gpu_va, plan.buffer())
            .and_then(|()| arena::register_resources(resources));
        if registered.is_err() {
            owner.keys().remove(published.resource);
            return Err(REGISTERED);
        }
        Ok(card_cpu)
    };
    match publish() {
        Ok(card_cpu) => Ok(Booked { resource: published.resource, gpu_va: published.gpu_va, r3: published.mapped, card_cpu }),
        Err(refusal) => {
            let _ = book.release(key, QueueUse::NONE);
            Err(refusal)
        }
    }
}

/// # Safety
/// `at` is an engine global (verified row).
unsafe fn put(at: usize, value: u64) {
    // SAFETY: by this function's contract.
    unsafe { (at as *mut u64).write(value) };
}
