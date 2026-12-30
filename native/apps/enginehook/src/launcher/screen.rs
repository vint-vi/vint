//! The main monitor, where the game opens its window, in real pixels.

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
use windows_sys::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};

/// Windows gives a program that is not aware of each monitor's scale smaller
/// numbers (a 5120x2880 screen at 200 % as 2560x1440): this thread asks as
/// one that is.
pub(super) fn main_monitor() -> Option<(u32, u32)> {
    // SAFETY: plain queries; the thread's awareness is put back.
    unsafe {
        let before = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let known = !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0;
        if !before.is_null() {
            SetThreadDpiAwarenessContext(before);
        }
        let r = info.rcMonitor;
        let size = (u32::try_from(r.right - r.left).ok()?, u32::try_from(r.bottom - r.top).ok()?);
        (known && size.0 > 0 && size.1 > 0).then_some(size)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_size_is_the_display_modes_own() {
        use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
        // SAFETY: a structure of the size it states; the main display.
        let mode = unsafe {
            let mut mode: DEVMODEW = std::mem::zeroed();
            mode.dmSize = size_of::<DEVMODEW>() as u16;
            (EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) != 0).then_some((mode.dmPelsWidth, mode.dmPelsHeight))
        };
        if let Some(mode) = mode {
            assert_eq!(super::main_monitor(), Some(mode));
        }
    }
}
