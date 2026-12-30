//! The one-dimensional mesh record.
//!
//! The title's dispatch-mesh signature (device slot `0x148`, the fifth
//! create-device signature, `{Type = 10}`, stride 12) reads one group count:
//! the console mesh dispatch is one-dimensional, and the terrain
//! tessellation's own compute pass writes its records as `(n, 0, 0)`. The
//! host's `D3D12_DISPATCH_MESH_ARGUMENTS` multiplies three counts, so the same
//! words dispatch nothing there.
//!
//! The arguments are GPU-written, so the CPU never sees them. Each `ExecuteIndirect`
//! on a mesh signature records, on the title's list and in the title's order:
//! one buffer barrier on the title's argument buffer (argument read to copy
//! read), a 4-byte copy of `x` and an 8-byte copy of the constant `(1, 1)`
//! into a 12-byte record of the list's allocator ([`ARGUMENT_BLOCK_BYTES`]
//! blocks), one barrier group returning the title's buffer to argument read
//! and making the record argument-readable, and the host `ExecuteIndirect`
//! on that record. No pipeline or root state is touched.
//!
//! [`ARGUMENT_BLOCK_BYTES`]: crate::console::allocator_data::ARGUMENT_BLOCK_BYTES

use crate::measure::gpu_events::own;
use std::cell::Cell;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandSignature, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7, ID3D12Resource,
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_COPY_SOURCE,
    D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_SYNC,
    D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_TYPE_BUFFER, D3D12_BUFFER_BARRIER,
    D3D12_INDIRECT_ARGUMENT_DESC, D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH,
};

use windows::core::Interface;

use crate::console::allocator::ConsoleAllocator;

/// The host record: `D3D12_DISPATCH_MESH_ARGUMENTS`, three `UINT`s.
pub const RECORD_BYTES: u64 = 12;
/// The record's alignment in its block (`ExecuteIndirect` needs 4).
pub const RECORD_ALIGN: u64 = 16;
/// The counts after the first: one group in each.
pub const TAIL: [u32; 2] = [1, 1];

/// The live mesh signatures. The title creates every command signature once,
/// at device create. None is created later, so a long session adds none and a
/// full table is a broken invariant (`indirect-mesh-signatures-full`).
const SIGNATURES: usize = 8;
static MESH: [AtomicUsize; SIGNATURES] = [const { AtomicUsize::new(0) }; SIGNATURES];

/// Whether a decoded signature's records are mesh records, or the named
/// refusal for a mesh argument this seam does not port: one argument only,
/// so the count is the record's first word.
pub fn mesh_signature(args: &[D3D12_INDIRECT_ARGUMENT_DESC], stride: u32) -> Result<bool, &'static str> {
    if !args.iter().any(|arg| arg.Type == D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH) {
        return Ok(false);
    }
    if args.len() != 1 {
        return Err("command-signature-mesh-shape");
    }
    if u64::from(stride) < RECORD_BYTES {
        return Err("command-signature-mesh-stride");
    }
    Ok(true)
}

/// Notes the signature created at `raw` (decided once, at device slot
/// `0x148`). A created signature answers its own kind: an entry left by a
/// released mesh signature at the same address is cleared.
pub fn note_signature(raw: usize, mesh: bool) -> Result<(), &'static str> {
    for slot in &MESH {
        if slot.load(Ordering::Acquire) == raw {
            if mesh {
                return Ok(());
            }
            slot.store(0, Ordering::Release);
        }
    }
    if !mesh {
        return Ok(());
    }
    for slot in &MESH {
        if slot.compare_exchange(0, raw, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return Ok(());
        }
    }
    Err("indirect-mesh-signatures-full")
}

/// Whether `raw` is a live mesh signature: eight loads, no lock.
#[inline]
pub fn is_mesh_signature(raw: usize) -> bool {
    raw != 0 && MESH.iter().any(|slot| slot.load(Ordering::Acquire) == raw)
}

