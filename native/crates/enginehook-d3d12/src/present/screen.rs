//! What Windows says of a monitor: its size, its exact refresh rate, whether
//! HDR is on and its luminance. The one reader; who wants the game's monitor
//! takes the fact the watch keeps ([`super::monitor`]).
//!
//! - The rate is the display path's own fraction
//!   (`DISPLAYCONFIG_PATH_TARGET_INFO::refreshRate`), so 59.94 Hz is
//!   60000/1001: `EnumDisplaySettings` cuts it to 59. Only a session that
//!   has no display paths (a remote one) gives the mode's whole number.
//! - HDR: `IDXGIOutput6::GetDesc1` says
//!   whether it is on now (colour space ST 2084 / BT.2020) and gives the
//!   luminance, `DISPLAYCONFIG_SDR_WHITE_LEVEL` where Windows shows SDR white.
//!   Nothing is changed: a monitor whose HDR is off in Windows stays off.
//!
//! The main monitor is the one that holds the desktop's origin: the title's
//! window is made there. No device is opened.

use enginehook_contract::hdr::{REFERENCE_WHITE, Screen};
use enginehook_contract::monitor::{Monitor, Rate};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, POINT};
use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_OUTPUT_DESC1, IDXGIFactory4, IDXGIOutput6};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, MonitorFromWindow};
use windows::core::Interface;

/// What Windows says of one output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reported {
    pub size: (u32, u32),
    pub rate: Option<Rate>,
    /// `DXGI_OUTPUT_DESC1::ColorSpace`.
    pub color_space: i32,
    pub min_nits: f32,
    pub max_nits: f32,
    pub max_full_nits: f32,
    /// The SDR white level in nits, when Windows gave one.
    pub white_nits: Option<f32>,
}

impl Reported {
    /// The HDR screen of this report: `None` when HDR is not on (any colour
    /// space but ST 2084 / BT.2020) or the figures are not an HDR screen's.
    pub fn hdr(&self) -> Option<Screen> {
        if self.color_space != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020.0 {
            return None;
        }
        Screen::of(self.min_nits, self.max_nits, self.max_full_nits, self.white_nits.unwrap_or(REFERENCE_WHITE))
    }

    /// The shared fact of this report.
    pub fn monitor(&self) -> Monitor {
        Monitor { size: self.size, rate: self.rate, hdr: self.hdr() }
    }
}

/// `DISPLAYCONFIG_SDR_WHITE_LEVEL::SDRWhiteLevel` in nits: the value is in
/// thousandths of 80 nits.
pub fn white_nits(level: u32) -> f32 {
    level as f32 * 80.0 / 1000.0
}

/// The monitor `window` is on: the one with the largest part of it, else the
/// nearest one (a window not yet shown or off the desktop). `None` only on a
/// machine without a monitor.
pub fn of_window(window: HWND) -> Option<HMONITOR> {
    // SAFETY: a plain query; an invalid window answers the nearest monitor.
    Some(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }).filter(|monitor| !monitor.is_invalid())
}

/// The main monitor's report; `None` when Windows names no output there (a
/// session without a screen).
pub fn main_screen() -> Option<Reported> {
    // SAFETY: a plain query.
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    report(monitor)
}

/// Whether the main screen has HDR on in Windows now: the launcher offers
/// the `hdr` setting only then.
pub fn has_hdr() -> bool {
    main_screen().is_some_and(|reported| reported.hdr().is_some())
}

/// The report of `monitor`, `None` when no output of a card shows it.
pub fn report(monitor: HMONITOR) -> Option<Reported> {
    let (_, desc) = output(monitor)?;
    let at = desc.DesktopCoordinates;
    let side = |a: i32, b: i32| u32::try_from(b - a).unwrap_or(0);
    let (rate, white_nits) = path(&desc.DeviceName).unwrap_or((None, None));
    // A session without display paths (a remote one) still has a mode.
    let rate = rate.or_else(|| super::monitor::look(monitor).and_then(|mode| Rate::of(mode.hz, 1)));
    Some(Reported {
        size: (side(at.left, at.right), side(at.top, at.bottom)),
        rate,
        color_space: desc.ColorSpace.0,
        min_nits: desc.MinLuminance,
        max_nits: desc.MaxLuminance,
        max_full_nits: desc.MaxFullFrameLuminance,
        white_nits,
    })
}

