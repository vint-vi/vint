//! Seam `rt/static-index-decode`: the meshlet-packed indices of an
//! updatable bottom-level structure are decoded once, at its full build, and
//! every refit of that structure reads them.
//!
//! - **Result**: a refit records no index decode (`xdxr/decoded-indices`
//!   counts full builds only; `xdxr/static-indices-reused` counts the refit
//!   geometries that read a kept buffer).
//! - **Decision**: the title's update decision in the batched build
//!   (`Flags |= PERFORM_UPDATE` for a record whose update byte is set). A
//!   refit keeps the tree of the structure's last full build and only moves
//!   its bounds; the DXR update rules require the same geometry count, index
//!   format, index count and index values as that build. So the indices a
//!   refit reads are, by the title's own decision, the ones decoded at the
//!   full build: the packed bytes are not read again.
//! - **Object**: one GPU-only `R16_UINT` buffer per updatable structure,
//!   every packed geometry's indices at a 256-aligned offset.
//! - **Allocation**: one `Plan::Buffer` (`GpuOnly`, UAV) in the one
//!   `ResourceBook`, keyed here by the destination's GPU address.
//! - **Completion**: the decode dispatch and its `UAV -> NON_PIXEL_SHADER_
//!   RESOURCE` transition on the title's list, before the full build that
//!   first reads it (`acceleration::decode`). Every refit of the structure
//!   follows that build in the title's own order (it reads the structure).
//! - **Retirement**: the next writer of a structure at the same address (a
//!   full build, a compaction copy, a rehydrate, the node's free) or a full
//!   build whose range covers the address (the old structure's memory was
//!   reused); released behind every engine queue's issued value.
//! - **Failure**: `xdxr-refit-indices-missing`, `xdxr-refit-indices-mismatch`,
//!   `xdxr-refit-not-in-place` and the book's own refusals.

use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex, PoisonError};

use enginehook_contract::accel::AccelGeometry;
use enginehook_contract::plan::{BufferFlags, BufferPlan, Plan, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Backend, Key, QueueUse, ResourceBook};
use enginehook_d3d12::acceleration::decode::index_output_bytes;
use enginehook_telemetry::count;

enginehook_telemetry::counters! {
    // A kept index buffer made at a full build (units: bytes), the refit
    // geometries that read one, and the buffers retired.
    pub MADE = "xdxr/static-indices-made";
    pub REUSED = "xdxr/static-indices-reused";
    pub RETIRED = "xdxr/static-indices-retired";
}

/// A refit (packed indices) of a structure no full build kept indices for.
pub const MISSING: Refusal = Refusal::new("xdxr-refit-indices-missing");
/// A refit whose geometries differ from its full build's (count, packed
/// geometry, triangle count or winding).
pub const MISMATCH: Refusal = Refusal::new("xdxr-refit-indices-mismatch");
/// A refit whose source is not its destination.
pub const NOT_IN_PLACE: Refusal = Refusal::new("xdxr-refit-not-in-place");

/// The alignment of each geometry's indices in a kept buffer.
const ALIGN: u64 = 256;

/// One packed geometry's decoded indices in a kept buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    at: u64,
    triangles: u32,
    flip: bool,
}

/// A kept buffer: its host object, the per-geometry slots of the full build
/// (`None` for a geometry without packed indices) and how many structure
/// addresses name it (a compaction copy shares it).
struct Child {
    resource: usize,
    slots: Vec<Option<Slot>>,
    holders: u32,
}

#[derive(Default)]
struct Inner {
    dests: BTreeMap<u64, Key>,
    children: HashMap<Key, Child>,
}

/// Where the decode writes one geometry's indices for its structure's life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeptIndices {
    /// The geometry's index in the batch's geometry array.
    pub geometry: usize,
    /// The kept buffer's host object (`ID3D12Resource*`).
    pub resource: usize,
    /// The GPU address of the geometry's indices.
    pub at: u64,
}

/// The kept index buffers of the process's structures.
#[derive(Default)]
pub struct Children(Mutex<Inner>);

/// The process's kept buffers (keys of the device owner's book).
pub(crate) static CHILDREN: LazyLock<Children> = LazyLock::new(Children::default);

/// The triangles and winding of a geometry with packed indices.
fn packed(geometry: &AccelGeometry) -> Option<(u32, bool)> {
    let AccelGeometry::Triangles(t) = geometry else { return None };
    let packed = t.decode.indices?;
    Some((t.index.map_or(0, |index| index.count / 3), packed.flip))
}

impl Children {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The live kept buffers (tests, reports).
    pub fn len(&self) -> usize {
        self.lock().children.len()
    }

