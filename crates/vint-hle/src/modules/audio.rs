//! The console's audio hardware (`AcpHal.dll`):
//!
//! * the APU heap: host memory with 32-bit device addresses;
//! * SHAPE context arrays allocated from it;
//! * the audio coprocessor's command and message queues, where every
//!   command completes at once and is acknowledged as the hardware would;
//! * the XMA decoder: enabled XMA contexts are decoded on a thread of ours
//!   into their output rings, like the hardware does.
//!
//! SHAPE's other units (rate conversion, EQ, filters, mixing through
//! flowgraphs) are not emulated, so voices that need them stay silent.
//! Mixed audio leaves through the host's WASAPI, which titles and
//! middleware reach through COM like on PC. fmod's console build sets up
//! the coprocessor inside `System_Create` and waits there for its first
//! command to be acknowledged; the title uses only XMA contexts.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::alloc::Layout;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard};
use std::time::Instant;

use super::xasync::E_INVALIDARG;
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleModule, hle_export};

/// With this module's trace log (diagnostics builds): logs once a second
/// what a `Sleep(1)` takes in this process (the title's millisecond waits
/// get the same).
#[cfg(feature = "diagnostics")]
pub fn timing_probe() {
    if !tracing::enabled!(tracing::Level::TRACE) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("vint timing probe".into())
        .spawn(|| {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let at = Instant::now();
                // SAFETY: plain wait.
                unsafe { windows_sys::Win32::System::Threading::Sleep(1) };
                let ms = at.elapsed().as_secs_f32() * 1000.0;
                tracing::trace!(ms, "Sleep(1): took");
            }
        });
}

const E_FAIL: HRESULT = 0x8000_4005_u32 as i32;
const E_OUTOFMEMORY: HRESULT = 0x8007_000E_u32 as i32;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// The APU heap.

struct Block {
    size: usize,
    apu: u32,
    layout: Layout,
}

struct Heap {
    /// By host address.
    blocks: BTreeMap<usize, Block>,
    /// Host address by device address.
    by_apu: BTreeMap<u32, usize>,
    /// Free device address ranges, start to end, merged with neighbours.
    free: BTreeMap<u32, u32>,
    /// Set by `ApuCreateHeap` or the first allocation: the heap exists.
    created: bool,
}

static HEAP: Mutex<Heap> = Mutex::new(Heap {
    blocks: BTreeMap::new(),
    by_apu: BTreeMap::new(),
    free: BTreeMap::new(),
    created: false,
});

/// Device addresses start above 0, which means "none" to titles.
const APU_BASE: u32 = 0x0001_0000;

impl Heap {
    /// First fit in the free ranges.
    fn take(&mut self, size: u32, align: u32) -> Option<u32> {
        if self.free.is_empty() && !self.created {
            self.free.insert(APU_BASE, u32::MAX);
        }
        self.created = true;
        let (start, end, apu) = self.free.iter().find_map(|(&start, &end)| {
            let apu = start.checked_next_multiple_of(align)?;
            (apu.checked_add(size)? <= end).then_some((start, end, apu))
        })?;
        self.free.remove(&start);
        if start < apu {
            self.free.insert(start, apu);
        }
        if apu + size < end {
            self.free.insert(apu + size, end);
        }
        Some(apu)
    }

    fn give_back(&mut self, mut start: u32, mut end: u32) {
        if let Some((&before, &before_end)) = self.free.range(..start).next_back()
            && before_end == start
        {
            self.free.remove(&before);
            start = before;
        }
        if let Some(after_end) = self.free.remove(&end) {
            end = after_end;
        }
        self.free.insert(start, end);
    }
}

/// Zeroed host memory and its device address.
fn heap_alloc(size: usize, align: usize) -> Option<(*mut u8, u32)> {
    let layout = Layout::from_size_align(size.max(1), align.max(16)).ok()?;
    // Reserve the address, but don't block the decoder's input/output
    // lookups while the host allocates and clears a large audio bank.
    let apu = lock(&HEAP).take(u32::try_from(layout.size()).ok()?, align as u32)?;
    // SAFETY: non-zero size.
    let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
    if ptr.is_null() {
        lock(&HEAP).give_back(apu, apu + layout.size() as u32);
        return None;
    }
    let mut heap = lock(&HEAP);
    heap.blocks
        .insert(ptr as usize, Block { size, apu, layout });
    heap.by_apu.insert(apu, ptr as usize);
    drop(heap);
    // The big ones are named in the log: they are the title's audio memory
    // given out of our allocator, which the memory line counts as ours.
    if size >= 32 << 20 {
        tracing::debug!(mb = size >> 20, at = ?ptr, "audio memory: given to the title from our allocator");
    }
    Some((ptr, apu))
}

fn heap_free(ptr: *mut u8) {
    let mut heap = lock(&HEAP);
    let Some(block) = heap.blocks.remove(&(ptr as usize)) else {
        return;
    };
    heap.by_apu.remove(&block.apu);
    heap.give_back(block.apu, block.apu + block.layout.size() as u32);
    drop(heap);
    // SAFETY: allocated by `heap_alloc` with this layout.
    unsafe { std::alloc::dealloc(ptr, block.layout) };
}

/// Sizes the heap once, before anything is allocated from it. The console
/// reserves both parts up front; we allocate per block, so the sizes only
/// decide whether the call is valid.
// shortcut: the cached and non-cached sizes are not enforced as limits;
// enforce them if a title relies on running out.
pub extern "system" fn ApuCreateHeap(cached: u32, _non_cached: u32) -> HRESULT {
    const ALREADY_ALLOCATED: HRESULT = 0x8ACA_0001_u32 as i32;
    if cached == 0 {
        return E_INVALIDARG;
    }
    let mut heap = lock(&HEAP);
    if heap.created {
        return ALREADY_ALLOCATED;
    }
    heap.created = true;
    heap.free.insert(APU_BASE, u32::MAX);
    S_OK
}

/// The host address of a device address, null outside the heap.
pub extern "system" fn ApuMapApuAddress(apu: u32) -> *mut c_void {
    heap_unmap(apu).map_or(std::ptr::null_mut(), |p| p.cast())
}

/// The device address of any byte of a heap block, 0 elsewhere.
fn heap_map(ptr: usize) -> u32 {
    let heap = lock(&HEAP);
    match heap.blocks.range(..=ptr).next_back() {
        Some((&start, block)) if ptr < start + block.size.max(1) => {
            block.apu + (ptr - start) as u32
        }
        _ => 0,
    }
}

