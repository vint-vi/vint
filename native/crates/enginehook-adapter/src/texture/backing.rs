//! The light-depth slot create states its window is backing only.
//!
//! The create seam sees that backing as a request window and cannot tell it from
//! content; this caller can. Its three call sites go to [`backing_create`], which
//! marks the thread, runs the engine's own function (the callee is the row's
//! verified `callee` field) and requires that exactly the one texture create under
//! it took the mark ([`take`]). The create then decodes the window as
//! `WindowRole::Backing`: its own GPU-only texture, no content.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_telemetry::count;

use super::record::WindowRole;
use super::{BACKING_NESTED, BACKING_NO_CREATE, NOT_INSTALLED};

/// The engine's function, decoded from the verified rows at install.
static CALLEE: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_callee(address: usize) {
    CALLEE.store(address, Ordering::Release);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    /// A caller seam stated the role of the next create's request `+0x10`.
    Armed(WindowRole),
    Taken,
}

thread_local! {
    static MARK: Cell<Mark> = const { Cell::new(Mark::None) };
}

/// The window role of the create running now on this thread: the role a
/// caller seam stated, once, for the create under its call
/// ([`backing_create`]: `Backing`; `super::plane`: `PlaneMemory`), else
/// `Content`.
pub fn take() -> WindowRole {
    MARK.with(|mark| match mark.get() {
        Mark::Armed(role) => {
            mark.set(Mark::Taken);
            match role {
                WindowRole::Backing | WindowRole::CopiedBacking | WindowRole::GpuCopied => count!(super::BACKING_APPLIED),
                WindowRole::PlaneMemory => count!(super::PLANE_APPLIED),
                WindowRole::Content => {}
            }
            role
        }
        _ => WindowRole::Content,
    })
}

/// Runs `body` under the backing mark ([`under_role`]).
pub(crate) fn under_mark<R>(body: impl FnOnce() -> R) -> Result<R, enginehook_contract::refusal::Refusal> {
    under_role(WindowRole::Backing, body)
}

/// Runs `body` with `role` stated for the one create under it; `Err` when it
/// is nested or no create took it.
pub(crate) fn under_role<R>(role: WindowRole, body: impl FnOnce() -> R) -> Result<R, enginehook_contract::refusal::Refusal> {
    if MARK.with(|mark| mark.get()) != Mark::None {
        return Err(BACKING_NESTED);
    }
    MARK.with(|mark| mark.set(Mark::Armed(role)));
    let out = body();
    let taken = MARK.with(|mark| mark.replace(Mark::None)) == Mark::Taken;
    if taken { Ok(out) } else { Err(BACKING_NO_CREATE) }
}

type Create = extern "system" fn(u64, u64, u64, u64, u64, u64, u64) -> u64;

/// The call-site hook of the three calls in an engine function: same seven
/// arguments, same return (the engine's texture holder).
pub extern "system" fn backing_create(
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
    a7: u64,
) -> u64 {
    slot_create(WindowRole::Backing, [a1, a2, a3, a4, a5, a6, a7])
}

/// The same call in an engine function, whose slots the title fills through
/// their UAV with one pass only, its own depth copy
/// (`WindowRole::CopiedBacking`).
pub extern "system" fn copied_backing_create(
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
    a7: u64,
) -> u64 {
    slot_create(WindowRole::CopiedBacking, [a1, a2, a3, a4, a5, a6, a7])
}

fn slot_create(role: WindowRole, [a1, a2, a3, a4, a5, a6, a7]: [u64; 7]) -> u64 {
    count!(super::BACKING_CALLS);
    let callee = CALLEE.load(Ordering::Acquire);
    if callee == 0 {
        super::call_sites::stop_located(NOT_INSTALLED, &[]);
    }
    // SAFETY: the address of the engine's function, verified against the rel32 of
    // every row before any byte was patched; same signature.
    let engine: Create = unsafe { std::mem::transmute::<usize, Create>(callee) };
    match under_role(role, || engine(a1, a2, a3, a4, a5, a6, a7)) {
        Ok(holder) => holder,
        Err(refusal) => super::call_sites::stop_located(refusal, &[]),
    }
}

/// The engine's `create_common` thunk, from the verified rows that call it
/// (backing-call rows on it, the Bink plane rows).
static CREATE_COMMON: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_create_common_thunk(address: usize) {
    CREATE_COMMON.store(address, Ordering::Release);
}

/// The engine's `create_common` thunk the rows verified (0 before install).
pub(super) fn create_common_thunk() -> usize {
    CREATE_COMMON.load(Ordering::Acquire)
}

type CreateCommon = extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

/// Runs the engine's `create_common` (ten arguments, the record or 0) with
/// `role` stated for the one texture create under it; a named stop when the
/// rows were not installed or no create took the statement.
#[allow(clippy::too_many_arguments)]
pub(super) fn create_common_as(role: WindowRole, a: [u64; 10]) -> u64 {
    let create = CREATE_COMMON.load(Ordering::Acquire);
    if create == 0 {
        super::call_sites::stop_located(NOT_INSTALLED, &[]);
    }
    // SAFETY: the address of the engine's `create_common` thunk, verified
    // against the rows' rel32 before any byte was patched; same signature.
    let engine: CreateCommon = unsafe { std::mem::transmute::<usize, CreateCommon>(create) };
    match under_role(role, || engine(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8], a[9])) {
        Ok(record) => record,
        Err(refusal) => super::call_sites::stop_located(refusal, &[]),
    }
}

/// A backing-call row on `create_common` itself: a caller that allocated fresh
/// memory and places a GPU-produced target on it.
#[allow(clippy::too_many_arguments)]
pub extern "system" fn backing_create_common(
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
    a7: u64,
    a8: u64,
    a9: u64,
    a10: u64,
) -> u64 {
    count!(super::BACKING_CALLS);
    create_common_as(WindowRole::Backing, [a1, a2, a3, a4, a5, a6, a7, a8, a9, a10])
}

/// The create of an engine function: a block-compressed texture on the block
/// asked for it, filled by GPU copies (`WindowRole::GpuCopied`).
#[allow(clippy::too_many_arguments)]
pub extern "system" fn gpu_copied_create_common(
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
    a7: u64,
    a8: u64,
    a9: u64,
    a10: u64,
) -> u64 {
    count!(super::BACKING_CALLS);
    create_common_as(WindowRole::GpuCopied, [a1, a2, a3, a4, a5, a6, a7, a8, a9, a10])
}

/// The engine's function, from the verified backing-call rows on it (0 before
/// install).
static TEXTURE_BACKING_CREATE: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_texture_backing_create(address: usize) {
    TEXTURE_BACKING_CREATE.store(address, Ordering::Release);
}

type TextureBackingCreate = extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

#[allow(clippy::too_many_arguments)]
pub extern "system" fn backing_texture_create(
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
    a7: u64,
    a8: u64,
    a9: u64,
) -> u64 {
    count!(super::BACKING_CALLS);
    let create = TEXTURE_BACKING_CREATE.load(Ordering::Acquire);
    if create == 0 {
        super::call_sites::stop_located(NOT_INSTALLED, &[]);
    }
    // SAFETY: the address of the engine's function, verified against the row's
    // rel32 before any byte was patched; same nine arguments.
    let engine: TextureBackingCreate = unsafe { std::mem::transmute::<usize, TextureBackingCreate>(create) };
    match under_mark(|| engine(a1, a2, a3, a4, a5, a6, a7, a8, a9)) {
        Ok(holder) => holder,
        Err(refusal) => super::call_sites::stop_located(refusal, &[]),
    }
}