/// Who stored the records an execute reads, decided at the engine call site
/// that issues it (`with_host_records`, `with_counted_records`), never from
/// the buffer's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Records {
    /// The console form `(x, y, z)` with `y`/`z` not counts: the host builds
    /// `(x, 1, 1)` per execute (the copy and its two barrier groups).
    Console,
    /// The producer stores `(x, 1, 1)` itself (a proven producer, see the
    /// contract's "Producers"): the host executes on the title's buffer, with
    /// the title's arguments; the title's own barrier is the only ordering.
    Host,
    /// A small ring record: `DispatchMesh(bound, 1, 1)` with the pipeline's
    /// limited variant, the record's address at root parameter `param`
    /// ([`super::mesh_limit`]).
    Limited { bound: u32, param: u32 },
    /// As [`Records::Host`], from a call site whose records are often empty
    /// (the shared pool the GPU culls): the record's own `x` is also the
    /// execute's count argument, so an empty record runs no command.
    Counted,
}

/// The call site a mesh execute runs in, set around the engine's own call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Site {
    /// No proven site.
    None,
    /// A producer proven to store `(x, 1, 1)` ([`with_host_records`]).
    Host,
    /// The same, from the shared pool, often empty ([`with_counted_records`]).
    Counted,
    /// The same, a batch-cull ring record of at most this many groups
    /// ([`with_ring_record`]).
    Ring(u32),
}

/// One mesh `ExecuteIndirect` as the host records it: where the title's
/// count is and who stored the record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshPlan {
    /// Byte offset of the record's first word in the title's buffer.
    pub x_offset: u64,
    pub records: Records,
}

impl MeshPlan {
    /// The byte offset of the count argument in the argument buffer, or
    /// `None` for an execute without one. D3D12 runs `min(1, x)` commands: a
    /// mesh signature holds one argument ([`mesh_signature`]), so the
    /// record's first word is `x`, 4-aligned ([`mesh_plan`]) and inside the
    /// buffer with the rest of the record ([`host_record_range`]).
    #[inline]
    pub fn count_offset(&self) -> Option<u64> {
        (self.records == Records::Counted).then_some(self.x_offset)
    }
}

thread_local! {
    /// Set while a proven call site runs the engine's own mesh execute, whose list
    /// slot `0x1E8` runs on the same thread inside that call.
    static SITE: Cell<Site> = const { Cell::new(Site::None) };
}

/// Runs `execute` (the engine's own mesh execute, called from a site whose
/// argument buffer's producer is proven to store `(x, 1, 1)`) with that
/// decision for the mesh `ExecuteIndirect` it issues. The decision is the
/// call site's (adapter seam `list/indirect-mesh`); it is cleared after.
pub fn with_host_records<R>(execute: impl FnOnce() -> R) -> R {
    at_site(Site::Host, execute)
}

/// [`with_host_records`] for a call site whose records are often empty: the
/// execute takes the record's `x` as its count ([`Records::Counted`]).
pub fn with_counted_records<R>(execute: impl FnOnce() -> R) -> R {
    at_site(Site::Counted, execute)
}

/// [`with_host_records`] for a batch-cull ring record, with the most groups
/// it can hold (instances x meshlets of the batch, which its call site
/// knows): the cull adds at most one to `x` per meshlet of each instance.
pub fn with_ring_record<R>(bound: u32, execute: impl FnOnce() -> R) -> R {
    at_site(Site::Ring(bound), execute)
}

fn at_site<R>(site: Site, execute: impl FnOnce() -> R) -> R {
    struct Reset(Site);
    impl Drop for Reset {
        fn drop(&mut self) {
            SITE.set(self.0);
        }
    }
    let _reset = Reset(SITE.replace(site));
    execute()
}

/// The group bound of the ring record the running call executes, or `None`
/// outside such a call.
#[inline]
pub(super) fn ring_bound() -> Option<u32> {
    match SITE.get() {
        Site::Ring(bound) => Some(bound),
        Site::None | Site::Host | Site::Counted => None,
    }
}

