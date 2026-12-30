//! The plain console descriptor heaps device slot `0x70` created (the two
//! 3128-entry CPU heaps, the visible sampler heap): their native CPU ranges, so
//! a descriptor create or copy can name the heap an engine handle belongs
//! to. The engine holds the native CPU handles of these heaps (the console
//! heap object answers the native start, and slot `0x78` the native
//! increment), so a handle inside one passes through unchanged.
//!
//! The RTV, DSV and CPU sampler heaps are not plain: the engine keeps its
//! free-list links in their CPU memory, so their CPU start is engine RAM and
//! the native heap sits at the same index ([`super::targets`]). [`native_rtv`] and
//! [`native_dsv`] translate an engine handle (OM binds, clears).
//!
//! Written at heap creation and release (a handful of calls), read lock-free
//! at descriptor creation and table fills: one acquire load of the length and
//! a scan of the slots ever used (six in the title). A slot that does not
//! hold the address costs four plain loads (live flag, sequence word, start,
//! shape); only the holding one is read whole and validated (see `Slot`).

use std::mem::ManuallyDrop;
use std::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, ID3D12DescriptorHeap, ID3D12GraphicsCommandList,
};

use super::targets::{self, TargetKind};
use super::view_word::WordTable;

/// The native RTV handle of an engine RTV handle (`OMSetRenderTargets`,
/// `ClearRenderTargetView`), or `None` outside the live RTV heap.
#[inline]
pub fn native_rtv(handle: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
    targets::native(TargetKind::Rtv, handle)
}

/// The native DSV handle of an engine DSV handle (`OMSetRenderTargets`,
/// `ClearDepthStencilView`), or `None` outside the live DSV heap.
#[inline]
pub fn native_dsv(handle: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
    targets::native(TargetKind::Dsv, handle)
}

/// More heaps live at once than [`MAX_HEAPS`]: a broken invariant (the
/// title's bound is [`TITLE_HEAPS`]).
pub const REGISTRY_FULL: &str = "descriptor-heap-registry-full";

/// A heap increment that is not a power of two (the holds test masks).
pub const INCREMENT_NOT_POW2: &str = "descriptor-heap-increment-not-power-of-two";

/// The most heaps the title has live at once: device slot `0x70` has three
/// call sites only. Device create makes 5; each direct recording context makes
/// 1 (the main context and five subrender ones), each compute context 1 (the
/// five subrender ones): 5 + 6 + 5 = 16. A released heap gives its slot back
/// ([`retire`]), so a long session reuses slots and never adds to this count.
pub const TITLE_HEAPS: usize = 16;

/// Plain heaps the registry holds: twice the title's bound (static storage
/// only; readers scan the slots ever used, never the table).
pub const MAX_HEAPS: usize = 2 * TITLE_HEAPS;

/// One native heap's CPU range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeapRange {
    /// Native CPU start handle.
    pub cpu_start: usize,
    /// Descriptor count.
    pub count: u32,
    /// Native increment of the heap type.
    pub increment: u32,
    /// D3D12 heap type (0 CBV/SRV/UAV, 1 sampler, 2 RTV, 3 DSV).
    pub heap_type: u32,
    /// Native GPU start, for a shader-visible heap.
    pub gpu_start: Option<u64>,
    /// The view words beside a CPU-only CBV/SRV/UAV heap (copy sources),
    /// one per descriptor; [`WordTable::NONE`] for any other heap. Set by
    /// [`register`].
    pub words: WordTable,
}

impl HeapRange {
    /// The handle of `address`'s descriptor when `count` descriptors from it
    /// lie inside this heap on a descriptor boundary.
    #[inline]
    pub fn holds(&self, address: usize, count: u32) -> bool {
        let offset = address.wrapping_sub(self.cpu_start);
        let span = self.count as usize * self.increment as usize;
        // The increment is a power of two ([`register`] refuses any other),
        // so the boundary test is a mask, not a division.
        self.increment != 0
            && offset < span
            && offset & (self.increment as usize - 1) == 0
            && offset + count as usize * self.increment as usize <= span
    }

    /// Whether a GPU handle lies inside this (shader-visible) heap.
    #[inline]
    pub fn contains_gpu(&self, handle: u64) -> bool {
        match self.gpu_start {
            Some(start) => {
                handle.wrapping_sub(start) < u64::from(self.count) * u64::from(self.increment)
            }
            None => false,
        }
    }
}