/// The output that shows `monitor`, over every card. A DXGI factory lists the
/// outputs of the time it was made, so each question makes its own.
pub fn output(monitor: HMONITOR) -> Option<(IDXGIOutput6, DXGI_OUTPUT_DESC1)> {
    // SAFETY: DXGI calls on interfaces owned here; enumeration ends at the
    // first refusal (`DXGI_ERROR_NOT_FOUND`).
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        for adapter in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(adapter) else { break }; // card-check: allow(reads the outputs' descriptions, makes no device)
            for output in 0.. {
                let Ok(output) = adapter.EnumOutputs(output) else { break };
                let Ok(output) = output.cast::<IDXGIOutput6>() else { continue };
                let Ok(desc) = output.GetDesc1() else { continue };
                if desc.AttachedToDesktop.as_bool() && desc.Monitor == monitor {
                    return Some((output, desc));
                }
            }
        }
    }
    None
}

/// The refresh rate and the SDR white level of the display path whose source
/// is `device` (`\\.\DISPLAYn`, as DXGI names the output).
fn path(device: &[u16; 32]) -> Option<(Option<Rate>, Option<f32>)> {
    let (mut paths, mut modes) = (0u32, 0u32);
    // SAFETY: out counts; then buffers of those counts, which the call fills
    // and whose used lengths it writes back.
    let (path, used) = unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != ERROR_SUCCESS {
            return None;
        }
        let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path.as_mut_ptr(), &mut modes, mode.as_mut_ptr(), None) != ERROR_SUCCESS {
            return None;
        }
        (path, paths as usize)
    };
    for path in path.iter().take(used) {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        source.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        source.header.adapterId = path.sourceInfo.adapterId;
        source.header.id = path.sourceInfo.id;
        // SAFETY: a sized request packet of the kind its header names.
        if unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } != 0 || source.viewGdiDeviceName != *device {
            continue;
        }
        let rate = path.targetInfo.refreshRate;
        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
        white.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
        white.header.size = std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
        white.header.adapterId = path.targetInfo.adapterId;
        white.header.id = path.targetInfo.id;
        // SAFETY: as above.
        let read = unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0 && white.SDRWhiteLevel != 0;
        return Some((Rate::of(rate.Numerator, rate.Denominator), read.then(|| white_nits(white.SDRWhiteLevel))));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR: Reported = Reported { size: (3840, 2160), rate: Rate::of(120, 1), color_space: 12, min_nits: 0.01, max_nits: 1015.0, max_full_nits: 603.0, white_nits: Some(240.0) };

    #[test]
    fn a_screen_is_hdr_only_in_the_hdr10_colour_space() {
        let screen = HDR.hdr().expect("HDR is on");
        assert_eq!((screen.max_nits, screen.max_full_nits, screen.white_nits), (1015.0, 603.0, 240.0));
        // SDR (0), and an HDR-capable screen whose HDR is off in Windows,
        // report gamma 2.2 / BT.709 whatever their luminance.
        for color_space in [0, 1, 14, 17] {
            assert_eq!(Reported { color_space, ..HDR }.hdr(), None, "{color_space}");
        }
    }

    #[test]
    fn figures_that_are_no_hdr_screens_are_refused() {
        assert_eq!(Reported { max_nits: 0.0, ..HDR }.hdr(), None);
        assert_eq!(Reported { max_nits: f32::NAN, ..HDR }.hdr(), None);
        assert_eq!(Reported { min_nits: 300.0, ..HDR }.hdr(), None);
    }

    #[test]
    fn a_report_is_the_shared_fact() {
        let sdr = Reported { color_space: 0, ..HDR }.monitor();
        assert_eq!(sdr, Monitor { size: (3840, 2160), rate: Rate::of(120, 1), hdr: None });
        assert_eq!(HDR.monitor(), Monitor { hdr: HDR.hdr(), ..sdr });
    }

    #[test]
    fn the_white_is_windows_own_or_the_reference() {
        assert_eq!(white_nits(1000), 80.0);
        assert_eq!(white_nits(3000), 240.0);
        assert_eq!(Reported { white_nits: None, ..HDR }.hdr().unwrap().white_nits, 203.0);
    }
}