/// The host address of a device address, if a heap block holds it.
fn heap_unmap(apu: u32) -> Option<*mut u8> {
    let heap = lock(&HEAP);
    let (&start, &host) = heap.by_apu.range(..=apu).next_back()?;
    let block = &heap.blocks[&host];
    (apu < start.saturating_add(block.size.max(1) as u32))
        .then(|| (host + (apu - start) as usize) as *mut u8)
}

/// `len` bytes of title memory at a device address, if one heap block holds
/// them all.
fn heap_bytes<'a>(apu: u32, len: usize) -> Option<&'a mut [u8]> {
    let heap = lock(&HEAP);
    let (&start, &host) = heap.by_apu.range(..=apu).next_back()?;
    let offset = (apu - start) as usize;
    (offset + len <= heap.blocks[&host].size)
        // SAFETY: inside a live heap block, which the title and the audio
        // hardware share like on the console.
        .then(|| unsafe { std::slice::from_raw_parts_mut((host + offset) as *mut u8, len) })
}

pub extern "system" fn ApuAlloc(
    out: *mut *mut c_void,
    apu: *mut u32,
    size: u32,
    align: u32,
    _flags: u32,
) -> HRESULT {
    if out.is_null() || size == 0 || align < 4 || !align.is_power_of_two() {
        return E_INVALIDARG;
    }
    let Some((ptr, address)) = heap_alloc(size as usize, align as usize) else {
        return E_OUTOFMEMORY;
    };
    // SAFETY: checked non-null; optional out parameter checked below.
    unsafe {
        out.write(ptr.cast());
        if !apu.is_null() {
            apu.write(address);
        }
    }
    S_OK
}

pub extern "system" fn ApuFree(ptr: *mut c_void) {
    heap_free(ptr.cast());
}

pub extern "system" fn ApuMapVirtualAddress(ptr: *const c_void) -> u32 {
    heap_map(ptr as usize)
}

pub extern "system" fn ApuIsVirtualAddressValid(ptr: *const c_void, align: u32) -> bool {
    let apu = heap_map(ptr as usize);
    apu != 0 && (align == 0 || apu.is_multiple_of(align))
}

// SHAPE context arrays.

/// Six counts (rate conversion, EQ/compression, filter/volume, DMA, XMA,
/// PCM), then the six arrays and their device addresses.
#[repr(C, packed)]
pub struct ShapeContexts {
    counts: [u32; 6],
    arrays: [*mut c_void; 6],
    apu: [u32; 6],
}

/// Bytes per context: rate conversion, DMA and XMA as fmod clears them;
/// the others (not seen yet) get a generous upper bound.
const CONTEXT_BYTES: [usize; 6] = [32, 256, 256, 16, 64, 256];

static CONTEXTS: Mutex<Option<[usize; 6]>> = Mutex::new(None);

pub extern "system" fn AcpHalAllocateShapeContexts(contexts: *mut ShapeContexts) -> HRESULT {
    if contexts.is_null() {
        return E_INVALIDARG;
    }
    let mut allocated = lock(&CONTEXTS);
    if allocated.is_some() {
        return E_FAIL;
    }
    // SAFETY: the title passes its request; packed fields are copied out.
    let counts = unsafe { std::ptr::addr_of!((*contexts).counts).read_unaligned() };
    let mut arrays: [*mut c_void; 6] = [std::ptr::null_mut(); 6];
    let mut addresses = [0u32; 6];
    for i in 0..6 {
        if counts[i] == 0 {
            continue;
        }
        let Some((ptr, apu)) = heap_alloc(counts[i] as usize * CONTEXT_BYTES[i], 256) else {
            arrays.iter().for_each(|&p| heap_free(p.cast()));
            return E_OUTOFMEMORY;
        };
        (arrays[i], addresses[i]) = (ptr.cast(), apu);
    }
    // SAFETY: as above.
    unsafe {
        std::ptr::addr_of_mut!((*contexts).arrays).write_unaligned(arrays);
        std::ptr::addr_of_mut!((*contexts).apu).write_unaligned(addresses);
    }
    *allocated = Some(arrays.map(|p| p as usize));
    let mut xma = XMA.write().unwrap_or_else(|e| e.into_inner());
    *xma = Xma::new(arrays[4] as usize, counts[4] as usize);
    S_OK
}

pub extern "system" fn AcpHalReleaseShapeContexts() -> HRESULT {
    match lock(&CONTEXTS).take() {
        Some(arrays) => {
            *XMA.write().unwrap_or_else(|e| e.into_inner()) = Xma::EMPTY;
            arrays.iter().for_each(|&p| heap_free(p as *mut u8));
            S_OK
        }
        None => E_FAIL,
    }
}

// The XMA decoder.
//
// An XMA context (16 words in the shared context array) names up to two
// input buffers of 2 KiB packets, a ring of 256-byte output blocks the
// hardware fills with 16-bit PCM, and the read offset the title advances
// by command. Words and bit fields, as titles write them:
// 0: input 0 size in packets (0-11), loop count (12-19, 255 forever),
//    valid inputs (20-21), output size in blocks (22-26), write block
//    (27-31, hardware);
// 1: input 1 size (0-11), loop end subframe (12-13), loop start subframes
//    to skip (17-19), subframes to skip at the start (24-26), sample rate
//    (27-28: 24, 32, 44.1, 48 kHz), stereo (29), output writable (31);
// 2: read position in bits (0-25), error status (26-30), error (31);
// 3: loop start in bits (0-25); 4: loop end in bits (0-25), current input
//    (31); 5, 6: input addresses; 7: output address; 8: overlap buffer;
//    9: read block (0-4).
// Titles read back only the write block, "writable" and the read block,
// and take whatever lies between read and write.
// shortcut: each enabled context decodes from a cold state and the overlap
// buffer is ignored (titles copy it between consecutive contexts of one
// voice); keep decoder state there if a title's seams turn out audible.
//
// Locks. The title sends its commands from its time-critical mixer thread,
// and on the console none of them waits for the decoder, which is
// hardware. Here the decoder shares the CPU with the title, and a lock
// it holds while it is preempted holds the mixer for as long (a waiter's
// priority is not passed on to the holder). So a context has two locks,
// each held over no more than it guards:
// - `ring`, over the ring's words that both sides write: the read block
//   and "writable" (set) by the read command, the write block and
//   "writable" (cleared) by the decoder. The decoder takes it once a
//   block, when the block's samples are in place, for those words alone.
//   A read command takes no other lock, so it never waits for decoding.
// - `voice`, over the decoding state. The decoder holds it for one output
//   block and then goes on to the next context (`Xma::round`), so enabling
//   or disabling a context waits for one block's decoding at most, and
//   when many rings are empty at once (after a load) every voice has its
//   first block before any has its second.
// Where both are held, `voice` is taken first.