/// One registry entry: the range in atomics behind a sequence word, so a
/// retired slot can take a new heap while readers scan without a lock.
/// `seq` is odd while the writer rewrites the slot; a reader that sees it
/// odd, or changed across its reads, skips the slot (a heap being registered
/// is not handed to the engine yet).
struct Slot {
    seq: AtomicU32,
    live: AtomicBool,
    cpu_start: AtomicUsize,
    /// `count` in the low half, `increment` in the high half.
    shape: AtomicU64,
    heap_type: AtomicU32,
    /// 0 for a CPU-only heap (no GPU start is ever 0).
    gpu_start: AtomicU64,
    /// The slot's view words (kept across reuse, see [`register`]).
    words_at: AtomicUsize,
    words_len: AtomicU32,
}

impl Slot {
    const fn new() -> Self {
        Self {
            seq: AtomicU32::new(0),
            live: AtomicBool::new(false),
            cpu_start: AtomicUsize::new(0),
            shape: AtomicU64::new(0),
            heap_type: AtomicU32::new(0),
            gpu_start: AtomicU64::new(0),
            words_at: AtomicUsize::new(0),
            words_len: AtomicU32::new(0),
        }
    }

    /// The slot's words table (`NONE` before a views CPU heap took it).
    fn words(&self) -> WordTable {
        let (at, len) = (self.words_at.load(Ordering::Relaxed), self.words_len.load(Ordering::Relaxed));
        if at == 0 {
            WordTable::NONE
        } else {
            // SAFETY: a table [`WordTable::leak`] made; [`register`] frees it
            // only once its heap is retired and the slot takes a larger one.
            unsafe { WordTable::from_raw(at as *mut u32, len) }
        }
    }

    /// Rewrites a free slot; the caller holds [`WRITER`].
    fn write(&self, range: HeapRange) {
        let seq = self.seq.load(Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        self.cpu_start.store(range.cpu_start, Ordering::Relaxed);
        self.shape.store(u64::from(range.count) | (u64::from(range.increment) << 32), Ordering::Relaxed);
        self.heap_type.store(range.heap_type, Ordering::Relaxed);
        self.gpu_start.store(range.gpu_start.unwrap_or(0), Ordering::Relaxed);
        if range.words != WordTable::NONE {
            self.words_at.store(range.words.at(), Ordering::Relaxed);
            self.words_len.store(range.words.len(), Ordering::Relaxed);
        }
        self.seq.store(seq.wrapping_add(2), Ordering::Release);
        self.live.store(true, Ordering::Release);
    }

    /// The live range, or `None` for a retired slot or one being rewritten.
    #[cfg(test)]
    fn read(&self) -> Option<HeapRange> {
        self.read_if(|_| true)
    }

    /// The live range when `keep` accepts its start and shape (tested before
    /// the rest of the slot is read), else `None`.
    #[inline]
    fn read_if(&self, keep: impl FnOnce(&HeapRange) -> bool) -> Option<HeapRange> {
        if !self.live.load(Ordering::Acquire) {
            return None;
        }
        let before = self.seq.load(Ordering::Acquire);
        if before & 1 != 0 {
            return None;
        }
        let shape = self.shape.load(Ordering::Relaxed);
        let range = HeapRange {
            cpu_start: self.cpu_start.load(Ordering::Relaxed),
            count: shape as u32,
            increment: (shape >> 32) as u32,
            heap_type: 0,
            gpu_start: None,
            words: WordTable::NONE,
        };
        // A torn start or shape fails the sequence check below; a test that
        // rejects one only skips a slot the writer is rewriting.
        if !keep(&range) {
            return None;
        }
        let gpu = self.gpu_start.load(Ordering::Relaxed);
        let heap_type = self.heap_type.load(Ordering::Relaxed);
        let gpu_start = (gpu != 0).then_some(gpu);
        let words = if heap_type == 0 && gpu_start.is_none() { self.words() } else { WordTable::NONE };
        let range = HeapRange { heap_type, gpu_start, words, ..range };
        fence(Ordering::Acquire);
        (self.seq.load(Ordering::Relaxed) == before).then_some(range)
    }
}

static SLOTS: [Slot; MAX_HEAPS] = [const { Slot::new() }; MAX_HEAPS];
/// Slots ever used: readers scan `SLOTS[..LEN]`.
static LEN: AtomicUsize = AtomicUsize::new(0);
static WRITER: Mutex<()> = Mutex::new(());

/// Records one heap slot `0x70` created; the answer is its registry index,
/// which the heap's console object retires on its final release. A retired
/// index is reused first (under the writer lock), so heaps the title creates
/// and releases over a session never exhaust the registry; only
/// [`MAX_HEAPS`] heaps live at once are `descriptor-heap-registry-full`.
pub fn register(range: HeapRange) -> Result<usize, &'static str> {
    if !range.increment.is_power_of_two() {
        return Err(INCREMENT_NOT_POW2);
    }
    let _writer = WRITER.lock().unwrap_or_else(PoisonError::into_inner);
    let len = LEN.load(Ordering::Acquire);
    let index = free_index(&SLOTS, len).ok_or(REGISTRY_FULL)?;
    // A CPU-only views heap carries its descriptors' view words (copy
    // sources): the slot's table when it is large enough, else a new one.
    // A slot reuses its own table; one too small is freed once the slot
    // names the new one.
    let held = SLOTS[index].words();
    let (words, outgrown) = if range.heap_type == 0 && range.gpu_start.is_none() {
        if held.len() >= range.count {
            held.clear(range.count);
            (held, WordTable::NONE)
        } else {
            (WordTable::leak(range.count), held)
        }
    } else {
        (WordTable::NONE, WordTable::NONE)
    };
    SLOTS[index].write(HeapRange { words, ..range });
    if outgrown != WordTable::NONE {
        // SAFETY: `outgrown` is this slot's previous table ([`WordTable::leak`]),
        // which the slot no longer names. Its heap was retired at the engine's
        // final release of it (`free_index` takes only retired slots), so the
        // engine names no descriptor of it any more: the last reader of these
        // words was that heap's last descriptor create, copy or fill, as for
        // the native heap the driver already freed.
        unsafe { outgrown.free() };
    }
    if index == len {
        LEN.store(len + 1, Ordering::Release);
    }
    Ok(index)
}

