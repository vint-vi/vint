//! Diagnostics build only: every GPU address the title hands
//! to a list is looked up in the address ranges of the live booked resources
//! before the native call records it.
//!
//! A device hang with a page fault names only the faulting VA. Two shapes
//! were seen live: a VA that is committed memory of this
//! process (an engine CPU pointer used as a GPU address; on the console both
//! are equal) and a VA inside a destroyed resource. Neither names its
//! producer after the fact. This check stops at the record call instead, with
//! the slot, the list kind, the bound pipeline and the title call chain.
//!
//! The table is fed at the two backend decisions that own a host object
//! ([`host_created`] after `Backend::create`, [`host_destroyed`] before
//! `Backend::destroy`): every buffer-dimension resource of a booked host,
//! keyed by its own `GetGPUVirtualAddress` and width. The host's own
//! address-giving blocks outside the book are fed where their owner makes
//! and drops them ([`block_created`], [`block_destroyed`]): an address the
//! host hands to a build is checked like the title's, and a range the table
//! does not hold could be taken for the destroyed buffer whose GPU address
//! the driver gave out again.
//!
//! Every other host buffer outside the book (upload staging, placed CPU
//! sides, planes, readbacks, a built structure's scratch and inputs) hands
//! none of its addresses to a checked call, so it is no live range: a title
//! address inside one is still a miss and still stops. Its range is kept
//! beside the table only to say so ([`named`], [`name_created`]): the report
//! of an address in a destroyed buffer whose GPU address the driver gave out
//! again adds `now_inside=host-<kind>` with the range, in place of naming
//! only the destroyed buffer. The book stays the one
//! owner; this is a report index over it, never read to make a product
//! decision, and absent from every build without the `diagnostics` feature,
//! the measuring build too: there the table was fed at every create and
//! destroy and looked up at every root, index and vertex buffer address, about
//! 0.5 ms a frame on the recording threads, inside every figure of the lists.
//!
//! Cost per checked address: one atomic load and a few compares when the
//! address is in a range this thread found lately ([`Recent`]), else a shared
//! lock and one ordered lookup. Reports are formatted only on a miss.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_BUFFER, ID3D12Resource};
use windows::core::Interface;

use crate::resource::HostResource;

/// The stop name: a GPU address outside every live booked resource.
pub const OUTSIDE_RESOURCE: &str = "gpu-va-outside-resource";

/// Destroyed ranges remembered for the report, newest last.
const FREED_KEPT: usize = 2048;
/// Misses that are logged without a stop, at most.
const LOGGED_MOST: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Live {
    end: u64,
    resource: usize,
    /// The CPU pointer of the range's first byte, 0 when it has none.
    mapped: usize,
    /// Booked hosts on this resource (buffers placed in one shared resource).
    holds: u32,
}

#[derive(Clone, Copy, Debug)]
struct Freed {
    start: u64,
    end: u64,
    resource: usize,
    at: Instant,
}

/// A host buffer outside the book that hands no address to a checked call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Named {
    end: u64,
    resource: usize,
    kind: &'static str,
}

/// Where an address lies relative to the booked resources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Inside the live range `[start, end)`.
    Live { start: u64, end: u64 },
    /// Inside a destroyed resource's range, destroyed `age_ms` ago.
    Freed { start: u64, end: u64, resource: usize, age_ms: u64 },
    /// In no range this table has seen.
    Unknown,
}

/// The live ranges by start address, the live resources by pointer, and the
/// last destroyed ranges.
#[derive(Debug, Default)]
pub(crate) struct Table {
    live: BTreeMap<u64, Live>,
    resources: BTreeMap<usize, u64>,
    freed: VecDeque<Freed>,
    /// The host buffers named for the report only, by start address and by
    /// pointer. Never a live range.
    named: BTreeMap<u64, Named>,
    named_resources: BTreeMap<usize, u64>,
}

impl Table {
    pub(crate) const fn new() -> Self {
        Self {
            live: BTreeMap::new(),
            resources: BTreeMap::new(),
            freed: VecDeque::new(),
            named: BTreeMap::new(),
            named_resources: BTreeMap::new(),
        }
    }

    /// The host buffer `resource` of `kind` holds `[start, start + len)`. A
    /// range or pointer named before is replaced (its owner dropped it
    /// without a word; the driver gave the address or the pointer out again).
    pub(crate) fn name(&mut self, resource: usize, start: u64, len: u64, kind: &'static str) {
        self.unname(resource);
        if let Some(old) = self.named.insert(start, Named { end: start.saturating_add(len), resource, kind }) {
            self.named_resources.remove(&old.resource);
        }
        self.named_resources.insert(resource, start);
    }

