//! Windowed <-> borderless fullscreen for the title's top-level window (F11,
//! Alt+Enter). Borderless only: the window becomes a frameless popup over the
//! monitor it is on, so the flip-model chain keeps tearing + VRR (no
//! exclusive mode). The chain follows the new client through the lane's
//! `WM_SIZE` watch and the compose puts the title's picture on it, unstretched;
//! the title's output
//! size is not touched.
//!
//! The state is pure ([`Modes::toggle`]); [`toggle`] applies its step with
//! Win32 and is the one way in and out: the keys and the launcher's "Start in
//! full screen" call it.

use std::sync::Mutex;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

/// A rect as (left, top, right, bottom), screen coordinates.
pub(super) type Rect = (i32, i32, i32, i32);

fn rect_of(r: RECT) -> Rect {
    (r.left, r.top, r.right, r.bottom)
}

/// F11.
pub(super) const VK_F11: usize = 0x7A;

/// The windowed shape saved on entry and given back on leave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Windowed {
    pub window: usize,
    pub style: u32,
    pub ex: u32,
    /// The restored (normal) window rect, screen coordinates.
    pub rect: Rect,
    /// The window was maximised when it entered.
    pub maximized: bool,
}

/// What the Win32 side does for one toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    /// Frameless popup with these styles over `area` (the monitor rect).
    Enter { style: u32, ex: u32, area: Rect },
    /// Back to the saved windowed shape.
    Leave(Windowed),
}

/// The one saved windowed shape (one title window per process).
#[derive(Default)]
pub(super) struct Modes {
    saved: Option<Windowed>,
}

impl Modes {
    pub const fn new() -> Self {
        Self { saved: None }
    }

    /// Fullscreen now for `window`.
    pub fn is_fullscreen(&self, window: usize) -> bool {
        self.saved.is_some_and(|s| s.window == window)
    }

    /// One toggle: leave when `window` is fullscreen, otherwise save `current`
    /// and enter over `area`.
    pub fn toggle(&mut self, current: Windowed, area: Rect) -> Step {
        if self.is_fullscreen(current.window) {
            if let Some(saved) = self.saved.take() {
                // Shown or hidden is the window's state now, not at entry: a
                // window that enters before its first show was saved hidden.
                let style = (saved.style & !wm::WS_VISIBLE) | (current.style & wm::WS_VISIBLE);
                return Step::Leave(Windowed { style, ..saved });
            }
        }
        self.saved = Some(current);
        let (style, ex) = borderless_style(current.style, current.ex);
        Step::Enter { style, ex, area }
    }
}

/// The frame bits off, popup on; maximised/minimised dropped (the popup is sized
/// by rect). The rest of the styles stays.
pub(super) fn borderless_style(style: u32, ex: u32) -> (u32, u32) {
    (
        (style & !(wm::WS_OVERLAPPEDWINDOW | wm::WS_MAXIMIZE | wm::WS_MINIMIZE)) | wm::WS_POPUP,
        ex & !(wm::WS_EX_CLIENTEDGE | wm::WS_EX_WINDOWEDGE | wm::WS_EX_DLGMODALFRAME | wm::WS_EX_STATICEDGE),
    )
}

/// F11 key-down or key-up (a held key's repeats included); the caller acts on
/// the first key-down only and swallows the rest.
pub(super) fn is_f11(message: u32, wparam: usize) -> bool {
    matches!(message, wm::WM_KEYDOWN | wm::WM_KEYUP | wm::WM_SYSKEYDOWN | wm::WM_SYSKEYUP) && wparam == VK_F11
}

static MODES: Mutex<Modes> = Mutex::new(Modes::new());

fn modes() -> std::sync::MutexGuard<'static, Modes> {
    MODES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The window's current windowed shape.