/// The slot a new heap takes: the first retired one below `len`, else `len`
/// while the table has room.
fn free_index(slots: &[Slot], len: usize) -> Option<usize> {
    match slots[..len].iter().position(|slot| !slot.live.load(Ordering::Acquire)) {
        Some(retired) => Some(retired),
        None => (len < slots.len()).then_some(len),
    }
}

/// Retires registry entry `index`: its native heap is gone, so its CPU range
/// (which the driver may hand to a later heap) names nothing. Taken under the
/// writer lock, so a retire never races a reuse of the same slot.
pub fn retire(index: usize) {
    let _writer = WRITER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(slot) = SLOTS.get(index) {
        slot.live.store(false, Ordering::Release);
    }
}

/// The heap holding `count` descriptors from `address`: a range test on each
/// slot's start and shape, one whole read of the slot that holds it.
#[inline]
pub fn find(address: usize, count: u32) -> Option<HeapRange> {
    let len = LEN.load(Ordering::Acquire);
    SLOTS[..len].iter().find_map(|slot| slot.read_if(|range| range.holds(address, count)))
}

/// The live registry as the heap set [`super::resolve::classify`] searches
/// ([`find`]).
#[derive(Clone, Copy, Debug)]
pub struct Registry;

impl super::resolve::Ranges for Registry {
    #[inline]
    fn holding(self, address: usize, count: u32) -> Option<HeapRange> {
        find(address, count)
    }
}

/// A second shader-visible sampler heap: the list binds one.
pub const SAMPLER_SECOND: &str = "descriptor-visible-sampler-second";

static VISIBLE_SAMPLER: OnceLock<(HeapRange, ID3D12DescriptorHeap)> = OnceLock::new();

/// Records the one shader-visible sampler heap, which the lists bind beside
/// the identity heap.
pub fn register_visible_sampler(range: HeapRange, heap: ID3D12DescriptorHeap) -> Result<(), &'static str> {
    VISIBLE_SAMPLER.set((range, heap)).map_err(|_| SAMPLER_SECOND)
}

/// The one shader-visible sampler heap, once created.
#[inline]
pub fn visible_sampler() -> Option<&'static (HeapRange, ID3D12DescriptorHeap)> {
    VISIBLE_SAMPLER.get()
}

/// A table handle outside both shader-visible heaps.
pub const TABLE_OUTSIDE: &str = "descriptor-table-outside-heap";

