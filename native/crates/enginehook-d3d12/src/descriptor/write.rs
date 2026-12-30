//! The descriptor-create decisions device slots `0x88`
//! (`CreateConstantBufferView`) and `0xc0` (`CopyDescriptorsSimple`) answer
//! now that the console device reports `+0x18 = 1`.
//!
//! A destination inside the placed range is written to the staging heap at
//! its index and copied to the visible heap at the same index, in the same
//! call: the staging copy is the source of later copies and
//! fills, the visible one is what the GPU reads. A destination inside a plain
//! heap is the native handle itself. A sampler is copied from the CPU sampler
//! heap, whose engine handles name engine RAM. No other state is kept.

use std::sync::{Mutex, MutexGuard, PoisonError};

use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_TYPE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12Device,
};

use super::heaps::HeapRange;
use super::resolve::{self, Source, TYPE_SAMPLERS, TYPE_VIEWS, Target};
use super::targets::{self, TargetKind};
use super::view_word::{self, WordTable};
use super::{arena, heaps, identity};

counters! {
    pub CBV_APPLIED = "descriptor/cbv-applied";
    pub CBV_REFUSED = "descriptor/cbv-refused";
    pub COPY_APPLIED = "descriptor/copy-applied";
    pub COPY_REFUSED = "descriptor/copy-refused";
}

/// A CBV with a null location but a size, or a size past `u32`.
pub const CBV_SHAPE: &str = "descriptor-cbv-shape";
/// A CBV location D3D12 cannot address (not 256-byte aligned).
pub const CBV_ALIGNMENT: &str = "descriptor-cbv-alignment";
/// A node CBV whose `BufferLocation` is outside the booked arena.
pub const NODE_VA_UNPORTED: &str = "descriptor-node-va-unported";
/// A CBV destination that is not a CBV/SRV/UAV CPU descriptor.
pub const CBV_DESTINATION: &str = "descriptor-cbv-destination";
/// A copy of a heap type other than views and samplers, or of zero count.
pub const COPY_TYPE: &str = "descriptor-copy-type";

/// D3D12's constant-buffer placement alignment.
const CBV_ALIGN: u64 = 256;

/// The native CBV desc of an engine `{BufferLocation, SizeInBytes}`. The null
/// view `{0, 0}` stays a desc of address 0: that is the null view of D3D12, a
/// null desc pointer is none. Device-free.
pub fn cbv_desc(location: u64, size: u32) -> Result<D3D12_CONSTANT_BUFFER_VIEW_DESC, &'static str> {
    if location == 0 {
        return if size == 0 { Ok(D3D12_CONSTANT_BUFFER_VIEW_DESC::default()) } else { Err(CBV_SHAPE) };
    }
    if location % CBV_ALIGN != 0 {
        return Err(CBV_ALIGNMENT);
    }
    // The engine sizes in 16-byte steps; D3D12 views are 256-byte multiples.
    let rounded = u64::from(size).div_ceil(CBV_ALIGN) * CBV_ALIGN;
    let rounded = u32::try_from(rounded).map_err(|_| CBV_SHAPE)?;
    if size == 0 || !arena::contains(location, u64::from(rounded)) {
        return Err(NODE_VA_UNPORTED);
    }
    Ok(D3D12_CONSTANT_BUFFER_VIEW_DESC {
        BufferLocation: location,
        SizeInBytes: rounded,
    })
}

#[inline]
pub(super) fn target(address: usize, count: u32) -> Result<Target, &'static str> {
    resolve::classify(identity::get().map(|heap| heap.plan()), heaps::Registry, address, count)
}

/// The native CBV desc over a buffer the `ResourceBook` owns (buffer create,
/// bind `& 4`): `location` is the resource's own GPU VA and `size` the
/// engine's 16-byte-rounded size; the view is rounded to D3D12's 256 (the
/// create sized the resource to match). Device-free.
pub fn buffer_cbv_desc(location: u64, size: u32) -> Result<D3D12_CONSTANT_BUFFER_VIEW_DESC, &'static str> {
    if location == 0 || size == 0 {
        return Err(CBV_SHAPE);
    }
    if location % CBV_ALIGN != 0 {
        return Err(CBV_ALIGNMENT);
    }
    let rounded = u64::from(size).div_ceil(CBV_ALIGN) * CBV_ALIGN;
    Ok(D3D12_CONSTANT_BUFFER_VIEW_DESC {
        BufferLocation: location,
        SizeInBytes: u32::try_from(rounded).map_err(|_| CBV_SHAPE)?,
    })
}

