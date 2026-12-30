//! Seam `create/window`: the engine's own `ShowWindow` call, with the HWND
//! recorded on the way through.
//!
//! The HWND is kept nowhere else. The device seam needs it for the swap chain,
//! so the call is redirected to [`show_window`]: it records the HWND, then
//! calls the function the engine's own import slot holds, with the engine's
//! own arguments. That is the engine's code running unchanged (a trampoline of
//! its own OS call, not a fallback): the slot address is decoded from the site
//! row's instruction bytes, never a literal.
//!
//! A null HWND is `window-null`; a second, different HWND is
//! `window-second-hwnd` (one window, one chain).

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_telemetry::count;

use super::SEAM_WINDOW;

const NULL_WINDOW: Refusal = Refusal::new("window-null");
const SECOND_WINDOW: Refusal = Refusal::new("window-second-hwnd");
const IMPORT_UNRESOLVED: Refusal = Refusal::new("window-import-unresolved");

/// The one recorded HWND (0 = none yet).
pub struct Recorded(AtomicUsize);

impl Recorded {
    pub const fn new() -> Self {
        Recorded(AtomicUsize::new(0))
    }

    /// The recorded HWND.
    pub fn get(&self) -> Option<usize> {
        match self.0.load(Ordering::Acquire) {
            0 => None,
            hwnd => Some(hwnd),
        }
    }

    /// Records `hwnd` once. The same HWND again is accepted; another one, or
    /// null, is the named refusal.
    pub fn record(&self, hwnd: usize) -> Result<(), Refusal> {
        if hwnd == 0 {
            return Err(NULL_WINDOW);
        }
        match self
            .0
            .compare_exchange(0, hwnd, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => Ok(()),
            Err(current) if current == hwnd => Ok(()),
            Err(_) => Err(SECOND_WINDOW),
        }
    }
}

impl Default for Recorded {
    fn default() -> Self {
        Self::new()
    }
}

/// The process's recorded window.
pub static WINDOW: Recorded = Recorded::new();

/// Address of the engine's import slot of `ShowWindow`, set by `install`
/// from the row before any byte is patched.
static SHOW_SLOT: AtomicUsize = AtomicUsize::new(0);

/// The recorded HWND, if the hook has run.
pub fn recorded() -> Option<usize> {
    WINDOW.get()
}

pub(super) fn set_slot(address: usize) {
    SHOW_SLOT.store(address, Ordering::Release);
}

/// The RVA of the import slot a 6-byte `call [rip+disp32]` at `rva` reads, or
/// `None` when the bytes are not that instruction.
pub fn slot_rva(rva: usize, bytes: &[u8]) -> Option<usize> {
    if bytes.len() != 6 || bytes[..2] != [0xFF, 0x15] {
        return None;
    }
    let disp = i32::from_le_bytes(bytes[2..6].try_into().ok()?);
    usize::try_from(rva as i64 + 6 + i64::from(disp)).ok()
}

/// The hook: records the HWND, then runs the engine's own `ShowWindow`.
pub extern "system" fn show_window(hwnd: usize, command: i32) -> i32 {
    if let Err(refusal) = WINDOW.record(hwnd) {
        stop(SEAM_WINDOW, refusal);
    }
    count!(super::SHOW_CALLS);
    let slot = SHOW_SLOT.load(Ordering::Acquire);
    if slot == 0 {
        stop(SEAM_WINDOW, IMPORT_UNRESOLVED);
    }
    // SAFETY: `slot` is the engine's import slot inside the mapped image,
    // decoded from the verified call instruction; the loader filled it before
    // the title runs.
    let target = unsafe { (slot as *const usize).read() };
    if target == 0 {
        stop(SEAM_WINDOW, IMPORT_UNRESOLVED);
    }
    // SAFETY: the slot holds the address of the imported `ShowWindow`, whose
    // signature is `BOOL(HWND, int)`.
    let original: extern "system" fn(usize, i32) -> i32 =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize, i32) -> i32>(target) };
    original(hwnd, command)
}