/// The word of a sampler table `offset` native bytes into the visible sampler
/// heap: the same table's offset with the 16-byte samplers the title's programs
/// add their own offsets in. The offset itself where the host's (`increment`)
/// are 16 bytes too; half of it where they are 32.
#[inline]
const fn sampler_word(offset: u32, increment: u32) -> u32 {
    const { assert!(crate::gpu_build::SAMPLER_SIZES[0] == 16 && crate::gpu_build::SAMPLER_SIZES[1] == 32) };
    offset >> (increment == 32) as u32
}

/// The word a translated stage reads for a descriptor table bound at
/// `handle`: the table's byte offset in the shader-visible heap that holds it
/// (the identity heap for views, the visible sampler heap for samplers). The
/// stage adds its own descriptor offsets and indexes the heap directly with
/// the result (`enginehook_decompiler::engine::layout`: `>> 5` views, `>> 4`
/// samplers, the descriptor sizes the title's programs are compiled with).
/// The first is every host's increment too; a sampler's differs
/// ([`sampler_word`]).
/// One range test and one subtraction; a handle outside both heaps is
/// [`TABLE_OUTSIDE`], one past the build's view limit
/// [`super::identity::VIEW_LIMIT`].
#[inline]
pub fn table_word(handle: u64) -> Result<u32, &'static str> {
    if let Some(heap) = super::identity::get()
        && heap.contains_gpu(handle)
    {
        return Ok(handle.wrapping_sub(heap.gpu_start()) as u32);
    }
    match visible_sampler() {
        Some((range, _)) if range.contains_gpu(handle) => {
            Ok(sampler_word(handle.wrapping_sub(range.gpu_start.unwrap_or(0)) as u32, range.increment))
        }
        _ => Err(super::identity::get().map_or(TABLE_OUTSIDE, |heap| heap.gpu_refusal(handle, TABLE_OUTSIDE))),
    }
}

/// Binds the two shader-visible heaps on `list` at each list open. The engine
/// also calls list slot `0x100` `SetDescriptorHeaps(2...)` itself (after a
/// pool list's `ResetX` unless the context byte `-0x4EB` is 3), which binds
/// the same two heaps; this bind covers the open where that call is skipped.
/// `false` while either heap does not exist yet.
pub fn bind_to(list: &ID3D12GraphicsCommandList) -> bool {
    let (Some(identity), Some((_, sampler))) = (super::identity::get(), visible_sampler()) else {
        return false;
    };
    // The heaps are process-wide; the product has one device, the tests have
    // the card's and WARP's in one process.
    #[cfg(test)]
    if !same_device(list, identity.visible_heap()) || !same_device(list, sampler) {
        return false;
    }
    // SAFETY: `ID3D12DescriptorHeap` is a single non-null COM pointer and
    // `Option<ID3D12DescriptorHeap>` has the same layout (null niche). The
    // `ManuallyDrop` copies borrow the process-lifetime heaps (`identity` is a
    // `&'static` and `sampler` lives in the `OnceLock`) without AddRef, and
    // are never dropped, so no Release unbalances the count. `SetDescriptorHeaps`
    // takes the raw pointers and the list takes its own references. An open
    // list and two live shader-visible heaps of the two types.
    unsafe {
        let heaps: [ManuallyDrop<Option<ID3D12DescriptorHeap>>; 2] = [
            ManuallyDrop::new(Some(std::ptr::read(identity.visible_heap()))),
            ManuallyDrop::new(Some(std::ptr::read(sampler))),
        ];
        let slice = std::slice::from_raw_parts(
            heaps.as_ptr().cast::<Option<ID3D12DescriptorHeap>>(),
            2,
        );
        list.SetDescriptorHeaps(slice);
    }
    true
}

/// Whether one device made `list` and `heap`.
#[cfg(test)]
fn same_device(list: &ID3D12GraphicsCommandList, heap: &ID3D12DescriptorHeap) -> bool {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device;
    use windows::core::Interface;
    let (mut of_list, mut of_heap): (Option<ID3D12Device>, Option<ID3D12Device>) = (None, None);
    // SAFETY: live objects and valid out slots.
    unsafe { (list.GetDevice(&mut of_list).unwrap(), heap.GetDevice(&mut of_heap).unwrap()) };
    of_list.unwrap().as_raw() == of_heap.unwrap().as_raw()
}

#[cfg(test)]
#[path = "tests_heaps.rs"]
mod tests;
