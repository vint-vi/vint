//! The light grid's cell volume: a texture the caller states the CPU writes
//! every frame.
//!
//! The row's hook states that for the one create under its call (the
//! engine's own `create_common`), and the decode books a CPU-written
//! texture: a DEFAULT texture plus the upload staging the lock hands out,
//! copied at the unlock (`texture::lock`, `CpuSide::Write`).
//!
//! The engine's one barrier on such a volume is its consumer's (state 5 to 259,
//! `UNORDERED_ACCESS -> SHADER_RESOURCE`); the host texture rests in `COMMON`
//! and that barrier is translated.

use std::cell::Cell;

use enginehook_telemetry::count;

use super::{CPU_WRITTEN_NESTED, CPU_WRITTEN_NO_CREATE, NOT_INSTALLED};

thread_local! {
    /// `Some(false)`: stated, not taken yet; `Some(true)`: taken.
    static STATED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether the create running now on this thread is the one a CPU-written
/// call stated. Taken once.
pub fn take() -> bool {
    STATED.with(|stated| match stated.get() {
        Some(false) => {
            stated.set(Some(true));
            count!(super::CPU_WRITTEN_APPLIED);
            true
        }
        _ => false,
    })
}

/// Runs `body` with the statement armed for the one create under it.
pub(crate) fn under_statement<R>(body: impl FnOnce() -> R) -> Result<R, enginehook_contract::refusal::Refusal> {
    if STATED.with(|stated| stated.get()).is_some() {
        return Err(CPU_WRITTEN_NESTED);
    }
    STATED.with(|stated| stated.set(Some(false)));
    let out = body();
    let taken = STATED.with(|stated| stated.replace(None)) == Some(true);
    if taken { Ok(out) } else { Err(CPU_WRITTEN_NO_CREATE) }
}

type CreateCommon = extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

/// The call-site hook of the engine's `call create_common`: same ten
/// arguments, same return (the engine's record or 0).
#[allow(clippy::too_many_arguments)]
pub extern "system" fn cpu_written_create_common(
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
    count!(super::CPU_WRITTEN_CALLS);
    let create = super::backing::create_common_thunk();
    if create == 0 {
        super::call_sites::stop_located(NOT_INSTALLED, &[]);
    }
    // SAFETY: the address of the engine's `create_common` thunk, verified
    // against the row's rel32 before any byte was patched; same signature.
    let engine: CreateCommon = unsafe { std::mem::transmute::<usize, CreateCommon>(create) };
    match under_statement(|| engine(a1, a2, a3, a4, a5, a6, a7, a8, a9, a10)) {
        Ok(record) => record,
        Err(refusal) => super::call_sites::stop_located(refusal, &[]),
    }
}