use vint_formats::xma;

const ENABLE_XMA: u32 = 5;
const ENABLE_XMAS: u32 = 6;
const DISABLE_XMA: u32 = 7;
const DISABLE_XMAS: u32 = 8;
const ADVANCE_XMA_READ: u32 = 18;

const BLOCK_BYTES: usize = 256;
const SAMPLES_PER_BLOCK: usize = BLOCK_BYTES / 2;
/// Error status: the input ran out.
const INPUT_INVALID: u32 = 4;

struct Voice {
    decoder: Option<xma::Decoder>,
    /// One frame (or the final overlap), reused until the voice stops.
    pcm: Vec<i16>,
    cursor: usize,
    /// Samples per channel still to drop (start or loop subframe skips).
    skip: usize,
    ended: bool,
    trace: Trace,
}

/// What a voice did, for the debug log when it is disabled.
struct Trace {
    since: Instant,
    /// Samples per channel written to the ring.
    produced: usize,
    frames: u32,
    bad_frames: u32,
    /// The loudest sample written.
    peak: i16,
    /// Milliseconds after enabling when the input ran out.
    ended_ms: Option<u128>,
    /// TEMPORARY (phone audio): the stall line was written for this voice.
    stall_said: bool,
}

/// What the title took from a context's ring since it was enabled, for
/// the debug log: blocks (command 18), how often, and how often less than
/// the whole ring.
#[derive(Clone, Copy, Default)]
struct Taken {
    blocks: usize,
    takes: u32,
    partial_takes: u32,
    #[cfg(feature = "diagnostics")]
    empty_since: Option<Instant>,
}

/// A context's state on our side, under its two locks (the text above).
#[derive(Default)]
struct Slot {
    /// `Some` while the context is enabled.
    voice: Mutex<Option<Voice>>,
    /// Held over every write of the ring's shared words.
    ring: Mutex<Taken>,
}

/// One bit per slot. Commands publish newly runnable voices even while
/// the decoder is filling other rings. Only the decoder takes work.
#[derive(Default)]
struct Group {
    enabled: AtomicU64,
    ready: AtomicU64,
}

struct Xma {
    /// Host address of the context array.
    array: usize,
    /// One entry per context.
    slots: Vec<Slot>,
    groups: Vec<Group>,
}

impl Xma {
    const EMPTY: Xma = Xma {
        array: 0,
        slots: Vec::new(),
        groups: Vec::new(),
    };

    fn new(array: usize, count: usize) -> Self {
        Self {
            array,
            slots: (0..count).map(|_| Slot::default()).collect(),
            groups: (0..count.div_ceil(64)).map(|_| Group::default()).collect(),
        }
    }

    fn group(&self, index: u32) -> (&Group, u64) {
        (&self.groups[index as usize / 64], 1 << (index % 64))
    }

    /// True when the caller needs to wake the decoder.
    fn request(&self, index: u32) -> bool {
        let (group, bit) = self.group(index);
        group.ready.fetch_or(bit, Ordering::Release) & bit == 0
    }
}

/// `m`'s guard for a command of the title's; a diagnostics build keeps the
/// longest wait for one (the report's line).
fn lock_for_command<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    #[cfg(feature = "diagnostics")]
    let at = Instant::now();
    let guard = lock(m);
    #[cfg(feature = "diagnostics")]
    count::WAIT_US.fetch_max(at.elapsed().as_micros() as u64, Ordering::Relaxed);
    guard
}

/// Counts for the diagnostics report's line.
#[cfg(feature = "diagnostics")]
mod count {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    pub(super) static ENABLES: AtomicU64 = AtomicU64::new(0);
    pub(super) static DISABLES: AtomicU64 = AtomicU64::new(0);
    pub(super) static READS: AtomicU64 = AtomicU64::new(0);
    /// Read commands that left a ring empty while its context had input.
    pub(super) static DRAINED: AtomicU64 = AtomicU64::new(0);
    /// From a read draining a live ring until the next block is published.
    pub(super) static REFILLS: AtomicU64 = AtomicU64::new(0);
    pub(super) static REFILL_US: AtomicU64 = AtomicU64::new(0);
    /// The longest wait of a command for a context's lock.
    pub(super) static WAIT_US: AtomicU64 = AtomicU64::new(0);
    /// The decoder's longest pass, and its longest rest between two passes
    /// after one that found contexts enabled.
    pub(super) static PASS_US: AtomicU64 = AtomicU64::new(0);
    pub(super) static REST_US: AtomicU64 = AtomicU64::new(0);
    /// Contexts enabled at the decoder's last pass.
    pub(super) static ACTIVE: AtomicU64 = AtomicU64::new(0);

    /// The report's line (`vint_gpu::on_report`); none while no context is
    /// enabled and no command came.
    pub(super) fn report() {
        let [
            enables,
            disables,
            reads,
            drained,
            wait,
            pass,
            rest,
            refills,
            refill_us,
        ] = [
            &ENABLES, &DISABLES, &READS, &DRAINED, &WAIT_US, &PASS_US, &REST_US, &REFILLS,
            &REFILL_US,
        ]
        .map(|n| n.swap(0, Relaxed));
        let active = ACTIVE.load(Relaxed);
        if active + enables + disables + reads + refills == 0 {
            return;
        }
        tracing::debug!(
            refills,
            max_refill_us = refill_us,
            "XMA since the last line: {active} contexts enabled at the decoder's last pass; the title's commands: \
             {enables} enables, {disables} disables, {reads} reads, the longest wait of one for a context's lock \
             {wait} us; {drained} reads left a ring empty whose context had input (the title took all that was \
             decoded); the decoder's longest round {pass} us, its longest rest between rounds with contexts enabled \
             {rest} us (2000 asked)"
        );
    }
}