/// Writes `desc` at an engine destination: a placed index
/// goes to staging and visible at that index, a plain heap handle directly.
fn write_cbv(
    device: &ID3D12Device,
    desc: &D3D12_CONSTANT_BUFFER_VIEW_DESC,
    dst: usize,
) -> Result<(), &'static str> {
    let location = desc.BufferLocation as usize;
    crate::removal::view(crate::removal::ViewKind::Cbv, location, 0, 0);
    let at = target(dst, 1)?;
    if matches!(at, Target::Native(range) if range.heap_type != TYPE_VIEWS) {
        return Err(CBV_DESTINATION);
    }
    // A CBV is no buffer view to the stages: word 0 ([`view_word`]).
    view_word::write_word(at, dst, 0, 0);
    #[cfg(feature = "telemetry")]
    super::seen_buffers::written(dst);
    enginehook_telemetry::count_hot!(view_word::WORD_PLACED);
    match at {
        Target::Placed(index) => {
            let heap = identity::get().ok_or(resolve::ADDRESS_UNKNOWN)?;
            let staging = heap.staging_cpu(index);
            // SAFETY: `index` is inside both identity heaps (classify).
            unsafe {
                device.CreateConstantBufferView(Some(desc), staging);
                device.CopyDescriptorsSimple(
                    1,
                    heap.visible_cpu(index),
                    staging,
                    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                );
            }
            // VINT, 2026-12-30. Follow the reflection camera packet.
            for at in [staging, heap.visible_cpu(index)] {
                crate::ray_regeneration::views::cbv(at.ptr, desc);
            }
            #[cfg(feature = "shader-capture")]
            for at in [staging, heap.visible_cpu(index)] {
                crate::measure::capture::note_cbv(at.ptr, Some(desc));
            }
        }
        Target::Native(range) if range.heap_type == TYPE_VIEWS => {
            // SAFETY: `dst` is a descriptor of a live CBV/SRV/UAV heap.
            unsafe { device.CreateConstantBufferView(Some(desc), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: dst }) };
            crate::ray_regeneration::views::cbv(dst, desc);
            #[cfg(feature = "shader-capture")]
            crate::measure::capture::note_cbv(dst, Some(desc));
        }
        Target::Native(_) => return Err(CBV_DESTINATION),
    }
    Ok(())
}

fn counted(result: Result<(), &'static str>) -> Result<(), &'static str> {
    match result {
        Ok(()) => enginehook_telemetry::count_hot!(CBV_APPLIED),
        Err(_) => count!(CBV_REFUSED),
    }
    result
}

/// `CreateConstantBufferView(Some(desc), dst)` at an engine destination.
pub fn create_cbv(device: &ID3D12Device, location: u64, size: u32, dst: usize) -> Result<(), &'static str> {
    super::arena_census::note_constants(location, u64::from(size));
    counted(cbv_desc(location, size).and_then(|desc| write_cbv(device, &desc, dst)))
}

/// The CBV of a booked buffer ([`buffer_cbv_desc`]) at an engine destination.
pub fn create_buffer_cbv(
    device: &ID3D12Device,
    desc: &D3D12_CONSTANT_BUFFER_VIEW_DESC,
    dst: usize,
) -> Result<(), &'static str> {
    counted(write_cbv(device, desc, dst))
}

/// The engine's copy of samplers it created: from the heap no shader sees,
/// whose handles are engine RAM ([`super::targets`]), to the visible one.
fn copy_samplers(device: &ID3D12Device, count: u32, dst: usize, src: usize) -> Result<(), &'static str> {
    let range = targets::range(TargetKind::Sampler).ok_or(resolve::ADDRESS_UNKNOWN)?;
    let source = range.native_run(src, count).ok_or(resolve::ADDRESS_UNKNOWN)?;
    match target(dst, count)? {
        Target::Native(range) if range.heap_type == TYPE_SAMPLERS => {}
        _ => return Err(resolve::HEAP_TYPE_MISMATCH),
    }
    let kind = D3D12_DESCRIPTOR_HEAP_TYPE(TYPE_SAMPLERS as i32);
    let [to, from] = [dst, source].map(|ptr| D3D12_CPU_DESCRIPTOR_HANDLE { ptr });
    // SAFETY: both ranges hold `count` samplers, and a heap no shader sees is
    // the source.
    unsafe { device.CopyDescriptorsSimple(count, to, from, kind) };
    #[cfg(feature = "shader-capture")]
    crate::measure::capture::note_copy(device, count, dst, source, kind);
    Ok(())
}

/// Locks for the slots the engine's copies write; a slot's number picks one.
const SLOT_LOCKS: usize = 64;

/// One lock on a cache line of its own: threads on different slots share none.
/// A mutex on purpose, although its unlock is a locked instruction that waits
/// for the copy's write-combined stores (about 85 ns, [`super::live`]): the
/// lock protects the destination, which is write-combined memory, and that
/// wait is what puts this thread's stores into the slot before the next
/// owner's. Given back with a plain store, the first owner's buffered bytes
/// could land after the second owner's, or between them.
#[repr(align(64))]
struct SlotLock(Mutex<()>);

