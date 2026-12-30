//! Seam `create/cpu-heaps`: the engine's four CPU heap arenas in ordinary
//! Windows memory.
//!
//! The engine asks for each arena with a console allocation call (large
//! pages, console protect bits). The call site is redirected to
//! [`arena_alloc`], which checks the one shape the engine uses and answers
//! with `VirtualAlloc2(MEM_RESERVE|MEM_COMMIT, PAGE_READWRITE)`, 2 MiB
//! aligned. The nine teardown calls go to [`arena_free`]. Every other shape
//! is a named refusal and `STRICT STOP`; there is no fallback.
//!
//! Commit counts against the machine's limit whether a page is touched or
//! not. The block arena (slot 2, 2,199 MiB) is therefore only reserved here
//! and committed as its allocator hands memory out ([`on_demand`]). Slot 4,
//! which no recorded run used, is committed whole by its first block
//! ([`first_use`]). Slots 0 and 5 keep in-line block headers and are used from
//! the start: they stay committed whole.

mod first_use;
mod install;
mod on_demand;
#[cfg(test)]
mod tests;

use std::ffi::c_void;
use std::sync::Mutex;

use enginehook_contract::refusal::{Field, Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;
use windows_sys::Win32::System::Memory::{
    MEM_ADDRESS_REQUIREMENTS, MEM_COMMIT, MEM_EXTENDED_PARAMETER, MEM_RELEASE, MEM_RESERVE,
    MemExtendedParameterAddressRequirements, PAGE_READWRITE, VirtualAlloc2, VirtualFree,
};

pub use install::{ARENA_SITES, install, install_table};
pub use install::audit;
pub(crate) use install::far_jump;

/// The seam id: sites, refusals and counters carry it.
pub const SEAM: &str = "create/cpu-heaps";

enginehook_telemetry::counters! {
    pub ALLOC = "cpu-heaps/alloc";
    pub FREE = "cpu-heaps/free";
    // Bytes of the block arena committed for an allocation (units).
    pub BLOCK_COMMIT = "cpu-heaps/block-commit";
    // Bytes of the waiting heap committed by its first block (units).
    pub FIRST_USE_COMMIT = "cpu-heaps/first-use-commit";
}

/// `MEM_LARGE_PAGES | MEM_COMMIT | MEM_RESERVE`: the only type the engine passes.
pub const ENGINE_TYPE: u32 = 0x2000_3000;
/// The engine's 4th argument at the arena sites (slots 0, 4, 5 / slot 2).
pub const ENGINE_FLAGS: [u32; 2] = [0x183, 0x283];
/// The console protect value (low nibble `PAGE_READWRITE`) at slots 0, 4, 5 / slot 2.
pub const ENGINE_PROTECT: [u32; 2] = [0x22004, 0x2404];
/// What the teardown passes as the free type: `MEM_RELEASE`.
pub const ENGINE_FREE_TYPE: u32 = 0x8000;
/// Base alignment of every arena: 2 MiB.
pub const ARENA_ALIGNMENT: usize = 2 << 20;
/// Arena book entries in the engine (the teardown walks nine pairs).
pub const BOOK_ENTRIES: usize = 9;

const ADDRESS_HINT: Refusal = Refusal::new("cpu-heap-address-hint");
const UNEXPECTED_TYPE: Refusal = Refusal::new("cpu-heap-unexpected-type");
const UNEXPECTED_FLAGS: Refusal = Refusal::new("cpu-heap-unexpected-flags");
const UNEXPECTED_PROTECT: Refusal = Refusal::new("cpu-heap-unexpected-protect");
const ZERO_SIZE: Refusal = Refusal::new("cpu-heap-zero-size");
const OS_REFUSED: Refusal = Refusal::new("cpu-heap-os-refused");
const TABLE_FULL: Refusal = Refusal::new("cpu-heap-table-full");
const UNKNOWN_BASE: Refusal = Refusal::new("cpu-heap-unknown-base");
const UNEXPECTED_FREE: Refusal = Refusal::new("cpu-heap-unexpected-free");
const OS_RELEASE_FAILED: Refusal = Refusal::new("cpu-heap-os-release-failed");

/// The shape of one arena request, checked once. `Ok` means the request is
/// the engine's known call and can be answered natively.
pub fn validate(
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> Result<(), Refusal> {
    if addr != 0 {
        return Err(ADDRESS_HINT);
    }
    if type_ != ENGINE_TYPE {
        return Err(UNEXPECTED_TYPE);
    }
    if !ENGINE_FLAGS.contains(&flags) {
        return Err(UNEXPECTED_FLAGS);
    }
    if !ENGINE_PROTECT.contains(&protect) {
        return Err(UNEXPECTED_PROTECT);
    }
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    Ok(())
}

/// The shape of one teardown request.
pub fn validate_free(size: usize, type_: u32) -> Result<(), Refusal> {
    if size != 0 || type_ != ENGINE_FREE_TYPE {
        return Err(UNEXPECTED_FREE);
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Arena {
    base: usize,
    size: usize,
}

/// The arenas this seam handed out, served only to the teardown. Boot-time
/// only: four allocations and nine releases, nothing on a runtime path.
static ARENAS: Mutex<[Arena; BOOK_ENTRIES]> =
    Mutex::new([Arena { base: 0, size: 0 }; BOOK_ENTRIES]);

fn arenas_book() -> std::sync::MutexGuard<'static, [Arena; BOOK_ENTRIES]> {
    ARENAS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `(base, size)` of every booked arena, empty entries as `(0, 0)`. Read by
/// the telemetry build's address-space pass to name the arenas.
pub fn arenas() -> [(usize, usize); BOOK_ENTRIES] {
    (*arenas_book()).map(|arena| (arena.base, arena.size))
}

/// Bytes the booked arenas have committed: a whole arena its size, the block
/// arena what its allocator handed out, a waiting heap its first page. Read by
/// the telemetry build.
pub fn committed_bytes() -> usize {
    arenas()
        .into_iter()
        .map(|(base, size)| {
            on_demand::BLOCK_ARENA.committed_in(base, size).or_else(|| first_use::committed_in(base)).unwrap_or(size)
        })
        .sum()
}

/// When an arena's memory is committed (the site row states it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit {
    /// With the reservation: the engine's allocator writes headers anywhere.
    Whole,
    /// As the engine's block allocator hands ranges out ([`on_demand`]).
    OnAllocation,
    /// Whole, by the heap's first block ([`first_use`]).
    OnFirstUse,
}

/// [`os_reserve`] with the whole range committed.
pub(crate) fn os_alloc(size: usize) -> *mut c_void {
    os_reserve(size, MEM_RESERVE | MEM_COMMIT)
}

/// `VirtualAlloc2(kind, PAGE_READWRITE)` aligned to 2 MiB. Null is the OS
/// refusing.
fn os_reserve(size: usize, kind: u32) -> *mut c_void {
    let mut requirements = MEM_ADDRESS_REQUIREMENTS {
        LowestStartingAddress: std::ptr::null_mut(),
        HighestEndingAddress: std::ptr::null_mut(),
        Alignment: ARENA_ALIGNMENT,
    };
    let mut parameter = MEM_EXTENDED_PARAMETER::default();
    parameter.Anonymous1._bitfield = MemExtendedParameterAddressRequirements as u64;
    parameter.Anonymous2.Pointer = (&mut requirements as *mut MEM_ADDRESS_REQUIREMENTS).cast();
    // SAFETY: a fresh allocation in this process; the parameter block and the
    // requirements outlive the call.
    unsafe {
        VirtualAlloc2(
            std::ptr::null_mut(),
            std::ptr::null(),
            size,
            kind,
            PAGE_READWRITE,
            &mut parameter,
            1,
        )
    }
}

/// Allocates and books one arena. `Err` is the named refusal, nothing booked.
pub fn alloc(
    commit: Commit,
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> Result<*mut c_void, Refusal> {
    validate(addr, size, type_, flags, protect)?;
    let mut book = arenas_book();
    let Some(entry) = book.iter_mut().find(|entry| entry.base == 0) else {
        return Err(TABLE_FULL);
    };
    let base = match commit {
        Commit::Whole => os_alloc(size),
        Commit::OnAllocation => {
            on_demand::BLOCK_ARENA.accepts(size)?;
            os_reserve(size, MEM_RESERVE)
        }
        Commit::OnFirstUse => {
            first_use::accepts()?;
            os_reserve(size, MEM_RESERVE)
        }
    };
    if base.is_null() {
        return Err(OS_REFUSED);
    }
    match commit {
        Commit::Whole => {}
        Commit::OnAllocation => on_demand::BLOCK_ARENA.track(base as usize, size),
        Commit::OnFirstUse => first_use::track(base as usize, size)?,
    }
    *entry = Arena {
        base: base as usize,
        size,
    };
    count!(ALLOC, size);
    Ok(base)
}

/// Releases one arena the seam allocated. `Err` is the named refusal; the
/// entry is forgotten only after the OS released it.
pub fn release(base: usize, size: usize, type_: u32) -> Result<(), Refusal> {
    validate_free(size, type_)?;
    let mut book = arenas_book();
    let Some(entry) = book
        .iter_mut()
        .find(|entry| entry.base == base && base != 0)
    else {
        return Err(UNKNOWN_BASE);
    };
    // SAFETY: `base` is an allocation base this seam made and has not released.
    if unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) } == 0 {
        return Err(OS_RELEASE_FAILED);
    }
    on_demand::BLOCK_ARENA.forget(base);
    first_use::forget(base);
    count!(FREE, entry.size);
    *entry = Arena { base: 0, size: 0 };
    Ok(())
}

/// The call-site hook of arena site `N` (see [`ARENA_SITES`]): the engine's
/// `(lpAddress, size, type, flags, protect)` call answered natively. The site
/// index is a const generic so the boot log names the site without reading
/// the return address.
pub extern "system" fn arena_alloc<const N: usize>(
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> *mut c_void {
    let (rva, slot, commit) = install::arena_site(N);
    match alloc(commit, addr, size, type_, flags, protect) {
        Ok(base) => {
            tracing::info!(
                target: "enginehook::cpu_heaps",
                rva = format_args!("{rva:#x}"),
                slot,
                size,
                commit = ?commit,
                base = format_args!("{:#x}", base as usize),
                "cpu heap arena"
            );
            base
        }
        Err(refusal) => stop_arena(
            refusal,
            "alloc",
            &[
                ("site", Value::U(N as u64)),
                ("addr", hex(addr as u64)),
                ("size", Value::U(size as u64)),
                ("type", hex(u64::from(type_))),
                ("flags", hex(u64::from(flags))),
                ("protect", hex(u64::from(protect))),
            ],
        ),
    }
}

/// The arena stop with the call's own fields and the title chain from here.
#[cold]
#[inline(never)]
fn stop_arena(refusal: Refusal, op: &'static str, fields: &[Field<'_>]) -> ! {
    let frames = enginehook_seam::stack::title_chain_here(8);
    let mut all: Vec<Field<'_>> = Vec::with_capacity(fields.len() + 2);
    all.push(("op", Value::Name(op)));
    all.extend_from_slice(fields);
    all.push(("title_frames", Value::Show(&frames)));
    stop_with(SEAM, refusal, &all)
}

/// The teardown hook: `(base, 0, MEM_RELEASE)` answered with `VirtualFree`.
/// Returns nonzero on success, as the engine's `int3` check expects.
pub extern "system" fn arena_free(base: usize, size: usize, type_: u32) -> i32 {
    match release(base, size, type_) {
        Ok(()) => 1,
        Err(refusal) => stop_arena(
            refusal,
            "free",
            &[
                ("base", hex(base as u64)),
                ("size", Value::U(size as u64)),
                ("type", hex(u64::from(type_))),
            ],
        ),
    }
}

/// Bytes of the arenas currently booked (allocated and not yet released).
pub fn booked_bytes() -> usize {
    arenas_book().iter().map(|entry| entry.size).sum()
}