/// Whether the running execute comes from a proven call site.
#[inline]
pub fn host_records() -> bool {
    SITE.get() != Site::None
}

/// The running execute's call site decision; [`Records::Console`] for a call
/// from no proven site. A ring record starts as [`Records::Host`]; its limited
/// form is decided after the plan ([`super::quad_mask::limit`]).
#[inline]
pub fn site_records() -> Records {
    match SITE.get() {
        Site::None => Records::Console,
        Site::Host | Site::Ring(_) => Records::Host,
        Site::Counted => Records::Counted,
    }
}

/// The plan of one mesh `ExecuteIndirect`, or the named refusal. Both title
/// sites pass `max = 1` and no count buffer; `records` is the call site's
/// decision ([`site_records`]).
pub fn mesh_plan(max: u32, has_count: bool, offset: u64, records: Records) -> Result<MeshPlan, &'static str> {
    if max != 1 {
        return Err("indirect-mesh-max");
    }
    if has_count {
        return Err("indirect-mesh-count");
    }
    if offset % 4 != 0 {
        return Err("indirect-mesh-offset");
    }
    Ok(MeshPlan { x_offset: offset, records })
}

/// The named refusal for a host-record execute whose record does not lie
/// whole inside the title's buffer (`width` bytes).
pub fn host_record_range(offset: u64, width: u64) -> Result<(), &'static str> {
    match offset.checked_add(RECORD_BYTES) {
        Some(end) if end <= width => Ok(()),
        _ => Err("indirect-mesh-host-range"),
    }
}

fn buffer_barrier(
    resource: &ID3D12Resource,
    sync: [D3D12_BARRIER_SYNC; 2],
    access: [D3D12_BARRIER_ACCESS; 2],
) -> D3D12_BUFFER_BARRIER {
    D3D12_BUFFER_BARRIER {
        SyncBefore: sync[0],
        SyncAfter: sync[1],
        AccessBefore: access[0],
        AccessAfter: access[1],
        // SAFETY: a borrowed interface pointer; `ManuallyDrop` never releases it.
        pResource: ManuallyDrop::new(Some(unsafe { std::mem::transmute_copy::<ID3D12Resource, ID3D12Resource>(resource) })),
        Offset: 0,
        Size: u64::MAX,
    }
}

fn barrier(list7: &ID3D12GraphicsCommandList7, barriers: &[D3D12_BUFFER_BARRIER]) {
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: barriers.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: barriers.as_ptr() },
    };
    // SAFETY: an open list; borrowed resources live for the call.
    unsafe { list7.Barrier(std::slice::from_ref(&group)) };
    enginehook_telemetry::count_hot!(super::MESH_BARRIERS, barriers.len() as u64);
}