    /// The owner of the named buffer at pointer `resource` drops it.
    pub(crate) fn unname(&mut self, resource: usize) {
        if let Some(start) = self.named_resources.remove(&resource) {
            self.named.remove(&start);
        }
    }

    /// The named host buffer that holds `address`, as `(start, end, kind)`.
    pub(crate) fn named_at(&self, address: u64) -> Option<(u64, u64, &'static str)> {
        let (start, named) = self.named.range(..=address).next_back()?;
        (address < named.end).then_some((*start, named.end, named.kind))
    }

    /// A booked host holds `resource`, whose range is `[start, start + len)`
    /// and whose bytes the CPU reads at `mapped` (0: no CPU pointer).
    pub(crate) fn add(&mut self, resource: usize, start: u64, len: u64, mapped: usize) {
        if let Some(known) = self.resources.get(&resource)
            && let Some(live) = self.live.get_mut(known)
        {
            live.holds += 1;
            return;
        }
        self.resources.insert(resource, start);
        self.live.insert(start, Live { end: start.saturating_add(len), resource, mapped, holds: 1 });
    }

    /// A booked host on `resource` is destroyed; answers whether its range
    /// left the table (the last host on it).
    pub(crate) fn remove(&mut self, resource: usize) -> bool {
        let Some(start) = self.resources.get(&resource).copied() else {
            return false;
        };
        let Some(live) = self.live.get_mut(&start) else {
            self.resources.remove(&resource);
            return false;
        };
        live.holds -= 1;
        if live.holds != 0 {
            return false;
        }
        let end = live.end;
        self.live.remove(&start);
        self.resources.remove(&resource);
        if self.freed.len() == FREED_KEPT {
            self.freed.pop_front();
        }
        self.freed.push_back(Freed { start, end, resource, at: Instant::now() });
        true
    }

    fn live_range(&self, address: u64) -> Option<(u64, u64)> {
        let (start, live) = self.live.range(..=address).next_back()?;
        (address < live.end).then_some((*start, live.end))
    }

    /// The CPU pointer of `[address, address + len)` when a live range with a
    /// CPU pointer holds all of it.
    pub(crate) fn readable(&self, address: u64, len: u64) -> Option<usize> {
        let (start, live) = self.live.range(..=address).next_back()?;
        let inside = live.mapped != 0 && address.checked_add(len).is_some_and(|end| end <= live.end);
        inside.then(|| live.mapped + (address - start) as usize)
    }

    /// Where `address` lies; a live range wins over a destroyed one at the
    /// same address (the address was given out again).
    pub(crate) fn place(&self, address: u64) -> Place {
        if let Some((start, end)) = self.live_range(address) {
            return Place::Live { start, end };
        }
        match self.freed.iter().rev().find(|f| f.start <= address && address < f.end) {
            Some(f) => Place::Freed {
                start: f.start,
                end: f.end,
                resource: f.resource,
                age_ms: u64::try_from(f.at.elapsed().as_millis()).unwrap_or(u64::MAX),
            },
            None => Place::Unknown,
        }
    }

    /// Whether a booked host holds the resource at pointer `resource`.
    pub(crate) fn holds(&self, resource: usize) -> bool {
        self.resources.contains_key(&resource)
    }

    /// The destroyed resource last seen at pointer `resource`, as
    /// `(start, end, age_ms)`.
    pub(crate) fn freed_resource(&self, resource: usize) -> Option<(u64, u64, u64)> {
        let f = self.freed.iter().rev().find(|f| f.resource == resource)?;
        Some((f.start, f.end, u64::try_from(f.at.elapsed().as_millis()).unwrap_or(u64::MAX)))
    }
}

static TABLE: RwLock<Table> = RwLock::new(Table::new());
/// Raised when a range leaves the table, for each 4 MiB of address space it
/// touched (folded on [`REGIONS`] counts): a range a thread remembers is
/// trusted for an address only while nothing left that address's region.
static REMOVALS: [AtomicU64; REGIONS] = [const { AtomicU64::new(1) }; REGIONS];
const REGIONS: usize = 256;
const REGION_SHIFT: u32 = 22;
static LOGGED: AtomicU32 = AtomicU32::new(0);

thread_local! {
    /// The live ranges this thread found lately, by address.
    static LATELY: [Cell<Recent>; RECENT] = const { [const { Cell::new(Recent { start: 0, end: 0, region: 0, seen: 0 }) }; RECENT] };
}

