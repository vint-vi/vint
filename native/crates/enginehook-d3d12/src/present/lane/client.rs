//! The window's client extent, as the window's own `WM_SIZE` reports it.
//!
//! The chain's images are the window's client size. A PC title follows its window through `WM_SIZE`;
//! the window procedure here is the engine's, so the lane watches the
//! message instead of asking the window every frame: one thread hook
//! (`WH_CALLWNDPROCRET`) on the window's own thread sees every `WM_SIZE` sent
//! to the window (`SetWindowPos`, a user drag, the borderless toggle, a DPI
//! move) after the window procedure ran, and stores the new client extent in
//! one atomic. The present reads that atomic: one load per present, no
//! Win32 call, no lock.
//!
//! The hook runs only for messages sent to the window's thread; for every
//! message other than this window's `WM_SIZE` it is a compare and
//! `CallNextHookEx`. A minimised window reports `0 x 0`, which is not stored
//! (the chain keeps its size). That the title window (the first watched) is
//! minimised or shown again is told to the pacer
//! ([`crate::present::pacer::set_window_minimised`]): the same message is
//! the only notice of it, a flip-model chain's present does not say it.
//!
//! A window whose thread cannot be read is `present-window-thread`; a hook
//! the host refuses is `present-window-watch`. Nothing is guessed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetWindowThreadProcessId, SetWindowsHookExW, UnhookWindowsHookEx,
    CWPRETSTRUCT, HC_ACTION, HHOOK, IsIconic, SIZE_MINIMIZED, WH_CALLWNDPROCRET, WM_SIZE,
};

use crate::error::{Error, Result, Step};

/// Every watched window and its extent slot. Read by the hook only on a
/// `WM_SIZE` (rare), never by the present.
static WATCHED: Mutex<Vec<(usize, Arc<AtomicU64>)>> = Mutex::new(Vec::new());

/// The title window (the first one watched).
fn window() -> Option<HWND> {
    let watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
    watched.first().map(|(hwnd, _)| HWND(*hwnd as *mut core::ffi::c_void))
}

/// The dots per inch Windows scales the title window's monitor by (96 is
/// 100 %). For the performance panel's worker: a system call.
pub fn window_dpi() -> Option<u32> {
    // SAFETY: a plain query; a window that is gone answers 0.
    Some(unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(window()?) }).filter(|&dpi| dpi != 0)
}

/// `width` in the low half, `height` in the high half; 0 = no extent.
pub fn pack(width: u32, height: u32) -> u64 {
    u64::from(width) | (u64::from(height) << 32)
}

/// The extent a slot holds, or `None` for a zero one.
pub fn unpack(value: u64) -> Option<(u32, u32)> {
    let (width, height) = (value as u32, (value >> 32) as u32);
    (width != 0 && height != 0).then_some((width, height))
}

/// The client extent a `WM_SIZE` carries (`LOWORD`/`HIWORD` of `lParam`),
/// or `None` for a minimised (zero) one.
pub fn size_message_extent(lparam: isize) -> Option<(u32, u32)> {
    let bits = lparam as usize;
    let (width, height) = ((bits & 0xFFFF) as u32, ((bits >> 16) & 0xFFFF) as u32);
    (width != 0 && height != 0).then_some((width, height))
}

/// Whether a `WM_SIZE` says the window was minimised (its `wParam`): every
/// other kind (restored, maximised, shown or hidden by another window's
/// zoom) leaves or keeps it not minimised.
pub fn size_message_minimised(wparam: usize) -> bool {
    wparam == SIZE_MINIMIZED as usize
}

fn refuse(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Present, shape }
}

/// One window's watch: the hook and the extent slot (module doc).
pub struct ClientWatch {
    hook: HHOOK,
    slot: Arc<AtomicU64>,
}

// SAFETY: the hook handle is a process-wide user handle; the slot is atomic.
unsafe impl Send for ClientWatch {}
// SAFETY: as above; `&self` only loads the atomic.
unsafe impl Sync for ClientWatch {}

impl ClientWatch {
    /// Watches `hwnd`'s `WM_SIZE` from now on. The slot starts empty; the
    /// caller seeds it with the extent it measured ([`ClientWatch::seed`]),
    /// after the hook is in place so no resize falls between the two.
    pub fn install(hwnd: HWND) -> Result<Self> {
        // SAFETY: a plain query; an invalid window answers 0.
        let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
        if thread == 0 {
            return Err(refuse("present-window-thread"));
        }
        let slot = Arc::new(AtomicU64::new(0));
        let title = {
            let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
            watched.push((hwnd.0 as usize, Arc::clone(&slot)));
            watched.len() == 1
        };
        // SAFETY: a thread hook of this process (null module, the window's
        // thread); `after_message` is this module's procedure and stays
        // valid for the process.
        let hook = unsafe { SetWindowsHookExW(WH_CALLWNDPROCRET, Some(after_message), None, thread) };
        match hook {
            Ok(hook) => {
                if title {
                    // The state the watch begins in; every later change is a
                    // `WM_SIZE` the hook sees. Read after the hook is in
                    // place, so no change falls between the two.
                    // SAFETY: a plain query; a window that is gone answers 0.
                    crate::present::pacer::set_window_minimised(unsafe { IsIconic(hwnd) }.as_bool());
                }
                Ok(ClientWatch { hook, slot })
            }
            Err(_) => {
                forget(&slot);
                Err(refuse("present-window-watch"))
            }
        }
    }

    /// Seeds the slot with `extent` unless a `WM_SIZE` already wrote one.
    pub fn seed(&self, extent: (u32, u32)) {
        let _ = self.slot.compare_exchange(0, pack(extent.0, extent.1), Ordering::AcqRel, Ordering::Acquire);
    }

    /// The window's last nonzero client extent (one atomic load).
    pub fn extent(&self) -> Option<(u32, u32)> {
        unpack(self.slot.load(Ordering::Acquire))
    }
}

impl Drop for ClientWatch {
    fn drop(&mut self) {
        // SAFETY: the hook this value installed, removed once.
        let _ = unsafe { UnhookWindowsHookEx(self.hook) };
        forget(&self.slot);
    }
}

fn forget(slot: &Arc<AtomicU64>) {
    WATCHED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|(_, watched)| !Arc::ptr_eq(watched, slot));
}

/// The `WH_CALLWNDPROCRET` procedure: stores a watched window's `WM_SIZE`.
unsafe extern "system" fn after_message(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: for `HC_ACTION` the system passes a live `CWPRETSTRUCT`.
        let message = unsafe { &*(lparam.0 as *const CWPRETSTRUCT) };
        if message.message == WM_SIZE {
            let window = message.hwnd.0 as usize;
            let extent = size_message_extent(message.lParam.0);
            let watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
            if watched.first().is_some_and(|(title, _)| *title == window) {
                crate::present::pacer::set_window_minimised(size_message_minimised(message.wParam.0));
            }
            if let Some((width, height)) = extent {
                for (hwnd, slot) in watched.iter() {
                    if *hwnd == window {
                        slot.store(pack(width, height), Ordering::Release);
                    }
                }
            }
        }
        #[cfg(feature = "telemetry")]
        crate::present::screen_watch::message(message.hwnd, message.message, message.wParam.0);
    }
    // SAFETY: the chain's next procedure with the arguments as received.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
