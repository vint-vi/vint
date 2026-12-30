// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
//! Keeps the shared fact of the game's monitor right
//! ([`enginehook_contract::monitor`]).
//!
//! A thread of its own looks at the window's monitor every [`LOOK`] and reads
//! it again when something moved: the window is on another monitor, the
//! display mode is another one, or DXGI says its list of outputs is old
//! (`IDXGIFactory1::IsCurrent`, which also turns when HDR is switched).
//! Microsoft's samples ask on `WM_DISPLAYCHANGE`, `WM_MOVE` and once a frame;
//! one look for all of them needs no list of which message Windows sends for
//! which change, and the frame pays nothing. A look is three small questions;
//! the reading, which lists the outputs and the display paths, runs only on a
//! change.
//!
//! A monitor that cannot be read (it is being plugged in or out) leaves the
//! fact as it was and is read at the next look.

use std::time::Duration;
use std::sync::atomic::{AtomicU64, Ordering};

// Encoded revision and Windows HDR status from a single monitor reading.
// Zero means that no reading is available yet. Only HDR lanes consult it.
static OUTPUT: AtomicU64 = AtomicU64::new(0);

pub(super) fn output() -> u64 {
    OUTPUT.load(Ordering::Acquire)
}

use enginehook_contract::monitor::publish;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIFactory4};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::PCWSTR;

use super::screen;

/// How often the watch looks.
pub const LOOK: Duration = Duration::from_millis(500);

/// Which monitor and in which mode: what a look compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Seen {
    monitor: isize,
    size: (u32, u32),
    /// Whole pictures a second.
    pub(super) hz: u32,
}

/// Reads the monitor `window` is on and makes it the fact, now: for the
/// start, where the title asks before the watch's first look. `false` when
/// Windows names none.
pub fn read(window: HWND) -> bool {
    let Some(reported) = screen::of_window(window).and_then(screen::report) else { return false };
    tell(&reported);
    true
}

/// The main monitor, for a program without a game window (the launcher).
pub fn read_main() -> bool {
    let Some(reported) = screen::main_screen() else { return false };
    tell(&reported);
    true
}

/// Starts the watch of `window`'s monitor. A thread the host refuses leaves
/// the fact as [`read`] made it, with a warning.
pub fn watch(window: HWND) {
    let window = window.0 as usize;
    let spawned = std::thread::Builder::new()
        .name("enginehook-monitor".into())
        .spawn(move || run(HWND(window as *mut core::ffi::c_void)));
    if let Err(error) = spawned {
        tracing::warn!(%error, "monitor: not watched; a change of monitor or refresh rate is not followed");
    }
}

fn tell(reported: &screen::Reported) {
    let monitor = reported.monitor();
    let Some(version) = publish(monitor) else { return };
    OUTPUT.store((version << 1) | u64::from(monitor.hdr.is_some()), Ordering::Release);
    tracing::info!(
        version,
        size = ?monitor.size,
        rate = %monitor.rate.map_or_else(|| "unknown".to_owned(), |rate| format!("{:.3} Hz ({}/{})", rate.hz(), rate.numerator, rate.denominator)),
        hdr = monitor.hdr.is_some(),
        "monitor: the game's monitor"
    );
}

fn run(window: HWND) {
    let mut factory = new_factory();
    let mut seen: Option<Seen> = None;
    loop {
        // SAFETY: `IsWindow` accepts any handle value.
        if !unsafe { IsWindow(Some(window)) }.as_bool() {
            return;
        }
        let now = screen::of_window(window).and_then(look);
        // SAFETY: a plain query on a live factory.
        let listed = factory.as_ref().is_some_and(|factory| unsafe { factory.IsCurrent() }.as_bool());
        if now.is_none() || now != seen || !listed {
            factory = new_factory();
            // Not read: `seen` stays empty and the next look reads again.
            seen = if read(window) { now } else { None };
        }
        std::thread::sleep(LOOK);
    }
}

fn new_factory() -> Option<IDXGIFactory4> {
    // SAFETY: makes one factory with no flags; the result is owned.
    unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.ok()
}

/// The display mode of `monitor` now.
pub(super) fn look(monitor: HMONITOR) -> Option<Seen> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: plain queries into live structures of the size they state; the
    // monitor's name is terminated.
    let read = unsafe {
        GetMonitorInfoW(monitor, (&raw mut info).cast()).as_bool()
            && EnumDisplaySettingsW(PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool()
    };
    read.then_some(Seen { monitor: monitor.0 as isize, size: (mode.dmPelsWidth, mode.dmPelsHeight), hz: mode.dmDisplayFrequency })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
    use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;

    /// On a machine with a monitor: the look and the reading agree on it.
    #[test]
    fn the_desktops_monitor_is_read_as_it_is_seen() {
        // As the game's process is: without it Windows answers sizes divided by
        // the desktop's scale.
        // SAFETY: changes this test's own thread only.
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        // SAFETY: a query with no arguments.
        let desktop = unsafe { GetDesktopWindow() };
        let Some(monitor) = screen::of_window(desktop) else { return };
        let Some(reported) = screen::report(monitor) else { return };
        let seen = look(monitor).expect("a monitor with an output has a mode");
        assert_eq!(seen.size, reported.size);
        if let Some(rate) = reported.rate {
            // Windows cuts or rounds the whole number; never more than one off.
            assert!((rate.hz() - f64::from(seen.hz)).abs() <= 1.0, "{rate:?} against {}", seen.hz);
        }
        assert!(read(desktop));
        assert_eq!(enginehook_contract::monitor::now(), Some(reported.monitor()));
    }
}