fn lock(at: usize) -> MutexGuard<'static, ()> {
    static LOCKS: [SlotLock; SLOT_LOCKS] = [const { SlotLock(Mutex::new(())) }; SLOT_LOCKS];
    LOCKS[at].0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The locks of the `count` slots from `dst`, held while a copy writes them.
/// D3D12 wants one writer of a descriptor at a time, and the title does not
/// promise it: the tables all recording threads share are filled once a frame
/// behind a plain flag, so two threads can write the same slots at once. The
/// title's six copies pass a count of one, which is one lock and no
/// allocation; a longer copy takes the lock of every slot it writes, lowest
/// lock first, so two long copies never wait for each other in a circle.
fn slot_locks(dst: usize, count: u32) -> SlotGuards {
    let first = dst / super::ENGINE_DESCRIPTOR_BYTES as usize % SLOT_LOCKS;
    if count <= 1 {
        return SlotGuards::One(lock(first));
    }
    SlotGuards::Run(locks_of(first, count).map(lock).collect())
}

/// The locks a copy of `count` slots takes when its first slot has lock
/// `first`, ascending, each once.
fn locks_of(first: usize, count: u32) -> impl Iterator<Item = usize> {
    let count = (count as usize).min(SLOT_LOCKS);
    // The slots follow each other, so their locks do too, around the end.
    let wraps = (first + count).saturating_sub(SLOT_LOCKS);
    (0..wraps).chain(first..(first + count).min(SLOT_LOCKS))
}

/// The locks of all the `slots` (engine addresses) one batch writes, each
/// once and lowest first: the order of [`slot_locks`], so a batch, a long copy
/// and another batch never wait for each other in a circle. No allocation. The
/// first one given back waits for the batch's write-combined stores, before
/// any of them is free; the others find nothing left to wait for.
pub(crate) fn batch_locks(slots: impl Iterator<Item = usize>) -> [Option<MutexGuard<'static, ()>>; SLOT_LOCKS] {
    let wanted = slots.fold(0u64, |wanted, dst| wanted | 1 << (dst / super::ENGINE_DESCRIPTOR_BYTES as usize % SLOT_LOCKS));
    std::array::from_fn(|at| (wanted >> at & 1 != 0).then(|| lock(at)))
}

/// What [`slot_locks`] holds.
#[allow(dead_code)]
enum SlotGuards {
    One(MutexGuard<'static, ()>),
    Run(Vec<MutexGuard<'static, ()>>),
}

/// `CopyDescriptorsSimple(count, dst, src, heap_type)` between engine handles.
pub fn copy_simple(
    device: &ID3D12Device,
    count: u32,
    dst: usize,
    src: usize,
    heap_type: u32,
) -> Result<(), &'static str> {
    let _one_writer = slot_locks(dst, count);
    let result = (|| {
        if count == 0 || !matches!(heap_type, TYPE_VIEWS | TYPE_SAMPLERS) {
            return Err(COPY_TYPE);
        }
        if heap_type == TYPE_SAMPLERS {
            return copy_samplers(device, count, dst, src);
        }
        // The identity heap and the registry are read once per call.
        let identity = identity::get();
        let plan = identity.map(|heap| heap.plan());
        let from = resolve::classify(plan, heaps::Registry, src, count)?;
        let source = match resolve::source(from, src, heap_type)? {
            Source::Staging(index) => identity.ok_or(resolve::ADDRESS_UNKNOWN)?.staging_cpu(index),
            Source::Native(handle) => D3D12_CPU_DESCRIPTOR_HANDLE { ptr: handle },
        };
        // A record of the placed range may be a live slot; a plain heap's
        // descriptors belong to the context that copies them.
        let _source = matches!(from, Target::Placed(_)).then(super::live::copying);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE(heap_type as i32);
        let to = resolve::classify(plan, heaps::Registry, dst, count)?;
        if heap_type == TYPE_VIEWS && matches!(to, Target::Placed(_) | Target::Native(HeapRange { heap_type: TYPE_VIEWS, .. })) {
            // The view words travel with the descriptors, in the same call.
            let (staging, visible) =
                identity.map_or((WordTable::NONE, WordTable::NONE), |heap| (heap.staging_words(), heap.visible_words()));
            view_word::carry((from, src), (to, dst), count, staging, visible)?;
            enginehook_telemetry::count_hot!(view_word::WORD_COPIED, u64::from(count));
            crate::machine::memory::target_use::copied(src, dst, count, 32);
            #[cfg(feature = "telemetry")]
            super::seen_buffers::copied(src, dst, count);
        }
        match to {
            Target::Placed(index) if heap_type == TYPE_VIEWS => {
                let heap = identity.ok_or(resolve::ADDRESS_UNKNOWN)?;
                // SAFETY: both ranges hold `count` descriptors (classify); the
                // engine owns the GPU-read retirement of the visible slots.
                unsafe {
                    device.CopyDescriptorsSimple(count, heap.staging_cpu(index), source, kind);
                    device.CopyDescriptorsSimple(count, heap.visible_cpu(index), source, kind);
                }
                for to in [heap.staging_cpu(index), heap.visible_cpu(index)] {
                    crate::ray_regeneration::views::copy(to.ptr, source.ptr, count);
                }
                #[cfg(feature = "shader-capture")]
                for to in [heap.staging_cpu(index), heap.visible_cpu(index)] {
                    crate::measure::capture::note_copy(device, count, to.ptr, source.ptr, kind);
                }
            }
            Target::Native(range) if range.heap_type == heap_type => {
                // SAFETY: as above, on a plain native heap.
                unsafe {
                    device.CopyDescriptorsSimple(count, D3D12_CPU_DESCRIPTOR_HANDLE { ptr: dst }, source, kind)
                };
                if heap_type == TYPE_VIEWS {
                    crate::ray_regeneration::views::copy(dst, source.ptr, count);
                }
                #[cfg(feature = "shader-capture")]
                crate::measure::capture::note_copy(device, count, dst, source.ptr, kind);
            }
            _ => return Err(resolve::HEAP_TYPE_MISMATCH),
        }
        Ok(())
    })();
    match result {
        Ok(()) => enginehook_telemetry::count_hot!(COPY_APPLIED),
        Err(_) => count!(COPY_REFUSED),
    }
    result
}

#[cfg(test)]
mod lock_tests {
    use super::{SLOT_LOCKS, batch_locks, locks_of};

