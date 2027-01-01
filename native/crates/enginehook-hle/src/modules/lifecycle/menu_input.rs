//! The title window's messages while the F10 menu is open: the mouse is the
//! menu's, and the title sees none of it. Letting go of a key or a button still reaches the title, so
//! nothing it held before stays held.

use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_settings::hub;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

/// One step of the wheel (`WHEEL_DELTA`).
const NOTCH: f32 = 120.0;

/// What a message is to the open menu.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Take {
    /// The pointer is at this place of the client.
    Move(i32, i32),
    /// The left button went down there.
    Press(i32, i32),
    /// The wheel turned by so many steps.
    Wheel(f32),
    /// The left button went up, or the mouse was taken away: the title sees
    /// it too.
    Release,
    /// Input that is nothing to the menu and not the title's either.
    Swallow,
    /// Raw input: the system wants it back.
    Raw,
}

/// `None`: not input, or a key or button let go.
pub(super) fn take(message: u32, wparam: WPARAM, lparam: LPARAM, to_front: bool) -> Option<Take> {
    let (x, y) = super::client_xy(lparam);
    Some(match message {
        wm::WM_MOUSEMOVE => Take::Move(x, y),
        // The click that brings the window to the front presses nothing.
        wm::WM_LBUTTONDOWN | wm::WM_LBUTTONDBLCLK if !to_front => Take::Press(x, y),
        wm::WM_MOUSEWHEEL => Take::Wheel(f32::from((wparam >> 16) as u16 as i16) / NOTCH),
        wm::WM_LBUTTONUP | wm::WM_CAPTURECHANGED | wm::WM_KILLFOCUS => Take::Release,
        wm::WM_INPUT => Take::Raw,
        wm::WM_LBUTTONDOWN | wm::WM_LBUTTONDBLCLK
        | wm::WM_RBUTTONDOWN | wm::WM_RBUTTONDBLCLK
        | wm::WM_MBUTTONDOWN | wm::WM_MBUTTONDBLCLK
        | wm::WM_XBUTTONDOWN | wm::WM_XBUTTONDBLCLK
        | wm::WM_MOUSEHWHEEL | wm::WM_KEYDOWN | wm::WM_CHAR => Take::Swallow,
        _ => return None,
    })
}

/// VINT, 2027-01-01. The answer to give the system for input that is nobody's:
/// the main menu waits for the pipelines. What lets go reaches the title.
pub(super) fn keep(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, to_front: bool) -> Option<LRESULT> {
    match take(message, wparam, lparam, to_front)? {
        Take::Release => None,
        Take::Raw => Some(unsafe { wm::DefWindowProcW(hwnd, message, wparam, lparam) }),
        Take::Move(..) | Take::Press(..) | Take::Wheel(_) | Take::Swallow => Some(0),
    }
}

/// Hands a message to the open menu; the answer to give the system when the
/// title must not see it.
pub(super) fn hand(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, to_front: bool) -> Option<LRESULT> {
    let share = |x: i32, y: i32| {
        let (w, h) = super::client_size(hwnd)?;
        Some(((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32))
    };
    match take(message, wparam, lparam, to_front)? {
        Take::Move(x, y) => {
            if let Some(at) = share(x, y) {
                hub::pointer(at);
            }
        }
        Take::Press(x, y) => {
            // A press that closes the menu is not one for the title.
            super::super::gameinput::mute_held_mouse();
            // The scroll bar follows the mouse out of the window.
            unsafe { SetCapture(hwnd) };
            if let Some(at) = share(x, y) {
                hub::press(at);
            }
        }
        Take::Wheel(notches) => hub::wheel(notches),
        Take::Release => {
            hub::release();
            return None;
        }
        Take::Swallow => {}
        Take::Raw => return Some(unsafe { wm::DefWindowProcW(hwnd, message, wparam, lparam) }),
    }
    Some(0)
}

/// The pointer comes free as the menu opens and is the title's again as it
/// closes. Runs with every message: one comparison while nothing changed.
pub(super) fn follow(hwnd: HWND) {
    static FREE: AtomicBool = AtomicBool::new(false);
    let open = hub::menu_open();
    if FREE.load(Ordering::Relaxed) == open {
        return;
    }
    if open {
        let held = super::captured_window();
        FREE.store(true, Ordering::Relaxed);
        super::capture_mouse(held, false);
    } else if unsafe { wm::GetForegroundWindow() } == hwnd {
        FREE.store(false, Ordering::Relaxed);
        super::capture_mouse(hwnd, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: LPARAM = (300 << 16) | 0xFFFE;

    #[test]
    fn the_open_menu_takes_the_mouse_and_the_keys_that_go_down() {
        assert_eq!(take(wm::WM_MOUSEMOVE, 0, AT, false), Some(Take::Move(-2, 300)), "left of the window while dragging");
        assert_eq!(take(wm::WM_LBUTTONDOWN, 0, AT, false), Some(Take::Press(-2, 300)));
        assert_eq!(take(wm::WM_LBUTTONDOWN, 0, AT, true), Some(Take::Swallow), "the click that activates the window");
        assert_eq!(take(wm::WM_MOUSEWHEEL, (-240i16 as u16 as usize) << 16, AT, false), Some(Take::Wheel(-2.0)));
        for message in [wm::WM_RBUTTONDOWN, wm::WM_MBUTTONDOWN, wm::WM_XBUTTONDOWN, wm::WM_KEYDOWN, wm::WM_CHAR] {
            assert_eq!(take(message, 0, 0, false), Some(Take::Swallow), "{message:#x}");
        }
        assert_eq!(take(wm::WM_INPUT, 0, 0, false), Some(Take::Raw));
    }

    #[test]
    fn letting_go_and_the_windows_own_messages_pass() {
        for message in [wm::WM_KEYUP, wm::WM_SYSKEYUP, wm::WM_SYSKEYDOWN, wm::WM_RBUTTONUP, wm::WM_CLOSE, wm::WM_SIZE, wm::WM_NCLBUTTONDOWN] {
            assert_eq!(take(message, 0, 0, false), None, "{message:#x}");
        }
        assert_eq!(take(wm::WM_LBUTTONUP, 0, 0, false), Some(Take::Release));
    }
}