/// Records the host `ExecuteIndirect` of `plan`: on the title's buffer for
/// [`Records::Host`] and [`Records::Counted`], else after the record build.
/// `mark(0)` runs while the title's buffer is in copy-source access (the
/// full measuring tier's group-count sample); empty otherwise. A
/// host-record execute has no build: `mark` does not run. A
/// [`Records::Limited`] plan is a direct draw: its limited pipeline is bound
/// already ([`super::quad_mask::limit`]).
pub(super) fn record(
    native: &ID3D12GraphicsCommandList,
    list7: Option<&ID3D12GraphicsCommandList7>,
    allocator: Option<&ConsoleAllocator>,
    signature: &ID3D12CommandSignature,
    arguments: &ID3D12Resource,
    plan: MeshPlan,
    mark: impl Fn(usize),
) -> Result<(), &'static str> {
    if let Records::Limited { bound, param } = plan.records {
        let list6 = list7.ok_or("indirect-mesh-no-enhanced-barriers")?;
        let address = super::mesh_limit::ring_address(arguments.as_raw() as usize).ok_or(super::mesh_limit::RING_UNKNOWN)?;
        enginehook_telemetry::count_hot!(super::mesh_limit::LIMITED_DRAWS);
        enginehook_telemetry::count_hot!(super::mesh_limit::LIMITED_GROUPS, u64::from(bound));
        // SAFETY: an open direct list; `param` is the bound signature's root
        // SRV for the record; the title's barrier made the ring readable in
        // the mesh stage (`mesh_limit::widened`); the record lies inside the
        // ring (the title's own index, capped at its record count).
        unsafe {
            native.SetGraphicsRootShaderResourceView(param, address + plan.x_offset);
            list6.DispatchMesh(bound, 1, 1);
        }
        return Ok(());
    }
    if plan.records != Records::Console {
        // The arena buffer's width was read once at its registration (the
        // per-drawable executes run on it); any other buffer is asked.
        let width = crate::descriptor::arena::buffer_width(arguments.as_raw() as usize)
            // SAFETY: a live buffer; `GetDesc` reads its description.
            .unwrap_or_else(|| unsafe { arguments.GetDesc() }.Width);
        host_record_range(plan.x_offset, width)?;
        enginehook_telemetry::count_hot!(super::MESH_HOST_RECORDS);
        // SAFETY: an open list; the native signature and the title's buffer
        // live; the record lies inside it (checked above). The title's
        // `(signature, 1, args, offset, NULL, 0)`, or with the record's `x`
        // as the count: the same bytes, which the title's own barrier made
        // readable as indirect arguments.
        unsafe {
            match plan.count_offset() {
                Some(count) => native.ExecuteIndirect(signature, 1, arguments, plan.x_offset, arguments, count),
                None => native.ExecuteIndirect(signature, 1, arguments, plan.x_offset, None::<&ID3D12Resource>, 0),
            }
        };
        return Ok(());
    }
    let list7 = list7.ok_or("indirect-mesh-no-enhanced-barriers")?;
    let allocator = allocator.ok_or("indirect-mesh-no-data-allocator")?;
    let tail: [u8; 8] = {
        let mut bytes = [0u8; 8];
        bytes[..4].copy_from_slice(&TAIL[0].to_le_bytes());
        bytes[4..].copy_from_slice(&TAIL[1].to_le_bytes());
        bytes
    };
    let (source, out) = allocator.argument_record(&tail, RECORD_BYTES, RECORD_ALIGN)?;
    let event = own::scope(native, &own::MESH_ARGUMENTS);
    // The title's own barrier made the producer's writes visible to argument
    // reads (`EXECUTE_INDIRECT`); chained from it, the copy reads them.
    barrier(
        list7,
        &[buffer_barrier(
            arguments,
            [D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_SYNC_COPY],
            [D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_ACCESS_COPY_SOURCE],
        )],
    );
    mark(0);
    // SAFETY: an open list; live buffers; the ranges lie inside them (the
    // record was reserved with `RECORD_BYTES`, the tail placed with 8 bytes).
    unsafe {
        native.CopyBufferRegion(&out.resource, out.offset, arguments, plan.x_offset, 4);
        native.CopyBufferRegion(&out.resource, out.offset + 4, &source.resource, source.offset, 8);
    }
    barrier(
        list7,
        &[
            buffer_barrier(
                arguments,
                [D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_EXECUTE_INDIRECT],
                [D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT],
            ),
            buffer_barrier(
                &out.resource,
                [D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_EXECUTE_INDIRECT],
                [D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT],
            ),
        ],
    );
    drop(event);
    // SAFETY: an open list; the native signature and the record live.
    unsafe { native.ExecuteIndirect(signature, 1, &out.resource, out.offset, None::<&ID3D12Resource>, 0) };
    Ok(())
}

#[cfg(test)]
#[path = "tests_indirect_mesh.rs"]
mod tests;
#[cfg(test)]
#[path = "tests_indirect_mesh_count.rs"]
mod tests_count;