/// Written only when the context arrays are allocated or released.
static XMA: RwLock<Xma> = RwLock::new(Xma::EMPTY);

fn xma() -> RwLockReadGuard<'static, Xma> {
    XMA.read().unwrap_or_else(|e| e.into_inner())
}

/// A context's words in title memory.
#[derive(Clone, Copy)]
struct Context(*mut u32);

impl Context {
    fn get(self, word: usize) -> u32 {
        // SAFETY: naturally aligned words in the live context array. The
        // mixer and decoder both inspect flags outside the ring lock.
        unsafe { AtomicU32::from_ptr(self.0.add(word)) }.load(Ordering::Acquire)
    }

    fn set(self, word: usize, value: u32) {
        // SAFETY: as above.
        unsafe { AtomicU32::from_ptr(self.0.add(word)) }.store(value, Ordering::Release)
    }

    fn field(self, word: usize, shift: u32, bits: u32) -> u32 {
        (self.get(word) >> shift) & ((1 << bits) - 1)
    }

    fn set_field(self, word: usize, shift: u32, bits: u32, value: u32) {
        let mask = ((1u32 << bits) - 1) << shift;
        self.set(word, (self.get(word) & !mask) | ((value << shift) & mask));
    }

    fn channels(self) -> usize {
        1 + self.field(1, 29, 1) as usize
    }
}

impl Xma {
    fn context(&self, index: u32) -> Option<Context> {
        ((index as usize) < self.slots.len() && self.array != 0)
            .then(|| Context((self.array + index as usize * 64) as *mut u32))
    }

    fn enable(&self, index: u32) -> bool {
        let Some(context) = self.context(index) else {
            return false;
        };
        let slot = &self.slots[index as usize];
        let mut voice = lock_for_command(&slot.voice);
        context.set_field(2, 26, 6, 0);
        tracing::trace!(
            index,
            words = ?(0..10).map(|w| format!("{:08x}", context.get(w))).collect::<Vec<_>>(),
            "XMA voice: enabled"
        );
        *voice = Some(Voice {
            decoder: None,
            pcm: Vec::new(),
            cursor: 0,
            skip: context.field(1, 24, 3) as usize * xma::SUBFRAME_SAMPLES,
            ended: false,
            trace: Trace {
                since: Instant::now(),
                produced: 0,
                frames: 0,
                bad_frames: 0,
                peak: 0,
                ended_ms: None,
                stall_said: false,
            },
        });
        *lock(&slot.ring) = Taken::default();
        let (group, bit) = self.group(index);
        group.enabled.fetch_or(bit, Ordering::Release);
        drop(voice);
        #[cfg(feature = "diagnostics")]
        count::ENABLES.fetch_add(1, Ordering::Relaxed);
        self.request(index)
    }

    fn disable(&self, index: u32) {
        let Some(context) = self.context(index) else {
            return;
        };
        let slot = &self.slots[index as usize];
        let (voice, taken) = {
            let mut voice = lock_for_command(&slot.voice);
            let (group, bit) = self.group(index);
            group.enabled.fetch_and(!bit, Ordering::Release);
            (voice.take(), *lock(&slot.ring))
        };
        #[cfg(feature = "diagnostics")]
        count::DISABLES.fetch_add(1, Ordering::Relaxed);
        let Some(voice) = voice else {
            return;
        };
        let t = &voice.trace;
        // TEMPORARY (phone audio): a voice that decoded bad frames or wrote nothing but zeros.
        {
            static SAID: AtomicU32 = AtomicU32::new(0);
            if (t.bad_frames > 0 || t.peak == 0) && SAID.fetch_add(1, Ordering::Relaxed) < 200 {
                tracing::debug!(
                    index,
                    ms = t.since.elapsed().as_millis(),
                    produced = t.produced,
                    frames = t.frames,
                    bad_frames = t.bad_frames,
                    peak = t.peak,
                    input_ended_ms = ?t.ended_ms,
                    "XMA voice: disabled with bad frames or no sound"
                );
            }
        }
        tracing::trace!(
            index,
            ms = t.since.elapsed().as_millis(),
            produced = t.produced,
            taken = taken.blocks * SAMPLES_PER_BLOCK / context.channels(),
            takes = taken.takes,
            partial_takes = taken.partial_takes,
            frames = t.frames,
            bad_frames = t.bad_frames,
            peak = t.peak,
            input_ended_ms = ?t.ended_ms,
            read_bit = context.field(2, 0, 26),
            input_bits = context.field(0, 0, 12) * xma::PACKET_BYTES as u32 * 8,
            "XMA voice: disabled"
        );
    }

    /// Moves the title's read block on, which frees output space.
    fn advance_read(&self, index: u32, blocks: u32) -> bool {
        let Some(context) = self.context(index) else {
            return false;
        };
        // The decoder writes "writable" too, and its write block against
        // this read block.
        let mut taken = lock_for_command(&self.slots[index as usize].ring);
        let size = context.field(0, 22, 5).max(1);
        // The count is the title's: reduced first, so the sum stays small.
        let read = (context.field(9, 0, 5) + blocks % size) % size;
        context.set_field(9, 0, 5, read);
        if blocks > 0 {
            context.set_field(1, 31, 1, 1);
        }
        taken.blocks += blocks as usize;
        taken.takes += 1;
        taken.partial_takes += u32::from(blocks < size);
        #[cfg(feature = "diagnostics")]
        {
            count::READS.fetch_add(1, Ordering::Relaxed);
            // Empty (writable, and the write block at the read block) before the input ran out.
            if blocks > 0
                && context.field(1, 31, 1) == 1
                && context.field(0, 27, 5) == read
                && context.field(2, 31, 1) == 0
            {
                count::DRAINED.fetch_add(1, Ordering::Relaxed);
                taken.empty_since.get_or_insert_with(Instant::now);
            }
        }
        drop(taken);
        self.request(index)
    }

