//! Measuring build, trial `rt-buffer-readers` held on for the whole run: the
//! GPU addresses behind every buffer SRV a title slot holds, so that a draw's
//! descriptors can be asked which buffer they name
//! (`measure/buffer_readers.rs`). Noted beside the writes and copies of the
//! views; a slot that holds anything else is known to hold no buffer SRV.
//! With the trial off nothing is noted and every place costs one test.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SRV_DIMENSION_BUFFER, ID3D12Resource};

use super::heaps;
use super::identity::{self, IdentityHeap};
use super::resolve::{self, Target};
use super::shape;

/// First and past-the-last GPU address of a view.
pub type Span = (u64, u64);

/// Most descriptors of one of the title's tables (`fill.rs`).
const TABLE: u32 = 1024;
const SHARDS: usize = 64;

/// The identity heap's slots: the view and the table it was filled for.
struct Slot {
    from: AtomicU64,
    to: AtomicU64,
    table: AtomicU32,
}

/// The slots of the title's plain heaps, by CPU address.
static PLAIN: [Mutex<Option<HashMap<usize, Span>>>; SHARDS] = [const { Mutex::new(None) }; SHARDS];
static SLOTS: OnceLock<Vec<Slot>> = OnceLock::new();

pub fn on() -> bool {
    enginehook_telemetry::ab_on!("rt-buffer-readers", false)
}

fn slot(index: u32) -> Option<&'static Slot> {
    let count = identity::get()?.plan().range().1;
    let slots = SLOTS.get_or_init(|| (0..count).map(|_| Slot { from: AtomicU64::new(0), to: AtomicU64::new(0), table: AtomicU32::new(u32::MAX) }).collect());
    slots.get(index as usize)
}

fn plain(at: usize) -> MutexGuard<'static, Option<HashMap<usize, Span>>> {
    PLAIN[at / 32 % SHARDS].lock().unwrap_or_else(PoisonError::into_inner)
}

fn put(at: Target, address: usize, span: Option<Span>) {
    match (at, span) {
        (Target::Placed(index), _) => put_slot(index, u32::MAX, span),
        (Target::Native(_), Some(span)) => {
            plain(address).get_or_insert_with(HashMap::new).insert(address, span);
        }
        (Target::Native(_), None) => {
            if let Some(slots) = plain(address).as_mut() {
                slots.remove(&address);
            }
        }
    }
}

fn put_slot(index: u32, table: u32, span: Option<Span>) {
    let Some(slot) = slot(index) else { return };
    let (from, to) = span.unwrap_or_default();
    slot.from.store(from, Relaxed);
    slot.to.store(to, Relaxed);
    slot.table.store(table, Relaxed);
}

fn classify(address: usize) -> Option<Target> {
    resolve::classify(identity::get().map(|heap| heap.plan()), heaps::Registry, address, 1).ok()
}

/// The view at engine address `dst` was written over by something that is no
/// buffer SRV, or by one a [`srv`] right after this names.
#[inline]
pub(super) fn written(dst: usize) {
    if on() && let Some(at) = classify(dst) {
        put(at, dst, None);
    }
}

/// The SRV `desc` (as the driver got it) of `resource` was written at `dst`.
#[inline]
pub(super) fn srv(dst: usize, resource: Option<&ID3D12Resource>, desc: &D3D12_SHADER_RESOURCE_VIEW_DESC) {
    if on() && desc.ViewDimension == D3D12_SRV_DIMENSION_BUFFER && let (Some(resource), Some(at)) = (resource, classify(dst)) {
        // SAFETY: a live buffer; the dimension names the buffer arm.
        let (base, view) = unsafe { (resource.GetGPUVirtualAddress(), desc.Anonymous.Buffer) };
        put(at, dst, span(base, desc.Format.0, view.StructureByteStride, view.FirstElement, view.NumElements));
    }
}

/// The addresses of `count` elements from `first`, of `stride` bytes or, with
/// none, of the format's.
fn span(base: u64, format: i32, stride: u32, first: u64, count: u32) -> Option<Span> {
    // A raw view's format is a typeless one of four bytes.
    let element = if stride != 0 { u64::from(stride) } else { shape::element_bytes(format).unwrap_or(4) };
    let from = base + first * element;
    (count != 0).then_some((from, from + u64::from(count) * element))
}

fn view_at(address: usize) -> Option<Span> {
    match classify(address)? {
        Target::Placed(index) => view(index),
        Target::Native(_) => plain(address).as_ref()?.get(&address).copied(),
    }
}

/// `count` views were copied between engine addresses.
#[inline]
pub(super) fn copied(src: usize, dst: usize, count: u32) {
    if on() {
        for at in (0..count as usize).map(|k| k * 32) {
            if let Some(to) = classify(dst + at) {
                put(to, dst + at, view_at(src + at));
            }
        }
    }
}

/// One table's fill: the slots written and the native handle each came from;
/// `shared` for a table every list may bind.
#[inline]
pub(super) fn filled(heap: &IdentityHeap, table: u32, words: &[(u32, u32)], sources: &[D3D12_CPU_DESCRIPTOR_HANDLE], shared: bool) {
    if !on() {
        return;
    }
    let (staging, count) = (heap.staging_cpu(0).ptr, heap.plan().range().1 as usize);
    for (&(index, _), source) in words.iter().zip(sources) {
        let from = source.ptr.wrapping_sub(staging) / 32;
        let span = if from < count { view(from as u32) } else { plain(source.ptr).as_ref().and_then(|slots| slots.get(&source.ptr).copied()) };
        put_slot(index, table, span);
        if let Some(span) = span {
            crate::measure::buffer_readers::stands(shared, index - table, span);
        }
    }
}

/// The buffer SRV in slot `index` of the identity heap.
pub fn view(index: u32) -> Option<Span> {
    let slot = slot(index)?;
    let span = (slot.from.load(Relaxed), slot.to.load(Relaxed));
    (span.1 != 0).then_some(span)
}

/// The buffer SRVs the title keeps in the heap itself, not in a filled table:
/// each one's slot and view. Goes over every slot.
pub fn kept() -> impl Iterator<Item = (u32, Span)> {
    let slots = SLOTS.get().map_or(&[][..], Vec::as_slice);
    (0u32..).zip(slots).filter(|(_, slot)| slot.table.load(Relaxed) == u32::MAX).filter_map(|(index, _)| Some((index, view(index)?)))
}

/// The buffer SRVs of the table whose first slot is `table`, as its last fill
/// left it: what a program that works its index out may read.
pub fn table(table: u32) -> impl Iterator<Item = Span> {
    (table..table.saturating_add(TABLE)).filter(move |&index| slot(index).is_some_and(|slot| slot.table.load(Relaxed) == table)).filter_map(view)
}

#[cfg(test)]
mod tests {
    use super::span;

    #[test]
    fn a_view_spans_its_elements() {
        assert_eq!(span(0x1000, 0, 176, 2, 3), Some((0x1160, 0x1370)));
        assert_eq!(span(0x1000, 42, 0, 4, 8), Some((0x1010, 0x1030)), "R32_UINT");
        assert_eq!(span(0x1000, 39, 0, 1, 1), Some((0x1004, 0x1008)), "R32_TYPELESS, a raw view");
        assert_eq!(span(0x1000, 0, 176, 2, 0), None);
    }
}