    /// A batch holds the lock of each slot it writes and no other, once, also
    /// for two slots of one lock; another batch gets them when it ends.
    #[test]
    fn a_batch_holds_the_lock_of_each_of_its_slots() {
        let held = |slots: &[usize]| {
            let guards = batch_locks(slots.iter().map(|slot| slot * 32));
            (0..SLOT_LOCKS).filter(|&at| guards[at].is_some()).collect::<Vec<_>>()
        };
        assert_eq!(held(&[70, 3, 6]), [3, 6]);
        assert_eq!(held(&[]), [0usize; 0]);
        assert_eq!(held(&(0..200).collect::<Vec<_>>()), (0..SLOT_LOCKS).collect::<Vec<_>>());
    }

    /// Threads that write the same slots in opposite orders never write them
    /// at once and never wait for each other for ever.
    #[test]
    fn batches_over_the_same_slots_take_turns() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static INSIDE: AtomicU32 = AtomicU32::new(0);
        std::thread::scope(|scope| {
            for thread in 0..4usize {
                scope.spawn(move || {
                    for _ in 0..2_000 {
                        let slots: Vec<usize> = if thread % 2 == 0 { vec![40, 9, 21] } else { vec![21, 50, 9] };
                        let guards = batch_locks(slots.iter().map(|slot| slot * 32));
                        assert_eq!(INSIDE.fetch_add(1, Ordering::SeqCst), 0, "two batches write one slot");
                        INSIDE.fetch_sub(1, Ordering::SeqCst);
                        drop(guards);
                    }
                });
            }
        });
    }

    /// A copy takes the lock of every slot it writes, each once and lowest
    /// first, also around the end of the locks and for more slots than locks.
    #[test]
    fn a_long_copy_takes_every_slots_lock_in_one_order() {
        let of = |first, count| locks_of(first, count).collect::<Vec<_>>();
        assert_eq!(of(5, 1), [5]);
        assert_eq!(of(5, 3), [5, 6, 7]);
        assert_eq!(of(SLOT_LOCKS - 2, 4), [0, 1, SLOT_LOCKS - 2, SLOT_LOCKS - 1]);
        for (first, count) in [(0, 64), (10, 64), (63, 1000), (17, u32::MAX)] {
            assert_eq!(of(first, count), (0..SLOT_LOCKS).collect::<Vec<_>>(), "{first} {count}");
        }
        for first in 0..SLOT_LOCKS {
            for count in 1..=SLOT_LOCKS as u32 + 3 {
                let taken = of(first, count);
                assert!(taken.windows(2).all(|pair| pair[0] < pair[1]), "ascending, none twice");
                assert!((0..count as usize).all(|slot| taken.contains(&((first + slot) % SLOT_LOCKS))));
            }
        }
    }
}