/// Ranges a thread remembers.
const RECENT: usize = 64;

/// A live range, for the addresses of one region, and that region's removal
/// count it was read under.
#[derive(Clone, Copy)]
struct Recent {
    start: u64,
    end: u64,
    region: usize,
    seen: u64,
}

const fn region(address: u64) -> usize {
    (address >> REGION_SHIFT) as usize % REGIONS
}

/// `[start, end)` left the table.
fn note_removed(start: u64, end: u64) {
    let (first, last) = (start >> REGION_SHIFT, end.saturating_sub(1).max(start) >> REGION_SHIFT);
    for at in (first..=last).take(REGIONS) {
        REMOVALS[at as usize % REGIONS].fetch_add(1, Ordering::AcqRel);
    }
}

fn buffer_range(resource: &ID3D12Resource) -> Option<(u64, u64)> {
    // SAFETY: a live resource; both calls read its immutable description.
    let (desc, start) = unsafe { (resource.GetDesc(), resource.GetGPUVirtualAddress()) };
    (desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER && start != 0).then_some((start, desc.Width))
}

/// Every buffer-dimension resource of `host`, with the CPU pointer of its
/// first byte (0: none known).
fn each_resource(host: &HostResource, mut f: impl FnMut(&ID3D12Resource, usize)) {
    match host {
        HostResource::Buffer(buffer) => {
            if buffer.allocation().is_some() {
                f(buffer.resource(), buffer.published_mapped());
            }
        }
        // By address: many structures share one block's buffer.
        HostResource::Acceleration(_) => {}
        HostResource::Arena(arena) => {
            f(&arena.resource, 0);
            arena.offset_views.iter().for_each(|view| f(view, 0));
        }
        HostResource::Texture(_) | HostResource::Cpu(_) => {}
    }
}

/// A structure's key in the table: its address, marked odd so that it is no
/// object's pointer.
fn structure_key(structure: &crate::acceleration::Acceleration) -> usize {
    structure.gpu_va() as usize | 1
}

/// `Backend::create` made `host`: its buffer ranges become live.
pub(crate) fn host_created(host: &HostResource) {
    each_resource(host, |resource, mapped| {
        if let Some((start, len)) = buffer_range(resource) {
            let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
            table.add(resource.as_raw() as usize, start, len, mapped);
        }
    });
    // A built structure's own scratch and inputs: host-made, never handed out.
    if let HostResource::Acceleration(structure) = host {
        TABLE.write().unwrap_or_else(PoisonError::into_inner).add(structure_key(structure), structure.gpu_va(), structure.size(), 0);
        if let Some(scratch) = structure.scratch_resource() {
            name_created(scratch, "acceleration-scratch");
        }
        if let Some(inputs) = structure.upload_resource() {
            name_created(inputs, "acceleration-inputs");
        }
    }
}

/// `Backend::destroy` is about to drop `host`: its ranges leave the table.
pub(crate) fn host_destroyed(host: &HostResource) {
    if let HostResource::Acceleration(structure) = host {
        structure.scratch_resource().into_iter().chain(structure.upload_resource()).for_each(name_destroyed);
        let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
        if table.remove(structure_key(structure)) {
            table.freed.back().into_iter().for_each(|f| note_removed(f.start, f.end));
        }
    }
    each_resource(host, |resource, _| {
        let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
        if table.remove(resource.as_raw() as usize) {
            table.freed.back().into_iter().for_each(|f| note_removed(f.start, f.end));
        }
    });
}

/// A host-made buffer outside the book is live: `resource` is a block the host
/// itself hands addresses out of (the per-allocator data, decode-output and
/// build-scratch blocks of `console::allocator_data`), whose addresses reach
/// the same checks as the title's. Without its range a block that the driver
/// places at the GPU address of a booked buffer destroyed earlier is reported
/// as that destroyed buffer.
pub(crate) fn block_created(resource: &ID3D12Resource, mapped: usize) {
    if let Some((start, len)) = buffer_range(resource) {
        let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
        table.add(resource.as_raw() as usize, start, len, mapped);
    }
}

/// The owner of a [`block_created`] block is about to drop it.
pub(crate) fn block_destroyed(resource: &ID3D12Resource) {
    let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
    if table.remove(resource.as_raw() as usize) {
        table.freed.back().into_iter().for_each(|f| note_removed(f.start, f.end));
    }
}

