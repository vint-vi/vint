//! The commit of an engine heap that may never be used (slot 4): the arena is
//! reserved whole, its first page is committed for the one free-block header
//! the constructor writes, and the rest is committed when the engine asks
//! that heap for its first block.
//!
//! The engine's heap writes block headers in line at any split point, so it
//! cannot be committed piece by piece without a step in every method. Its
//! first block can come only from method 0 (size, alignment); every other
//! method works on a block that already exists or reads the object. So this
//! one object starts with its own copy of the method table, whose method 0 is
//! [`first_allocation`]: it commits the arena, puts the engine's table back
//! and runs the engine's method. The other heaps, and this one from its second
//! block on, run the engine's code untouched.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, Value, hex};
use enginehook_telemetry::count;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};

use super::stop_arena;

/// What the constructor touches: one header of 32 bytes at the aligned base.
pub const FIRST_PAGE: usize = 4096;
/// The methods of the engine's table, and the pointer the compiler keeps
/// before them.
pub const METHODS: usize = 39;
const BEFORE: usize = 1;

pub const SECOND: Refusal = Refusal::new("cpu-heap-first-use-second-arena");
pub const COMMIT_REFUSED: Refusal = Refusal::new("cpu-heap-first-use-commit-refused");
pub const OTHER_TABLE: Refusal = Refusal::new("cpu-heap-first-use-method-table");
const UNRESOLVED: Refusal = Refusal::new("cpu-heap-first-use-unresolved");

type Construct = unsafe extern "system" fn(*mut usize, usize, usize) -> usize;
type Allocate = unsafe extern "system" fn(*mut usize, u64, u64) -> *mut c_void;

/// The engine's functions, set by `install` from the verified row before any
/// byte is patched.
static CONSTRUCT: AtomicUsize = AtomicUsize::new(0);
static ALLOCATE: AtomicUsize = AtomicUsize::new(0);
static ENGINE_TABLE: AtomicUsize = AtomicUsize::new(0);

/// The reserved arena still waiting for its first block (base 0: none), and
/// the heap object over it.
static BASE: AtomicUsize = AtomicUsize::new(0);
static SIZE: AtomicUsize = AtomicUsize::new(0);
/// This object's method table, written once before the object points at it.
static TABLE: [AtomicUsize; BEFORE + METHODS] = [const { AtomicUsize::new(0) }; BEFORE + METHODS];

pub(super) fn set_engine(construct: usize, allocate: usize, table: usize) {
    CONSTRUCT.store(construct, Ordering::Relaxed);
    ALLOCATE.store(allocate, Ordering::Relaxed);
    ENGINE_TABLE.store(table, Ordering::Release);
}

/// Whether an arena can wait for its first block now.
pub(super) fn accepts() -> Result<(), Refusal> {
    if BASE.load(Ordering::Acquire) != 0 { Err(SECOND) } else { Ok(()) }
}

fn commit(base: usize, bytes: usize) -> Result<(), Refusal> {
    // SAFETY: a range inside the reservation the caller made; committing a
    // committed page again changes nothing.
    let at = unsafe { VirtualAlloc(base as *const c_void, bytes, MEM_COMMIT, PAGE_READWRITE) };
    if at.is_null() { Err(COMMIT_REFUSED) } else { Ok(()) }
}

