//! The block arena's commit: the arena is reserved whole, and memory is
//! committed when the engine's block allocator hands it out.
//!
//! No byte of the arena is touched before that call answered it. The hook runs
//! the engine's own state allocation, then commits the chunks of the range that
//! are not committed yet, before the address leaves the function. A chunk stays
//! committed until the teardown releases the arena: no decommit on a runtime
//! path.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, Value, hex};
use enginehook_telemetry::count;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};

use super::{ARENA_ALIGNMENT, stop_arena};

/// The commit step. One system call commits a chunk that serves every later
/// allocation in it.
pub const CHUNK: usize = ARENA_ALIGNMENT;
const WORDS: usize = 32;
/// The largest arena the chunk map covers (4 GiB; the engine's is 2,199 MiB).
pub const MAX_ARENA: usize = WORDS * 64 * CHUNK;

pub const TOO_LARGE: Refusal = Refusal::new("cpu-heap-block-arena-size");
pub const SECOND: Refusal = Refusal::new("cpu-heap-block-arena-second");
pub const OUTSIDE: Refusal = Refusal::new("cpu-heap-block-range-outside");
pub const COMMIT_REFUSED: Refusal = Refusal::new("cpu-heap-block-commit-refused");
const ALLOC_UNRESOLVED: Refusal = Refusal::new("cpu-heap-block-alloc-unresolved");

/// What the engine's state allocation answers when nothing fits.
const NO_ROOM: u64 = 0xFFFF_FFFF;

mod state_off {
    /// From the state the call passes back to its allocator (`lea rcx, [rbx+38h]`).
    pub const TO_ALLOCATOR: usize = 0x38;
    /// The allocator's arena base (`mov rcx, [rbx+20h]`).
    pub const BASE: usize = 0x20;
}

/// The committed chunks of one reserved arena. Written under the engine's own
/// allocator lock; the atomics only make the static shareable.
pub struct Committed {
    base: AtomicUsize,
    size: AtomicUsize,
    chunks: [AtomicU64; WORDS],
}

impl Committed {
    pub const fn new() -> Self {
        Self { base: AtomicUsize::new(0), size: AtomicUsize::new(0), chunks: [const { AtomicU64::new(0) }; WORDS] }
    }

    /// Whether an arena of `size` bytes can be tracked now.
    pub fn accepts(&self, size: usize) -> Result<(), Refusal> {
        if size > MAX_ARENA {
            return Err(TOO_LARGE);
        }
        if self.base.load(Ordering::Acquire) != 0 {
            return Err(SECOND);
        }
        Ok(())
    }

    /// Tracks the arena reserved at `base`, nothing committed.
    pub fn track(&self, base: usize, size: usize) {
        for word in &self.chunks {
            word.store(0, Ordering::Relaxed);
        }
        self.size.store(size, Ordering::Relaxed);
        self.base.store(base, Ordering::Release);
    }

    /// Forgets the arena at `base` (its memory was released).
    pub fn forget(&self, base: usize) {
        let _ = self.base.compare_exchange(base, 0, Ordering::AcqRel, Ordering::Relaxed);
    }

    /// Bytes committed in the arena at `base` (`None`: not this arena).
    pub fn committed_in(&self, base: usize, size: usize) -> Option<usize> {
        if base == 0 || base != self.base.load(Ordering::Acquire) {
            return None;
        }
        let chunks: usize = self.chunks.iter().map(|word| word.load(Ordering::Relaxed).count_ones() as usize).sum();
        Some((chunks * CHUNK).min(size))
    }

    fn holds(&self, chunk: usize) -> bool {
        self.chunks[chunk / 64].load(Ordering::Relaxed) >> (chunk % 64) & 1 != 0
    }

    /// Commits what `[offset, offset + len)` of the arena at `base` still
    /// lacks; answers the bytes newly committed (0: another arena's range,
    /// or committed before).
    #[inline]
    pub fn cover(&self, base: usize, offset: usize, len: usize) -> Result<usize, Refusal> {
        if base == 0 || base != self.base.load(Ordering::Acquire) {
            return Ok(0);
        }
        let size = self.size.load(Ordering::Relaxed);
        let end = offset.checked_add(len.max(1)).filter(|end| *end <= size).ok_or(OUTSIDE)?;
        let (first, last) = (offset / CHUNK, (end - 1) / CHUNK);
        if (first..=last).all(|chunk| self.holds(chunk)) {
            return Ok(0);
        }
        self.commit(base, size, first, last)
    }

    #[cold]
    fn commit(&self, base: usize, size: usize, first: usize, last: usize) -> Result<usize, Refusal> {
        let mut fresh = 0;
        for chunk in (first..=last).filter(|chunk| !self.holds(*chunk)) {
            let bytes = CHUNK.min(size - chunk * CHUNK);
            // SAFETY: a range inside the reservation this map tracks.
            let at = unsafe { VirtualAlloc((base + chunk * CHUNK) as *const c_void, bytes, MEM_COMMIT, PAGE_READWRITE) };
            if at.is_null() {
                return Err(COMMIT_REFUSED);
            }
            self.chunks[chunk / 64].fetch_or(1 << (chunk % 64), Ordering::Relaxed);
            fresh += bytes;
        }
        Ok(fresh)
    }
}

pub(super) static BLOCK_ARENA: Committed = Committed::new();

static STATE_ALLOC: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_state_alloc(function: usize) {
    STATE_ALLOC.store(function, Ordering::Release);
}

/// The state-allocation call of the engine's block allocator: the engine's
/// own answer, with the memory it names committed. An allocator over another
/// range (the ray-tracing node arena has one) passes through.
///
/// # Safety
/// `state` is the state at `+0x38` of a live block allocator, as the call
/// site passes it.
pub unsafe extern "system" fn block_state_alloc(state: *mut u8, size: u64, alignment: u64) -> u64 {
    let original = STATE_ALLOC.load(Ordering::Acquire);
    if original == 0 {
        stop_arena(ALLOC_UNRESOLVED, "block-alloc", &[("size", Value::U(size))]);
    }
    // SAFETY: the function the verified call row named, with the title's own
    // arguments; the state sits inside its allocator.
    let (offset, base) = unsafe {
        let original = std::mem::transmute::<usize, extern "system" fn(*mut u8, u64, u64) -> u64>(original);
        let offset = original(state, size, alignment);
        (offset, state.sub(state_off::TO_ALLOCATOR).add(state_off::BASE).cast::<usize>().read())
    };
    if offset == NO_ROOM {
        return offset;
    }
    match BLOCK_ARENA.cover(base, offset as usize, size as usize) {
        Ok(0) => {}
        Ok(_fresh) => count!(super::BLOCK_COMMIT, _fresh),
        Err(refusal) => stop_arena(
            refusal,
            "block-alloc",
            &[("base", hex(base as u64)), ("offset", hex(offset)), ("size", Value::U(size)), ("alignment", Value::U(alignment))],
        ),
    }
    offset
}