    /// One block per ready voice. A read just after its group's swap
    /// joins the next round even if another ring never fills. Recheck
    /// all enabled slots periodically for changes in shared title memory.
    fn round(&self, frame: &mut xma::Frame, sweep: bool) -> (u32, bool) {
        let start = Instant::now();
        let mut active = 0;
        let mut more = false;
        for (i, group) in self.groups.iter().enumerate() {
            let mut ready = group.ready.swap(0, Ordering::Acquire);
            let enabled = group.enabled.load(Ordering::Acquire);
            active += enabled.count_ones();
            if sweep {
                ready |= enabled;
            }
            let mut again = 0;
            while ready != 0 {
                let offset = ready.trailing_zeros();
                ready &= ready - 1;
                let index = i as u32 * 64 + offset;
                let slot = &self.slots[index as usize];
                let mut voice = lock(&slot.voice);
                if let Some(voice) = &mut *voice
                    && let Some(context) = self.context(index)
                    && step(index, context, voice, &slot.ring, frame)
                {
                    again |= 1 << offset;
                }
            }
            if again != 0 {
                // Never overwrite a read or enable that arrived mid-round.
                group.ready.fetch_or(again, Ordering::Release);
                more = true;
            }
        }
        let took = start.elapsed();
        if took.as_millis() >= 4 {
            tracing::debug!(active, ms = took.as_millis(), "XMA decoding: a slow pass");
        }
        #[cfg(feature = "diagnostics")]
        {
            count::PASS_US.fetch_max(took.as_micros() as u64, Ordering::Relaxed);
            count::ACTIVE.store(u64::from(active), Ordering::Relaxed);
        }
        (active, more)
    }
}

/// Write at most one block. Only ask for another round on progress
/// with room remaining. A read of a full ring queues its own request.
fn step(
    index: u32,
    context: Context,
    voice: &mut Voice,
    ring: &Mutex<Taken>,
    frame: &mut xma::Frame,
) -> bool {
    let size = context.field(0, 22, 5);
    if size == 0 {
        return false;
    }
    // TEMPORARY (phone audio): the title disables a context once it has taken the samples it
    // expects (`aud_xma_voice_update`); one whose input is used up and that stays enabled was
    // given fewer than that, and its voice never finishes.
    let t = &mut voice.trace;
    if voice.ended
        && voice.cursor == voice.pcm.len()
        && !t.stall_said
        && t.ended_ms
            .is_some_and(|ended| t.since.elapsed().as_millis() > ended + 1000)
    {
        t.stall_said = true;
        tracing::debug!(
            index,
            produced = t.produced,
            taken = lock(ring).blocks * SAMPLES_PER_BLOCK / context.channels(),
            frames = t.frames,
            bad_frames = t.bad_frames,
            input_ended_ms = ?t.ended_ms,
            read_bit = context.field(2, 0, 26),
            input_bits = context.field(0, 0, 12) * xma::PACKET_BYTES as u32 * 8,
            "XMA voice: input used up and still enabled 1 s later (expected 0)"
        );
    }
    // Full. Only the decoder clears "writable", so room seen here without the ring's lock is
    // still there when the block is written.
    if context.field(1, 31, 1) == 0 {
        return false;
    }
    // Frames, skips, loop ends and the half-frame tail all land on whole
    // blocks, even in mono. A buffer switch or skip can yield no samples.
    const { assert!(xma::SUBFRAME_SAMPLES.is_multiple_of(SAMPLES_PER_BLOCK)) };
    for _ in 0..=16 {
        if voice.cursor < voice.pcm.len() {
            break;
        }
        voice.pcm.clear();
        voice.cursor = 0;
        if !decode(context, voice, frame) {
            return false;
        }
    }
    let Some(block) = voice.pcm[voice.cursor..].first_chunk::<SAMPLES_PER_BLOCK>() else {
        return false;
    };
    // The write block is the decoder's alone to move, and the title takes nothing past it:
    // the samples go in before the ring's lock.
    let write = context.field(0, 27, 5);
    if write >= size {
        return false;
    }
    let Some(address) = context.get(7).checked_add(write * BLOCK_BYTES as u32) else {
        return false;
    };
    let Some(out) = heap_bytes(address, BLOCK_BYTES) else {
        return false;
    };
    let mut peak = voice.trace.peak;
    for (pair, &sample) in out.as_chunks_mut::<2>().0.iter_mut().zip(block) {
        peak = peak.max(sample.saturating_abs());
        *pair = sample.to_le_bytes();
    }
    voice.trace.peak = peak;
    voice.cursor += SAMPLES_PER_BLOCK;
    voice.trace.produced += SAMPLES_PER_BLOCK / context.channels();
    let write = (write + 1) % size;
    let taken = lock(ring);
    context.set_field(0, 27, 5, write);
    let full = write == context.field(9, 0, 5);
    if full {
        // Full: nothing more until the title advances its read block.
        context.set_field(1, 31, 1, 0);
    }
    #[cfg(feature = "diagnostics")]
    let mut taken = taken;
    #[cfg(feature = "diagnostics")]
    let since = taken.empty_since.take();
    drop(taken);
    #[cfg(feature = "diagnostics")]
    if let Some(since) = since {
        count::REFILLS.fetch_add(1, Ordering::Relaxed);
        count::REFILL_US.fetch_max(since.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
    !full
}

/// Decodes the next frame of the current input into `voice.pcm`; false
/// when there is nothing left to decode.
fn decode(context: Context, voice: &mut Voice, frame: &mut xma::Frame) -> bool {
    if voice.ended {
        return false;
    }
    let channels = context.channels();
    let mut current = context.field(4, 31, 1);
    let valid = context.field(0, 20, 2);
    if valid & (1 << current) == 0 {
        if valid & (1 << (1 - current)) == 0 {
            // Out of input: the overlap tail, then nothing.
            if let Some(decoder) = &mut voice.decoder {
                decoder.flush(&mut voice.pcm);
            }
            voice.ended = true;
            voice.trace.ended_ms = Some(voice.trace.since.elapsed().as_millis());
            context.set_field(2, 26, 5, INPUT_INVALID);
            context.set_field(2, 31, 1, 1);
            return !voice.pcm.is_empty();
        }
        current = 1 - current;
        context.set_field(4, 31, 1, current);
        context.set_field(2, 0, 26, 0);
    }
    let (address, packets) = match current {
        0 => (context.get(5), context.field(0, 0, 12)),
        _ => (context.get(6), context.field(1, 0, 12)),
    };
    let Some(data) = heap_bytes(address & !0x7ff, packets as usize * xma::PACKET_BYTES) else {
        context.set_field(0, 20 + current, 1, 0);
        return true;
    };
    let mut at = context.field(2, 0, 26) as usize;
    if at < 32 {
        at = 32 + xma::packet(data, 0).map_or(0, |p| p.first_frame_bit as usize);
    }
    let Some(()) = xma::read_frame_into(data, at, frame) else {
        // This input is used up.
        context.set_field(0, 20 + current, 1, 0);
        return true;
    };
    let decoder = voice.decoder.get_or_insert_with(|| {
        const RATES: [u32; 4] = [24_000, 32_000, 44_100, 48_000];
        xma::Decoder::new(channels, RATES[context.field(1, 27, 2) as usize])
    });
    let pcm = &mut voice.pcm;
    voice.trace.frames += 1;
    if let Err(e) = decoder.decode(&frame.data, frame.bits, pcm) {
        voice.trace.bad_frames += 1;
        if voice.trace.bad_frames <= 2 {
            tracing::debug!(
                at,
                bits = frame.bits,
                head = ?&frame.data[..frame.data.len().min(8)],
                %e,
                "XMA frame: did not decode"
            );
        }
    }
    let mut next = frame.next.unwrap_or(0);
    let loops = context.field(0, 12, 8);
    let loop_end = context.field(4, 0, 26) as usize;
    let ends_loop = loop_end != 0
        && (frame.start == loop_end
            || (frame.start < loop_end && frame.next.is_none_or(|n| loop_end < n)));
    // The loop start's skip belongs to the next frame: this frame's own skip is used first.
    let mut next_skip = None;
    if loops > 0 && ends_loop {
        let keep = (context.field(1, 12, 2) as usize + 1) * xma::SUBFRAME_SAMPLES * channels;
        pcm.truncate(keep);
        next = context.field(3, 0, 26) as usize;
        next_skip = Some(context.field(1, 17, 3) as usize * xma::SUBFRAME_SAMPLES);
        if loops != 255 {
            context.set_field(0, 12, 8, loops - 1);
        }
    }
    let skip = (voice.skip * channels).min(pcm.len());
    voice.skip -= skip / channels;
    voice.cursor = skip;
    if let Some(skip) = next_skip {
        voice.skip = skip;
    }
    if next == 0 {
        context.set_field(0, 20 + current, 1, 0);
    }
    context.set_field(2, 0, 26, next as u32);
    true
}

/// Whether the sound threads go into Windows' class for sound threads
/// (`VINT_SOUND_THREADS=0`: no, every thread at the priority it had).
///
/// On the console the sound hardware and a core of its own keep the mixer on
/// time. Here the title's mixer, what paces it and our XMA decoder are a few
/// threads among dozens on cores that are all busy, and the title sets a dozen
/// of its own threads to the highest of the ordinary priorities. A mixer that
/// waits its turn for a core hands Windows its sound late, and the output stops
/// and starts every few milliseconds: a fast, rough stutter.
pub(crate) fn sound_threads() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("VINT_SOUND_THREADS").map_or(true, |v| v.trim() != "0"))
}