/// A host buffer outside the book whose addresses reach no checked call is
/// made: its range is named for the report (`now_inside=host-<kind>`), never
/// accepted as live. `kind` is a stable name of its owner.
pub(crate) fn name_created(resource: &ID3D12Resource, kind: &'static str) {
    if let Some((start, len)) = buffer_range(resource) {
        let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
        table.name(resource.as_raw() as usize, start, len, kind);
    }
}

/// The owner of a [`name_created`] buffer is about to drop it. A pointer
/// the table does not name (a texture, a booked buffer never named) is
/// nothing to do.
pub(crate) fn name_destroyed(resource: &ID3D12Resource) {
    TABLE.write().unwrap_or_else(PoisonError::into_inner).unname(resource.as_raw() as usize);
}

/// The name of a host buffer for as long as its owner lives: made beside the
/// resource, dropped with it (a field of the owner).
pub(crate) struct NamedRange(usize);

impl Drop for NamedRange {
    fn drop(&mut self) {
        TABLE.write().unwrap_or_else(PoisonError::into_inner).unname(self.0);
    }
}

/// [`name_created`] for an owner without a drop of its own.
pub(crate) fn named(resource: &ID3D12Resource, kind: &'static str) -> NamedRange {
    name_created(resource, kind);
    NamedRange(resource.as_raw() as usize)
}

/// Whether `address` lies in a live booked resource. Null is not checked
/// here: the slots give it their own meaning (an unbind, a named refusal).
#[inline]
pub(crate) fn is_live(address: u64) -> bool {
    let region = region(address);
    let seen = REMOVALS[region].load(Ordering::Acquire);
    LATELY.with(|lately| {
        let slot = &lately[(address >> 16) as usize % RECENT];
        let last = slot.get();
        if last.seen == seen && last.region == region && address.wrapping_sub(last.start) < last.end - last.start {
            return true;
        }
        match TABLE.read().unwrap_or_else(PoisonError::into_inner).live_range(address) {
            Some((start, end)) => {
                slot.set(Recent { start, end, region, seen });
                true
            }
            None => false,
        }
    })
}