unsafe fn current(hwnd: HWND) -> Option<Windowed> {
    unsafe {
        let mut placement: wm::WINDOWPLACEMENT = std::mem::zeroed();
        placement.length = size_of::<wm::WINDOWPLACEMENT>() as u32;
        if wm::GetWindowPlacement(hwnd, &mut placement) == 0 {
            return None;
        }
        let style = wm::GetWindowLongW(hwnd, wm::GWL_STYLE) as u32;
        Some(Windowed {
            window: hwnd as usize,
            style,
            ex: wm::GetWindowLongW(hwnd, wm::GWL_EXSTYLE) as u32,
            rect: rect_of(placement.rcNormalPosition),
            maximized: style & wm::WS_MAXIMIZE != 0,
        })
    }
}

/// The whole monitor the window is on, taskbar included.
fn monitor_area(hwnd: HWND) -> Option<Rect> {
    use windows_sys::Win32::Graphics::Gdi as gdi;
    unsafe {
        let mut info: gdi::MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<gdi::MONITORINFO>() as u32;
        let monitor = gdi::MonitorFromWindow(hwnd, gdi::MONITOR_DEFAULTTONEAREST);
        (!monitor.is_null() && gdi::GetMonitorInfoW(monitor, &mut info) != 0).then(|| rect_of(info.rcMonitor))
    }
}

/// Windowed <-> full screen over the monitor the window is on.
pub(super) fn toggle(hwnd: HWND) {
    let Some(now) = (unsafe { current(hwnd) }) else { return };
    let mut modes = modes();
    let area = match monitor_area(hwnd) {
        Some(area) => area,
        // Leaving needs no monitor.
        None if modes.is_fullscreen(hwnd as usize) => now.rect,
        None => {
            tracing::warn!("fullscreen: the window's monitor could not be measured; staying windowed");
            return;
        }
    };
    let step = modes.toggle(now, area);
    // The window procedure runs inside `apply`.
    drop(modes);
    unsafe { apply(hwnd, step) };
}

/// The monitor changed its size or its place (`WM_DISPLAYCHANGE`): a window in
/// full screen covers all of it again.
pub(super) fn cover_again(hwnd: HWND) {
    if !modes().is_fullscreen(hwnd as usize) {
        return;
    }
    if let Some((left, top, right, bottom)) = monitor_area(hwnd) {
        unsafe {
            wm::SetWindowPos(hwnd, std::ptr::null_mut(), left, top, right - left, bottom - top,
                wm::SWP_NOZORDER | wm::SWP_NOOWNERZORDER | wm::SWP_NOACTIVATE);
        }
    }
}

unsafe fn apply(hwnd: HWND, step: Step) {
    unsafe {
        match step {
            Step::Enter { style, ex, area } => {
                wm::SetWindowLongW(hwnd, wm::GWL_STYLE, style as i32);
                wm::SetWindowLongW(hwnd, wm::GWL_EXSTYLE, ex as i32);
                let (left, top, right, bottom) = area;
                wm::SetWindowPos(hwnd, wm::HWND_TOP, left, top, right - left, bottom - top,
                    wm::SWP_FRAMECHANGED | wm::SWP_NOOWNERZORDER | wm::SWP_NOACTIVATE);
                tracing::info!(area = ?(left, top, right - left, bottom - top), "borderless fullscreen");
            }
            Step::Leave(saved) => {
                wm::SetWindowLongW(hwnd, wm::GWL_STYLE, (saved.style & !wm::WS_MAXIMIZE) as i32);
                wm::SetWindowLongW(hwnd, wm::GWL_EXSTYLE, saved.ex as i32);
                let (left, top, right, bottom) = saved.rect;
                wm::SetWindowPos(hwnd, std::ptr::null_mut(), left, top, right - left, bottom - top,
                    wm::SWP_FRAMECHANGED | wm::SWP_NOZORDER | wm::SWP_NOOWNERZORDER | wm::SWP_NOACTIVATE);
                if saved.maximized {
                    wm::ShowWindow(hwnd, wm::SW_MAXIMIZE);
                }
                tracing::info!(rect = ?(left, top, right - left, bottom - top), "windowed");
            }
        }
    }
}

#[cfg(test)]
#[path = "window_mode_tests.rs"]
mod tests;
