//! The host query behind [`crate::model::InternalResolution::offered`]: the
//! main monitor's size, in real pixels. The main monitor is the one the
//! title's window is made on.

/// The main monitor's current mode, `None` when Windows gives none. The mode
/// is in real pixels whatever the Windows scaling, unlike the desktop metrics
/// of a process that has not declared itself DPI aware.
#[cfg(windows)]
pub fn pixels() -> Option<(u32, u32)> {
    use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
    let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: a null name is the main display; `mode` is a sized DEVMODEW.
    let read = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut mode) };
    (read != 0 && mode.dmPelsWidth > 0 && mode.dmPelsHeight > 0).then_some((mode.dmPelsWidth, mode.dmPelsHeight))
}

#[cfg(not(windows))]
pub fn pixels() -> Option<(u32, u32)> {
    None
}