/// Puts the calling thread in Windows' class for sound threads ("Pro
/// Audio", which runs above every thread of a game); false if Windows
/// refused.
fn sound_class() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
        let mut index = 0u32;
        // SAFETY: a null-terminated name and an output for the task index.
        !unsafe { AvSetMmThreadCharacteristicsW(windows_sys::w!("Pro Audio"), &mut index) }
            .is_null()
    }
    #[cfg(not(windows))]
    false
}

thread_local! {
    static SOUND_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PACER: std::cell::Cell<Option<PacerSlot>> = const { std::cell::Cell::new(None) };
}

// Count live inferred clocks only. Failed Windows registrations and
// threads that have exited must leave room for later sound clocks.
struct PacerSlot(&'static AtomicU32);

impl PacerSlot {
    fn acquire(count: &'static AtomicU32) -> Option<Self> {
        let mut n = count.load(Ordering::Relaxed);
        while n < 3 {
            match count.compare_exchange_weak(n, n + 1, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => return Some(Self(count)),
                Err(current) => n = current,
            }
        }
        None
    }
}

impl Drop for PacerSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) fn register_pacer() -> bool {
    static PACERS: AtomicU32 = AtomicU32::new(0);
    try_pacer(&PACERS, sound_class)
}

fn try_pacer(count: &'static AtomicU32, register: impl FnOnce() -> bool) -> bool {
    if SOUND_THREAD.get() {
        return false;
    }
    let Some(slot) = PacerSlot::acquire(count) else {
        return false;
    };
    if !register() {
        return false;
    }
    SOUND_THREAD.set(true);
    PACER.set(Some(slot));
    true
}

/// The calling thread of the title works on its sound: it takes decoded
/// sound out of the rings (its mixer) or queues packets for the audio
/// decoder. From now on it runs in Windows' class for sound threads.
pub(crate) fn sound_thread_seen() {
    if SOUND_THREAD.replace(true) || !sound_threads() {
        return;
    }
    let class = sound_class();
    #[cfg(windows)]
    // SAFETY: the current thread's id.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    #[cfg(not(windows))]
    let thread = 0u32;
    tracing::info!(
        thread,
        class,
        "a thread of the title works on its sound: in Windows' class for sound threads"
    );
}

/// Keep zero-time yields, long waits and non-audio workers on the title's
/// original path. Only the mixer and identified clocks use this experiment.
pub(crate) fn wait_for_sound(ms: u32) -> bool {
    static TIMER: OnceLock<bool> = OnceLock::new();
    if !(1..=5).contains(&ms) || !SOUND_THREAD.get() || !sound_threads() {
        return false;
    }
    let precise = *TIMER.get_or_init(|| std::env::var("VINT_AUDIO_TIMER").is_ok_and(|v| v == "1"));
    #[cfg(feature = "diagnostics")]
    let began = Instant::now();
    let waited = wait_with_timer(ms, precise, vint_gpu::frame::high_resolution_wait);
    if !waited {
        // SAFETY: same non-alertable sleep requested by the title.
        unsafe { windows_sys::Win32::System::Threading::Sleep(ms) };
    }
    #[cfg(feature = "diagnostics")]
    clock_stats::record(ms, began.elapsed(), waited);
    true
}

fn wait_with_timer(ms: u32, precise: bool, wait: impl FnOnce(std::time::Duration) -> bool) -> bool {
    precise && wait(std::time::Duration::from_millis(u64::from(ms)))
}