/// `address` read as memory of this process: `Some((allocation base, private))`
/// when it is committed. The GPU and CPU address spaces are separate, so a
/// hit is strong evidence, not proof, of a CPU pointer.
fn cpu_memory(address: u64) -> Option<(u64, bool)> {
    use windows::Win32::System::Memory::{MEM_COMMIT, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, VirtualQuery};
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: a query of this process's address space into a local.
    let got = unsafe { VirtualQuery(Some(address as usize as *const _), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    (got != 0 && info.State == MEM_COMMIT).then(|| (info.AllocationBase as u64, info.Type == MEM_PRIVATE))
}

/// The report of an address outside every live range, and whether it is one
/// of the two proven fault shapes (a destroyed resource, private process
/// memory).
fn describe(address: u64) -> (String, bool) {
    let (place, named) = {
        let table = TABLE.read().unwrap_or_else(PoisonError::into_inner);
        (table.place(address), table.named_at(address))
    };
    let (mut text, proven) = describe_place(address, place);
    if let (Some((start, end, kind)), false) = (named, matches!(place, Place::Live { .. })) {
        text.push_str(&now_inside(start, end, kind));
    }
    (text, proven)
}

/// The report's words for an address that now lies in a named host buffer.
pub(crate) fn now_inside(start: u64, end: u64, kind: &str) -> String {
    format!(" now_inside=host-{kind} range={start:#x}..{end:#x} (a host buffer outside the book holds this address now; it hands none to the title)")
}

fn describe_place(address: u64, place: Place) -> (String, bool) {
    match place {
        Place::Live { start, end } => (format!("live range={start:#x}..{end:#x}"), false),
        Place::Freed { start, end, resource, age_ms } => (
            format!(
                "place=destroyed-resource range={start:#x}..{end:#x} offset={:#x} resource={resource:#x} destroyed_ms_ago={age_ms}",
                address - start
            ),
            true,
        ),
        Place::Unknown => match cpu_memory(address) {
            Some((base, private)) => (
                format!(
                    "place=process-memory allocation_base={base:#x} offset={:#x} private={private} (a CPU pointer used as a GPU address)",
                    address.wrapping_sub(base)
                ),
                // Private memory is a heap or a title allocation; an image
                // or a file mapping at the same number is left as unproven.
                private,
            ),
            None => ("place=unknown (no booked resource, live or destroyed; not process memory)".to_owned(), false),
        },
    }
}

/// `address` is outside every live booked resource. `user` names the call
/// that carries it. Answers the stop's detail; `None` when the miss is only
/// logged: `always` is false and the address is neither in a destroyed
/// resource nor process memory (a caller that may pass host-made addresses
/// the book does not hold).
#[cold]
#[inline(never)]
pub(crate) fn outside(address: u64, user: &str, always: bool) -> Option<String> {
    let (place, proven) = describe(address);
    let frames = enginehook_seam::stack::title_chain_here(12);
    let detail = format!("{OUTSIDE_RESOURCE} address={address:#x} user={user} {place} title_frames={frames}");
    if always || proven {
        tracing::error!("{detail}");
        return Some(detail);
    }
    if LOGGED.fetch_add(1, Ordering::Relaxed) < LOGGED_MOST {
        tracing::error!("{detail} (logged, not stopped)");
    }
    None
}

/// Whether a booked host holds the native resource at `resource` (the
/// argument and count buffers of `ExecuteIndirect`).
#[inline]
pub(crate) fn holds_resource(resource: usize) -> bool {
    TABLE.read().unwrap_or_else(PoisonError::into_inner).holds(resource)
}

/// The native resource at `resource` is no live booked buffer. Answers the
/// stop's detail when it is a destroyed one; another pointer (a resource the
/// book holds no buffer range for) is logged.
#[cold]
#[inline(never)]
pub(crate) fn outside_resource(resource: usize, user: &str) -> Option<String> {
    let freed = TABLE.read().unwrap_or_else(PoisonError::into_inner).freed_resource(resource);
    let frames = enginehook_seam::stack::title_chain_here(12);
    match freed {
        Some((start, end, age_ms)) => {
            let detail = format!(
                "{OUTSIDE_RESOURCE} resource={resource:#x} user={user} place=destroyed-resource range={start:#x}..{end:#x} destroyed_ms_ago={age_ms} title_frames={frames}"
            );
            tracing::error!("{detail}");
            Some(detail)
        }
        None => {
            if LOGGED.fetch_add(1, Ordering::Relaxed) < LOGGED_MOST {
                tracing::error!(
                    "{OUTSIDE_RESOURCE} resource={resource:#x} user={user} place=unknown title_frames={frames} (logged, not stopped)"
                );
            }
            None
        }
    }
}

/// Bytes of one `D3D12_RAYTRACING_INSTANCE_DESC` and the offset of its
/// `AccelerationStructure` address.
const INSTANCE_BYTES: u64 = 64;
const INSTANCE_BLAS_AT: usize = 56;

/// The first instance of `bytes` (whole descriptors) whose bottom-level
/// address is neither null nor accepted by `live`, as `(index, address)`.
pub(crate) fn first_dead_instance(bytes: &[u8], live: impl Fn(u64) -> bool) -> Option<(usize, u64)> {
    bytes.chunks_exact(INSTANCE_BYTES as usize).enumerate().find_map(|(index, desc)| {
        let address = u64::from_le_bytes(desc[INSTANCE_BLAS_AT..INSTANCE_BLAS_AT + 8].try_into().ok()?);
        (address != 0 && !live(address)).then_some((index, address))
    })
}

/// A top-level build reads `count` instance descriptors at `descs`: the GPU
/// follows each one's bottom-level address, which the title's CPU wrote into
/// the buffer, so no record call ever carries it. Read here through the
/// buffer's CPU pointer. Answers the stop's detail for the first address in
/// no live booked resource; a buffer with no CPU pointer is logged once.
pub(crate) fn dead_instance(descs: u64, count: u32) -> Option<String> {
    let len = u64::from(count) * INSTANCE_BYTES;
    let at = TABLE.read().unwrap_or_else(PoisonError::into_inner).readable(descs, len);
    let Some(at) = at else {
        enginehook_telemetry::once! {
            tracing::error!(descs, count, "{OUTSIDE_RESOURCE}: the instance buffer has no CPU pointer; its addresses are not checked");
        }
        return None;
    };
    // SAFETY: `[descs, descs + len)` lies in a live booked buffer whose
    // mapping starts at its first byte and lives as long as the buffer; the
    // title wrote the descriptors before this build call.
    let bytes = unsafe { std::slice::from_raw_parts(at as *const u8, len as usize) };
    let (index, address) = first_dead_instance(bytes, is_live)?;
    outside(address, &format!("top-level-instance index={index} of={count} descs={descs:#x}"), true)
}

#[cfg(test)]
#[path = "tests/va_check.rs"]
mod tests;