/// Takes the arena reserved at `base`: its first page is committed.
pub(super) fn track(base: usize, size: usize) -> Result<(), Refusal> {
    commit(base, FIRST_PAGE.min(size))?;
    SIZE.store(size, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    Ok(())
}

/// Forgets the arena at `base` (its memory was released).
pub(super) fn forget(base: usize) {
    let _ = BASE.compare_exchange(base, 0, Ordering::AcqRel, Ordering::Relaxed);
}

/// Bytes committed in the arena at `base` (`None`: not one that waits).
pub(super) fn committed_in(base: usize) -> Option<usize> {
    (base != 0 && base == BASE.load(Ordering::Acquire)).then(|| FIRST_PAGE.min(SIZE.load(Ordering::Relaxed)))
}

/// The call that constructs the heaps of slots 4 and 5: the engine's own
/// constructor, then the waiting arena's object gets its method table.
///
/// # Safety
/// `object` is the static heap object the call site passes, `arena` and
/// `size` its arena, on the single thread of the bring-up.
pub unsafe extern "system" fn construct(object: *mut usize, arena: usize, size: usize) -> usize {
    let original = CONSTRUCT.load(Ordering::Acquire);
    if original == 0 {
        stop_arena(UNRESOLVED, "construct", &[("object", hex(object as u64))]);
    }
    // SAFETY: the function the verified call row named, with its arguments.
    let answer = unsafe { std::mem::transmute::<usize, Construct>(original)(object, arena, size) };
    if arena != 0 && arena == BASE.load(Ordering::Acquire) {
        // SAFETY: the object the constructor just filled.
        unsafe { prepare(object, arena) };
    }
    answer
}

/// Gives the heap `object` over the waiting `arena` its own method table.
///
/// # Safety
/// `object` is a heap the engine's constructor just filled.
pub(super) unsafe fn prepare(object: *mut usize, arena: usize) {
    // SAFETY: the object the constructor just filled; its first word is
    // its method table.
    let table = unsafe { object.read() };
    let expected = ENGINE_TABLE.load(Ordering::Acquire);
    // SAFETY: read only when it is the engine's table named by the row.
    if table != expected || unsafe { (table as *const usize).read() } != ALLOCATE.load(Ordering::Relaxed) {
        stop_arena(
            OTHER_TABLE,
            "construct",
            &[("object", hex(object as u64)), ("arena", hex(arena as u64)), ("table", hex(table as u64)), ("expected", hex(expected as u64))],
        );
    }
    for (index, entry) in TABLE.iter().enumerate() {
        // SAFETY: the table's methods and the word before them, constant
        // data of the image.
        entry.store(unsafe { (table as *const usize).sub(BEFORE).add(index).read() }, Ordering::Relaxed);
    }
    TABLE[BEFORE].store(first_allocation as *const () as usize, Ordering::Release);
    // SAFETY: as the read above.
    unsafe { object.write(TABLE[BEFORE].as_ptr() as usize) };
}

/// Method 0 of the waiting heap: commits its arena, gives the object the
/// engine's method table back and runs the engine's method. Two threads may
/// both be here: each step may run twice.
///
/// # Safety
/// As the engine's method: `object` is the heap [`construct`] prepared.
pub unsafe extern "system" fn first_allocation(object: *mut usize, size: u64, alignment: u64) -> *mut c_void {
    let (base, bytes) = (BASE.load(Ordering::Acquire), SIZE.load(Ordering::Relaxed));
    if base != 0 {
        if let Err(refusal) = commit(base, bytes) {
            stop_arena(
                refusal,
                "first-allocation",
                &[("base", hex(base as u64)), ("arena", Value::U(bytes as u64)), ("size", Value::U(size)), ("alignment", Value::U(alignment))],
            );
        }
        if BASE.compare_exchange(base, 0, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            count!(super::FIRST_USE_COMMIT, bytes);
            tracing::info!(target: "enginehook::cpu_heaps", arena = bytes, size, alignment, "waiting cpu heap committed on its first block");
        }
    }
    // SAFETY: the object's first word is its method table; both values are
    // valid tables, and the engine's one has the method below at 0.
    unsafe { (*object.cast::<AtomicUsize>()).store(ENGINE_TABLE.load(Ordering::Acquire), Ordering::Release) };
    // SAFETY: the engine's method from the verified row, with its arguments.
    unsafe { std::mem::transmute::<usize, Allocate>(ALLOCATE.load(Ordering::Acquire))(object, size, alignment) }
}