#[cfg(feature = "diagnostics")]
mod clock_stats {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    static WAITS: AtomicU64 = AtomicU64::new(0);
    static PRECISE: AtomicU64 = AtomicU64::new(0);
    static LATE: AtomicU64 = AtomicU64::new(0);
    static TOTAL_US: AtomicU64 = AtomicU64::new(0);
    static MAX_US: AtomicU64 = AtomicU64::new(0);

    pub(super) fn record(ms: u32, elapsed: std::time::Duration, precise: bool) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| vint_gpu::on_report(report));
        let over = (elapsed.as_micros() as u64).saturating_sub(u64::from(ms) * 1000);
        WAITS.fetch_add(1, Relaxed);
        if precise {
            PRECISE.fetch_add(1, Relaxed);
        }
        if over >= 1000 {
            LATE.fetch_add(1, Relaxed);
        }
        TOTAL_US.fetch_add(over, Relaxed);
        MAX_US.fetch_max(over, Relaxed);
    }

    fn report() {
        let [waits, precise, late, total_over_us, max_over_us] =
            [&WAITS, &PRECISE, &LATE, &TOTAL_US, &MAX_US].map(|v| v.swap(0, Relaxed));
        if waits > 0 {
            tracing::debug!(
                waits,
                precise,
                late,
                total_over_us,
                max_over_us,
                "audio clock waits"
            );
        }
    }
}

/// Starts the decoding thread on the first enabled voice, and has it fill
/// rings now. Use the sound class and time-critical priority by default.
/// `VINT_SOUND_THREADS=0` leaves the worker above normal alongside GPU
/// helpers. An explicit `VINT_XMA_PRIORITY=<-2..2>` overrides both paths.
fn wake_decoder() {
    static DECODER: OnceLock<Option<std::thread::Thread>> = OnceLock::new();
    if let Some(thread) = DECODER.get_or_init(|| {
        let asked = std::env::var("VINT_XMA_PRIORITY")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok());
        let priority = asked.map_or(1, |p| p.clamp(-2, 2));
        // Not asked for: Windows' class for sound threads (`sound_threads`).
        let classed = asked.is_none() && sound_threads();
        tracing::info!(priority, classed, "XMA decoder: thread (VINT_XMA_PRIORITY)");
        std::thread::Builder::new()
            .name("vint XMA decoder".into())
            .spawn(move || {
                // Fading voices decode to denormal floats otherwise.
                super::placement::console_float_mode();
                #[cfg(windows)]
                if classed {
                    use windows_sys::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
                    };
                    let class = sound_class();
                    // SAFETY: this thread's own priority.
                    let set = unsafe {
                        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL)
                    } != 0;
                    tracing::info!(class, set, "XMA decoder: sound class, time critical");
                } else if priority != 0 {
                    use windows_sys::Win32::System::Threading::{
                        GetCurrentThread, SetThreadPriority,
                    };
                    // SAFETY: this thread's own priority.
                    unsafe { SetThreadPriority(GetCurrentThread(), priority) };
                }
                #[cfg(feature = "diagnostics")]
                vint_gpu::on_report(count::report);
                let mut scratch = xma::Frame::default();
                let interval = std::time::Duration::from_millis(2);
                let mut last_sweep = Instant::now();
                loop {
                    let sweep = last_sweep.elapsed() >= interval;
                    if sweep {
                        last_sweep = Instant::now();
                    }
                    // Release the context array between rounds, including
                    // when sustained reads keep the decoder busy.
                    let (active, more) = xma().round(&mut scratch, sweep);
                    if more {
                        continue;
                    }
                    #[cfg(feature = "diagnostics")]
                    let rested = Instant::now();
                    // Reads and enables wake us directly. With no voices
                    // there is no shared input to check on a timer.
                    if active == 0 {
                        std::thread::park();
                    } else {
                        std::thread::park_timeout(interval);
                    }
                    #[cfg(feature = "diagnostics")]
                    if active > 0 {
                        count::REST_US
                            .fetch_max(rested.elapsed().as_micros() as u64, Ordering::Relaxed);
                    }
                }
            })
            .inspect_err(|error| tracing::error!(%error, "XMA decoder thread could not start"))
            .ok()
            .map(|h| h.thread().clone())
    }) {
        thread.unpark();
    }
}

/// Runs an XMA command; false for one this does not know.
fn xma_command(command: u32, word: impl Fn(usize) -> Option<u32>) -> bool {
    let xma = xma();
    let mut wake = false;
    match command {
        ENABLE_XMA => wake = xma.enable(word(0).unwrap_or(u32::MAX)),
        DISABLE_XMA => xma.disable(word(0).unwrap_or(u32::MAX)),
        ENABLE_XMAS | DISABLE_XMAS => {
            for offset in 0..xma.slots.len().div_ceil(32) {
                let mut bits = word(offset).unwrap_or(0);
                while bits != 0 {
                    let i = offset as u32 * 32 + bits.trailing_zeros();
                    bits &= bits - 1;
                    match command {
                        ENABLE_XMAS => wake |= xma.enable(i),
                        _ => xma.disable(i),
                    }
                }
            }
        }
        ADVANCE_XMA_READ => {
            sound_thread_seen();
            wake = xma.advance_read(word(0).unwrap_or(u32::MAX), word(1).unwrap_or(0));
        }
        _ => return false,
    }
    drop(xma);
    if wake {
        wake_decoder();
    }
    true
}

#[cfg(test)]
mod tests;

// The audio coprocessor.

const LOAD_FLOWGRAPH: u32 = 1;
const REGISTER_MESSAGES: u32 = 2;
const UNREGISTER_MESSAGES: u32 = 3;

const FLOWGRAPH_COMPLETED: u32 = 0x02;
const COMMAND_COMPLETED: u32 = 0x10;
const DISCONNECTED: u32 = 0x80;

/// Audio frames of 128 samples at 48 kHz.
const FRAMES_PER_SECOND: u64 = 375;

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct Message {
    kind: u32,
    dropped: u32,
    usec: u32,
    data: [u8; 16],
}

struct State {
    connected: bool,
    /// Message kinds the title registered for.
    mask: u32,
    messages: VecDeque<Message>,
    /// Queue size given to `connect`.
    capacity: usize,
    /// Messages lost to a full queue since the last one queued.
    dropped: u32,
    since: Instant,
}