    /// A full build into `dest` of `geometries` (the batch's array from
    /// `first`) was decided: every kept buffer named at an address in
    /// `[dest, dest + extent)` retires (its structure's memory now holds the
    /// new one), and, when the build allows updates and has packed indices,
    /// one buffer is booked for them and their targets pushed to `out`.
    pub fn built<B: Backend>(
        &self,
        book: &ResourceBook<B>,
        dest: u64,
        extent: u64,
        allow_update: bool,
        geometries: &[AccelGeometry],
        first: usize,
        out: &mut Vec<KeptIndices>,
    ) -> Result<(), Refusal> {
        let mut inner = self.lock();
        let end = dest.saturating_add(extent.max(1));
        let covered: Vec<u64> = inner.dests.range(dest..end).map(|(at, _)| *at).collect();
        let mut outcome = Ok(());
        for at in covered {
            outcome = outcome.and(inner.retire(book, at));
        }
        outcome?;
        if !allow_update || !geometries.iter().any(|g| packed(g).is_some()) {
            return Ok(());
        }
        let mut size = 0;
        let mut slots = Vec::with_capacity(geometries.len());
        for geometry in geometries {
            slots.push(packed(geometry).map(|(triangles, flip)| {
                let slot = Slot { at: size, triangles, flip };
                size += index_output_bytes(triangles).next_multiple_of(ALIGN);
                slot
            }));
        }
        let plan = Plan::Buffer(BufferPlan {
            size,
            stride: 0,
            flags: BufferFlags { unordered_access: true, deny_shader_resource: false },
            purpose: Purpose::GpuOnly,
        });
        let (key, published) = book.create(plan)?;
        for slot in slots.iter_mut().flatten() {
            slot.at += published.gpu_va;
        }
        for (i, slot) in slots.iter().enumerate() {
            if let Some(slot) = slot {
                out.push(KeptIndices { geometry: first + i, resource: published.resource, at: slot.at });
            }
        }
        inner.children.insert(key, Child { resource: published.resource, slots, holders: 1 });
        inner.dests.insert(dest, key);
        count!(MADE, size);
        Ok(())
    }

    /// A refit `source -> dest` of `geometries`: each packed geometry reads
    /// the indices its structure's full build kept, and decodes nothing.
    /// Answers how many geometries were pointed at kept indices.
    pub fn refit(&self, source: u64, dest: u64, geometries: &mut [AccelGeometry]) -> Result<u32, Refusal> {
        if !geometries.iter().any(|g| packed(g).is_some()) {
            return Ok(0);
        }
        if source != dest {
            return Err(NOT_IN_PLACE);
        }
        let inner = self.lock();
        let key = inner.dests.get(&dest).ok_or(MISSING)?;
        let child = inner.children.get(key).ok_or(MISSING)?;
        if child.slots.len() != geometries.len() {
            return Err(MISMATCH);
        }
        for (geometry, slot) in geometries.iter().zip(&child.slots) {
            let same = match (packed(geometry), slot) {
                (None, None) => true,
                (Some((triangles, flip)), Some(slot)) => slot.triangles == triangles && slot.flip == flip,
                _ => false,
            };
            if !same {
                return Err(MISMATCH);
            }
        }
        let mut reused = 0;
        for (geometry, slot) in geometries.iter_mut().zip(&child.slots) {
            if let (AccelGeometry::Triangles(t), Some(slot)) = (geometry, slot) {
                if let Some(index) = t.index.as_mut() {
                    index.buffer = slot.at;
                }
                t.decode.indices = None;
                reused += 1;
            }
        }
        count!(REUSED, u64::from(reused));
        Ok(reused)
    }

    /// A compaction copy `dest <- source`: `dest`'s old buffer retires and
    /// `dest` names `source`'s, if it has one.
    pub fn copied<B: Backend>(&self, book: &ResourceBook<B>, dest: u64, source: u64) -> Result<(), Refusal> {
        let mut guard = self.lock();
        let inner = &mut *guard;
        inner.retire(book, dest)?;
        if let Some(key) = inner.dests.get(&source).copied() {
            if let Some(child) = inner.children.get_mut(&key) {
                child.holders += 1;
                inner.dests.insert(dest, key);
            }
        }
        Ok(())
    }

    /// The structure at `dest` is gone or rewritten by a writer that keeps no
    /// indices (a rehydrate, the node's free).
    pub fn gone<B: Backend>(&self, book: &ResourceBook<B>, dest: u64) -> Result<(), Refusal> {
        self.lock().retire(book, dest)
    }

    /// The host object of the buffer named at `dest` (tests).
    pub fn resource_at(&self, dest: u64) -> Option<usize> {
        let inner = self.lock();
        inner.dests.get(&dest).and_then(|key| inner.children.get(key)).map(|child| child.resource)
    }
}

impl Inner {
    /// `dest` no longer names its buffer; the last name gone, the buffer
    /// retires behind every engine queue's issued value.
    fn retire<B: Backend>(&mut self, book: &ResourceBook<B>, dest: u64) -> Result<(), Refusal> {
        let Some(key) = self.dests.remove(&dest) else { return Ok(()) };
        let Some(child) = self.children.get_mut(&key) else { return Ok(()) };
        child.holders -= 1;
        if child.holders == 0 {
            self.children.remove(&key);
            count!(RETIRED);
            book.release(key, QueueUse::NONE)?;
        }
        Ok(())
    }
}

/// [`Children::gone`] over the device owner's book, for the process's kept
/// buffers.
pub(crate) fn gone(dest: u64) -> Result<(), Refusal> {
    let Some(owner) = crate::device::owner() else { return Ok(()) };
    CHILDREN.gone(owner.book(), dest)
}

/// [`Children::copied`] over the device owner's book.
pub(crate) fn copied(dest: u64, source: u64) -> Result<(), Refusal> {
    let Some(owner) = crate::device::owner() else { return Ok(()) };
    CHILDREN.copied(owner.book(), dest, source)
}

#[cfg(test)]
#[path = "static_indices_tests.rs"]
mod tests;