impl State {
    fn usec(&self) -> u64 {
        self.since.elapsed().as_micros() as u64
    }

    fn frame(&self) -> u32 {
        (self.usec() * FRAMES_PER_SECOND / 1_000_000) as u32
    }

    /// Queues a registered message; a full queue drops it and counts it in
    /// the next one that fits.
    fn post(&mut self, kind: u32, data: &[u8]) {
        if self.mask & kind == 0 {
            return;
        }
        if self.messages.len() >= self.capacity {
            self.dropped = self.dropped.saturating_add(1);
            tracing::trace!(
                kind,
                dropped = self.dropped,
                "audio coprocessor: message dropped"
            );
            return;
        }
        let mut message = Message {
            kind,
            dropped: std::mem::take(&mut self.dropped),
            usec: self.usec() as u32,
            data: [0; 16],
        };
        message.data[..data.len()].copy_from_slice(data);
        self.messages.push_back(message);
    }
}

/// The interface object: its method table, then our state.
#[repr(C)]
pub struct Acp {
    vtable: &'static AcpMethods,
    state: Mutex<State>,
}

#[repr(C)]
struct AcpMethods {
    connect: extern "system" fn(*mut Acp, u32, u32) -> HRESULT,
    disconnect: extern "system" fn(*mut Acp) -> HRESULT,
    submit: extern "system" fn(*mut Acp, u32, u64, u32, *const c_void, u32) -> HRESULT,
    pop_message: extern "system" fn(*mut Acp, *mut Message) -> bool,
    message_count: extern "system" fn(*mut Acp) -> u32,
    release: extern "system" fn(*mut Acp),
}

static ACP_METHODS: AcpMethods = AcpMethods {
    connect,
    disconnect,
    submit,
    pop_message,
    message_count,
    release,
};

fn state(this: *mut Acp) -> MutexGuard<'static, State> {
    // SAFETY: title code calls methods on the object `AcpHalCreate` made,
    // which lives until `release`.
    lock(unsafe { &(*this).state })
}

extern "system" fn connect(this: *mut Acp, commands: u32, messages: u32) -> HRESULT {
    if commands == 0 {
        return E_INVALIDARG;
    }
    let mut state = state(this);
    state.connected = true;
    state.capacity = messages as usize;
    S_OK
}

extern "system" fn disconnect(this: *mut Acp) -> HRESULT {
    let mut state = state(this);
    if !state.connected {
        return E_FAIL;
    }
    state.post(DISCONNECTED, &[]);
    state.connected = false;
    S_OK
}

/// Done at once: message registrations take effect, a flowgraph completes
/// unprocessed, a command with an id is acknowledged, and its notification
/// word is set.
extern "system" fn submit(
    this: *mut Acp,
    command: u32,
    id: u64,
    _frame: u32,
    data: *const c_void,
    notification: u32,
) -> HRESULT {
    static SEEN: AtomicU64 = AtomicU64::new(0);
    if command < 64
        && SEEN.load(Ordering::Relaxed) & 1 << command == 0
        && SEEN.fetch_or(1 << command, Ordering::Relaxed) & 1 << command == 0
    {
        tracing::debug!(command, "audio coprocessor: first command of this kind");
    }
    let word = |at: usize| -> Option<u32> {
        // SAFETY: the command's data starts with these u32 fields.
        (!data.is_null()).then(|| unsafe { data.cast::<u32>().add(at).read_unaligned() })
    };
    // The state's lock guards the registrations and the message queue,
    // which an XMA command does not touch, so it is not held across one:
    // the title's other calls on the object (its message reads) do not
    // wait behind a context's lock.
    match command {
        REGISTER_MESSAGES => {
            state(this).mask |= word(0).unwrap_or(0);
        }
        UNREGISTER_MESSAGES => {
            state(this).mask &= !word(0).unwrap_or(0);
        }
        LOAD_FLOWGRAPH => {
            let flowgraph = word(1).unwrap_or(0);
            state(this).post(FLOWGRAPH_COMPLETED, &flowgraph.to_le_bytes());
        }
        _ if xma_command(command, word) => {}
        // shortcut: context updates and the other SHAPE units' commands are
        // acknowledged but not carried out; add them when a title sends
        // them (each kind is logged once above).
        _ => {}
    }
    if id != 0 {
        let mut state = state(this);
        let mut done = [0u8; 16];
        done[..4].copy_from_slice(&command.to_le_bytes());
        done[4..12].copy_from_slice(&id.to_le_bytes());
        done[12..].copy_from_slice(&state.frame().to_le_bytes());
        state.post(COMMAND_COMPLETED, &done);
    }
    if notification != 0
        && let Some(word) = heap_unmap(notification)
    {
        // SAFETY: a u32 in a heap block, which the title reads as volatile.
        unsafe { word.cast::<u32>().write_volatile(1) };
    }
    S_OK
}

extern "system" fn pop_message(this: *mut Acp, out: *mut Message) -> bool {
    let Some(message) = state(this).messages.pop_front() else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the title passes room for one message.
        unsafe { out.write_unaligned(message) };
    }
    true
}

extern "system" fn message_count(this: *mut Acp) -> u32 {
    state(this).messages.len() as u32
}

extern "system" fn release(this: *mut Acp) {
    // SAFETY: made by `AcpHalCreate` with `Box::into_raw`; released once.
    drop(unsafe { Box::from_raw(this) });
}

pub extern "system" fn AcpHalCreate(out: *mut *mut Acp) -> HRESULT {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let acp = Box::new(Acp {
        vtable: &ACP_METHODS,
        state: Mutex::new(State {
            connected: false,
            mask: 0,
            messages: VecDeque::new(),
            capacity: 0,
            dropped: 0,
            since: Instant::now(),
        }),
    });
    // SAFETY: checked non-null.
    unsafe { out.write(Box::into_raw(acp)) };
    S_OK
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "audio",
        dlls: &["acphal.dll"],
        exports: vec![
            hle_export!(AcpHalAllocateShapeContexts),
            hle_export!(AcpHalReleaseShapeContexts),
            hle_export!(AcpHalCreate),
            hle_export!(ApuAlloc),
            hle_export!(ApuCreateHeap),
            hle_export!(ApuFree),
            hle_export!(ApuIsVirtualAddressValid),
            hle_export!(ApuMapApuAddress),
            hle_export!(ApuMapVirtualAddress),
        ],
    }
}
