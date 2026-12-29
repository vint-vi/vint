//! HDR10 presentation (`VINT_HDR=1`): queries the host display's HDR luminance
//! via `IDXGIOutput6::GetDesc1` for `XDisplayTryEnableHdrMode` and configures
//! the swap chain color space (`DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`).
//!
//! The title states each presented plane's colour space; [`plane_space`] reads
//! it. Told HDR, the title presents its SDR interface first and its HDR scene
//! second, so `crate::host` swaps them and `crate::planes` composes both in
//! linear light: PQ or scRGB becomes PQ for the HDR10 chain, and an SDR plane
//! is placed at paper white. Native PQ can pass through unchanged.
//!
//! The output follows the display the window is on ([`Follow`]): Windows HDR
//! switched, the window moved, or another display made the main one changes
//! the chain's colour space and the target of the display transform.
//!
//! Ported from a GPL-3.0-or-later project.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
    DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_OUTPUT_DESC1, DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT,
    IDXGIFactory1, IDXGIOutput6, IDXGISwapChain3,
};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::core::Interface;

pub(crate) mod tone;

static HDR_ACTIVE: AtomicBool = AtomicBool::new(false);

/// A plane colour space the title's present call did not give us (or one we
/// could not read).
pub const UNKNOWN_SPACE: u32 = u32::MAX;

/// How a presented plane is read, in the plane pass's numeric codes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Space {
    /// Gamma 2.2 on Rec.709 primaries (SDR).
    Gamma22 = 0,
    /// Linear light on Rec.709 primaries, 1.0 = 80 nits (scRGB).
    Linear709 = 1,
    /// PQ on Rec.2020 primaries (HDR10).
    Pq2020 = 2,
    /// Linear light on Rec.709 primaries, 1.0 = paper white. What a sampler
    /// hands back for an sRGB view the hardware has already decoded.
    LinearPaper = 3,
    StudioPq2020 = 4,
    StudioGamma22 = 5,
}

/// What the plane pass writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Out {
    /// PQ on Rec.2020 primaries, for the HDR10 swap chain.
    Pq = 1,
    /// Gamma 2.2 on Rec.709 primaries, for an SDR swap chain: the way down
    /// for a title told HDR when the output is not HDR10.
    Sdr = 2,
}

/// A display's HDR luminance in nits: minimum, maximum and full-frame maximum.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Display {
    pub min_nits: f32,
    pub max_nits: f32,
    pub max_full_frame_nits: f32,
}

impl Display {
    fn from_nits([min_nits, max_nits, max_full_frame_nits]: [f32; 3]) -> Display {
        Display {
            min_nits,
            max_nits,
            max_full_frame_nits,
        }
    }
}

// The title chooses its source planes at startup. Keep that contract
// separate from the live, display-dependent output policy.
struct Control {
    launch: f32,
    bits: AtomicU32,
}

impl Control {
    fn new(value: f32) -> Self {
        Self {
            launch: value,
            bits: AtomicU32::new(value.to_bits()),
        }
    }

    fn get(&self) -> f32 {
        f32::from_bits(self.bits.load(Ordering::Relaxed))
    }

    fn set(&self, value: Option<f64>) {
        let n = value
            .map(|v| v as f32)
            .filter(|v| v.is_finite())
            .unwrap_or(self.launch);
        self.bits.store(n.to_bits(), Ordering::Relaxed);
    }
}

fn launch_nits(key: &str, default: f32) -> Control {
    Control::new(
        std::env::var(key)
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite())
            .unwrap_or(default),
    )
}

fn asked_on(value: &str) -> bool {
    value.trim() == "1"
}

static MODE: LazyLock<Control> = LazyLock::new(|| {
    let v = std::env::var("VINT_HDR").unwrap_or_default();
    Control::new(if asked_on(&v) {
        1.0
    } else if v.trim().eq_ignore_ascii_case("auto") {
        2.0
    } else {
        0.0
    })
});
static PEAK: LazyLock<Control> = LazyLock::new(|| launch_nits("VINT_HDR_MAX_NITS", 0.0));
static GAME: LazyLock<Control> = LazyLock::new(|| launch_nits("VINT_HDR_GAME_NITS", 203.0));
static UI: LazyLock<Control> = LazyLock::new(|| launch_nits("VINT_HDR_PAPER_WHITE", 203.0));
static MAPPER: LazyLock<Control> = LazyLock::new(|| {
    Control::new(mapper_named(&std::env::var("VINT_HDR_TONEMAP").unwrap_or_default()) as f32)
});
/// The window's display. 0 until [`Follow`] has read it.
static DISPLAY_PEAK: AtomicU32 = AtomicU32::new(0);
static DISPLAY_GAMUT: Mutex<Option<tone::Gamut>> = Mutex::new(None);
/// The title was told HDR and the output is SDR.
static SDR_FALLBACK: AtomicBool = AtomicBool::new(false);
static DISPLAY_CHANGED: AtomicBool = AtomicBool::new(false);

/// `hdr_tonemap`'s number for its text, with the names of earlier builds.
fn mapper_named(name: &str) -> u32 {
    match name.trim().to_ascii_lowercase().as_str() {
        "vanilla plus" | "aces" => 1,
        "photopic" | "renodx" | "renodrt" => 2,
        "psychov" => 3,
        "neutral" => 5,
        _ => 0,
    }
}

pub fn ask_mode(value: Option<f64>) {
    MODE.set(value);
}
pub fn ask_peak(value: Option<f64>) {
    PEAK.set(value);
}
pub fn ask_game_white(value: Option<f64>) {
    GAME.set(value);
}
pub fn ask_ui_white(value: Option<f64>) {
    UI.set(value);
}
pub fn ask_mapper(value: Option<f64>) {
    MAPPER.set(value);
}

pub fn hdr_enabled() -> bool {
    MODE.get() != 0.0
}
pub fn hdr_active() -> bool {
    HDR_ACTIVE.load(Ordering::Relaxed)
}

fn target_peak(display: f32, manual: f32) -> f32 {
    if manual > 0.0 && manual.is_finite() {
        manual.clamp(200.0, 10000.0)
    } else {
        display
    }
}

fn peak() -> f32 {
    let mut display = f32::from_bits(DISPLAY_PEAK.load(Ordering::Relaxed));
    if display == 0.0 {
        display = display_info().map_or(1000.0, |d| d[1]);
    }
    target_peak(display, PEAK.get())
}

/// What the scene tone mappers read ([`tone`]).
fn tone_words() -> tone::Words {
    let peak = peak();
    let gamut = DISPLAY_GAMUT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .unwrap_or(tone::BT2020);
    let mapper = tone::usable(MAPPER.get() as u32);
    let mut words = [0.0; 12];
    words[0] = if tone::in_lut(mapper) {
        mapper as f32
    } else {
        0.0
    };
    words[1] = peak;
    // The SDR fallback reads the scene with white at 203 nits.
    words[2] = if SDR_FALLBACK.load(Ordering::Relaxed) {
        203f32.min(peak)
    } else {
        GAME.get().clamp(80.0, 500.0).min(peak)
    };
    words[3..].copy_from_slice(&gamut);
    words
}

pub fn paper_white() -> f32 {
    UI.get().clamp(80.0, 500.0).min(peak())
}

pub(crate) struct Mapping {
    pub mapper: u32,
    pub peak: f32,
    pub white: f32,
}

impl Mapping {
    fn new(mapper: u32, peak: f32, white: f32, source_peak: f32) -> Self {
        if tone::in_lut(mapper) {
            // The scene is already mapped to this display and white.
            return Self {
                mapper: 0,
                peak: 0.0,
                white: 203.0,
            };
        }
        let white = white.clamp(80.0, 500.0).min(peak);
        // Preserve original PQ codes when the game already targets this
        // display. Compress highlights if the window moved to a dimmer one.
        let native = mapper == 0 && white == 203.0 && peak == source_peak;
        Self {
            mapper: if mapper == 0 && peak < source_peak {
                5
            } else {
                mapper
            },
            peak: if native { 0.0 } else { peak },
            white,
        }
    }
}

pub(crate) fn mapping() -> Mapping {
    let source = display_info().map_or(0.0, |d| d[1]);
    let mapper = tone::usable(MAPPER.get() as u32);
    let mut mapping = Mapping::new(mapper, peak(), GAME.get(), source);
    // The title calibrated its own signal before the live EV offset.
    if mapping.peak == 0.0 && crate::planes::exposure_active() {
        mapping.peak = if tone::in_lut(mapper) {
            peak()
        } else {
            source
        };
    }
    mapping
}

pub fn status() -> String {
    if !hdr_active() {
        return vint_core::i18n::text(if hdr_enabled() {
            "status.hdr_wait"
        } else {
            "status.hdr_off"
        })
        .to_owned();
    }
    if !title_hdr() {
        return vint_core::i18n::text("status.hdr_sdr_source").to_owned();
    }
    format!("HDR10 · {:.0} nits · UI {:.0} nits", peak(), paper_white())
}

fn output_desc() -> Option<DXGI_OUTPUT_DESC1> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };
    let monitor = crate::host::hdr_window().map_or(HMONITOR::default(), |hwnd| unsafe {
        MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
    });
    output_for_monitor(&factory, monitor)
}

/// Host display HDR luminance `[min, max, max_full_frame]` in nits when
/// `VINT_HDR=1` and the Windows display is in HDR mode.
pub fn display_info() -> Option<[f32; 3]> {
    static INFO: OnceLock<Option<[f32; 3]>> = OnceLock::new();
    *INFO.get_or_init(|| {
        if !hdr_enabled() {
            return None;
        }
        let Some(d) = output_desc() else {
            tracing::warn!("HDR: could not query DXGI output; falling back to SDR");
            return None;
        };
        tracing::info!(
            color_space = d.ColorSpace.0,
            min_nits = d.MinLuminance,
            max_nits = d.MaxLuminance,
            max_full_nits = d.MaxFullFrameLuminance,
            "HDR display output queried via DXGI"
        );
        if d.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
            tracing::warn!(
                color_space = d.ColorSpace.0,
                "HDR: Windows display is not in HDR mode; falling back to SDR"
            );
            return None;
        }
        *DISPLAY_GAMUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(tone::gamut(&d));
        let display = luminances(&d);
        let max = target_peak(display.max_nits, PEAK.get());
        Some([display.min_nits, max, display.max_full_frame_nits.min(max)])
    })
}

/// The display that was read at the start, when it was in HDR: what the title
/// was told and what the first swap chain was set up for.
fn start_display() -> Option<Display> {
    display_info().map(Display::from_nits)
}

/// Whether the title was told HDR is on at the start.
pub fn title_hdr() -> bool {
    start_display().is_some()
}

fn luminances(desc: &DXGI_OUTPUT_DESC1) -> Display {
    let max = if desc.MaxLuminance.is_finite() && desc.MaxLuminance > 100.0 {
        desc.MaxLuminance.min(10000.0)
    } else {
        1000.0
    };
    let min = if desc.MinLuminance.is_finite() && desc.MinLuminance < 100.0 {
        desc.MinLuminance.clamp(0.0, max)
    } else {
        0.0
    };
    let full = if desc.MaxFullFrameLuminance.is_finite() && desc.MaxFullFrameLuminance > 0.0 {
        desc.MaxFullFrameLuminance.clamp(0.0, max)
    } else {
        max
    };
    Display {
        min_nits: min,
        max_nits: max,
        max_full_frame_nits: full,
    }
}

fn outputs(factory: &IDXGIFactory1) -> Vec<DXGI_OUTPUT_DESC1> {
    let mut found = Vec::new();
    let mut adapter_index = 0;
    // SAFETY: the factory is live for the whole walk.
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(adapter_index) } {
        adapter_index += 1;
        let mut output_index = 0;
        // SAFETY: the adapter is live for the whole walk.
        while let Ok(output) = unsafe { adapter.EnumOutputs(output_index) } {
            output_index += 1;
            let Ok(output6) = output.cast::<IDXGIOutput6>() else {
                continue;
            };
            // SAFETY: the output is live and the call fills a value we own.
            if let Ok(desc) = unsafe { output6.GetDesc1() } {
                found.push(desc);
            }
        }
    }
    found
}

/// The output that shows `monitor`, else the one at desktop (0,0), else the
/// first found.
fn output_for_monitor(factory: &IDXGIFactory1, monitor: HMONITOR) -> Option<DXGI_OUTPUT_DESC1> {
    select_output(outputs(factory), monitor)
}

fn select_output(found: Vec<DXGI_OUTPUT_DESC1>, monitor: HMONITOR) -> Option<DXGI_OUTPUT_DESC1> {
    let pick = found
        .iter()
        .position(|desc| !monitor.0.is_null() && desc.Monitor == monitor)
        .or_else(|| {
            found.iter().position(|desc| {
                let r = desc.DesktopCoordinates;
                r.left <= 0 && 0 < r.right && r.top <= 0 && 0 < r.bottom
            })
        })
        .or_else(|| (!found.is_empty()).then_some(0))?;
    found.into_iter().nth(pick)
}

/// How often the window's display is looked at, in presents.
const FOLLOW_EVERY: u32 = 32;

/// Follows the display the window is on, so Windows HDR being switched off,
/// the window moving to another monitor, or another display being made the
/// main one is noticed after the start.
#[derive(Default)]
pub struct Follow {
    requested: bool,
    monitor: Option<HMONITOR>,
    presents: u32,
    state: Option<(bool, Display)>,
}

pub(crate) fn display_changed() {
    DISPLAY_CHANGED.store(true, Ordering::Release);
}

impl Follow {
    pub fn new() -> Follow {
        Self::default()
    }

    /// The last state read, if there is one.
    pub fn current(&self) -> Option<(bool, Display)> {
        self.state
    }

    /// Looks at the display `hwnd` is on on the first present and every
    /// `FOLLOW_EVERY`th after. Returns the new state when it differs.
    pub fn check(&mut self, hwnd: HWND) -> Option<(bool, Display)> {
        let refresh = DISPLAY_CHANGED.swap(false, Ordering::Acquire);
        let requested = hdr_enabled() && (title_hdr() || MODE.get() == 1.0);
        let due =
            refresh || self.requested != requested || self.presents.is_multiple_of(FOLLOW_EVERY);
        self.presents = self.presents.wrapping_add(1);
        if !due || hwnd.0.is_null() {
            return None;
        }
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        // IsCurrent can stay false under HDR. Recreate only on a move,
        // Windows notification or live output switch, never every poll.
        if !refresh && self.monitor == Some(monitor) && self.requested == requested {
            return None;
        }
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1().ok()? };
        let desc = output_for_monitor(&factory, monitor)?;
        self.monitor = Some(monitor);
        self.requested = requested;
        let hdr10 = requested && desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        let shown = luminances(&desc);
        DISPLAY_PEAK.store(shown.max_nits.to_bits(), Ordering::Relaxed);
        *DISPLAY_GAMUT.lock().unwrap_or_else(|e| e.into_inner()) = Some(tone::gamut(&desc));
        let changed = self.state != Some((hdr10, shown)) || hdr10 != hdr_active();
        self.state = Some((hdr10, shown));
        if changed {
            tracing::info!(
                hdr10,
                min_nits = shown.min_nits,
                max_nits = shown.max_nits,
                max_full_nits = shown.max_full_frame_nits,
                "HDR: the window's display"
            );
        }
        changed.then_some((hdr10, shown))
    }
}

/// The colour space a presented plane is in. The word the title states for
/// the plane in its present call decides; the format decides only for a word
/// we do not know.
///
/// The words are `DXGI_COLOR_SPACE_TYPE`: 0 full-range G22 709, 1 scRGB,
/// 2 studio-range G22 709, 12 full-range G2084 2020, 14 studio-range G2084
/// 2020. `told_hdr` is whether the title was told HDR is on, which is what
/// lets a 10-bit plane without a readable word be read as PQ.
pub fn plane_space(colour_space: u32, format: DXGI_FORMAT, told_hdr: bool) -> Space {
    match colour_space {
        12 => Space::Pq2020,
        14 => Space::StudioPq2020,
        2 => Space::StudioGamma22,
        1 => Space::Linear709,
        0 => {
            // The pair a misread word would give: an HDR format called SDR.
            // Said once, because it would mean the word is read from the
            // wrong place (`crate::queue`'s 72-byte plane).
            if told_hdr && matches!(format.0, 9 | 10 | 23..=26) {
                static ONCE: std::sync::Once = std::sync::Once::new();
                ONCE.call_once(|| {
                    tracing::warn!(
                        format = format.0,
                        colour_space,
                        "HDR: the title was told HDR and presents this plane as SDR; read as it says"
                    );
                });
            }
            Space::Gamma22
        }
        // No word we know: the format is all there is to go by.
        _ => match format.0 {
            9 | 10 | 26 => Space::Linear709,
            23..=25 if told_hdr => Space::Pq2020,
            _ => Space::Gamma22,
        },
    }
}

/// Whether the two planes of a present came in the order the title uses with
/// HDR: its SDR interface first and its HDR scene second. The scene has to go
/// to the bottom, so the caller swaps the planes when this is true.
pub fn scene_second(base: Space, over: Space) -> bool {
    is_hdr_plane(over) && !is_hdr_plane(base)
}

/// A single plane that can be copied untouched into the HDR10 back buffer.
pub fn passthrough(space: Space, format: DXGI_FORMAT) -> bool {
    space == Space::Pq2020 && matches!(format.0, 23..=25)
}

/// Whether a plane is already HDR light (PQ or scRGB).
pub fn is_hdr_plane(space: Space) -> bool {
    matches!(
        space,
        Space::Pq2020 | Space::StudioPq2020 | Space::Linear709
    )
}

/// ST 2084 (PQ) encoding of linear light at `nits`, as a signal in 0..=1.
pub fn pq_encode_nits(nits: f32) -> f32 {
    const M1: f32 = 2610.0 / 16384.0;
    const M2: f32 = 2523.0 / 4096.0 * 128.0;
    const C1: f32 = 3424.0 / 4096.0;
    const C2: f32 = 2413.0 / 4096.0 * 32.0;
    const C3: f32 = 2392.0 / 4096.0 * 32.0;
    let y = (nits / 10000.0).clamp(0.0, 1.0);
    let p = y.powf(M1);
    ((C1 + C2 * p) / (1.0 + C3 * p)).powf(M2)
}

/// Map to the output in the shader. DXGI static mastering metadata does
/// not describe the live content and may be ignored by the display.
pub(crate) fn set_swap_chain(chain: &IDXGISwapChain3, hdr10: bool, format: DXGI_FORMAT) -> bool {
    let pq = DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
    let want = hdr10 && format == DXGI_FORMAT_R10G10B10A2_UNORM;
    // SAFETY: use the live swap chain only at a settled present boundary.
    let active = want
        && unsafe {
            chain.CheckColorSpaceSupport(pq).is_ok_and(|flags| {
                flags & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT.0 as u32 != 0
            }) && chain.SetColorSpace1(pq).is_ok()
        };
    if !active {
        if want {
            tracing::warn!("HDR10 unavailable on this chain, using SDR");
        }
        if let Err(e) = unsafe { chain.SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709) } {
            tracing::warn!(error = %e, "swap chain refused SDR colour space");
            // Never start writing gamma into a chain still tagged as PQ.
            return hdr_active();
        }
    }
    HDR_ACTIVE.store(active, Ordering::Relaxed);
    SDR_FALLBACK.store(!active && title_hdr(), Ordering::Relaxed);
    tracing::info!(active, "swap chain HDR10");
    active
}

pub(crate) fn apply_swap_chain(swap_chain: &IDXGISwapChain3, format: DXGI_FORMAT) {
    set_swap_chain(swap_chain, title_hdr() && hdr_enabled(), format);
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    };

    const R10: DXGI_FORMAT = DXGI_FORMAT_R10G10B10A2_UNORM;
    const R8: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;
    const R16F: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

    #[test]
    fn the_window_or_primary_wins_over_a_brighter_secondary() {
        let monitor = |id| HMONITOR(id as *mut _);
        let displays = || {
            vec![
                DXGI_OUTPUT_DESC1 {
                    Monitor: monitor(1),
                    MaxLuminance: 1600.,
                    DesktopCoordinates: windows::Win32::Foundation::RECT {
                        left: 1920,
                        right: 3840,
                        bottom: 1080,
                        top: 0,
                    },
                    ..Default::default()
                },
                DXGI_OUTPUT_DESC1 {
                    Monitor: monitor(2),
                    MaxLuminance: 400.,
                    DesktopCoordinates: windows::Win32::Foundation::RECT {
                        right: 1920,
                        bottom: 1080,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ]
        };
        for id in [0, 2] {
            assert_eq!(
                select_output(displays(), monitor(id)).unwrap().MaxLuminance,
                400.
            );
        }
        assert_eq!(
            select_output(displays(), monitor(1)).unwrap().MaxLuminance,
            1600.
        );
    }

    #[test]
    fn calibration_bounds_and_native_fast_path() {
        let display = luminances(&DXGI_OUTPUT_DESC1 {
            MinLuminance: f32::NAN,
            MaxLuminance: 600.,
            MaxFullFrameLuminance: 900.,
            ..Default::default()
        });
        assert_eq!((display.min_nits, display.max_full_frame_nits), (0., 600.));
        assert_eq!(target_peak(600., f32::NAN), 600.);
        assert_eq!(target_peak(600., 0.), 600.);
        assert_eq!(target_peak(600., 400.), 400.);
        assert_eq!(Mapping::new(0, 600., 203., 600.).peak, 0.);
        assert_eq!(Mapping::new(0, 400., 203., 600.).mapper, 5);
        assert_eq!(Mapping::new(5, 600., 203., 600.).peak, 600.);
        assert_eq!(Mapping::new(5, 300., 500., 600.).white, 300.);
        // A scene mapped in the title's LUT is never mapped again.
        for mapper in 1..=3 {
            let mapping = Mapping::new(mapper, 400., 250., 600.);
            assert_eq!((mapping.mapper, mapping.peak, mapping.white), (0, 0., 203.));
        }
    }

    #[test]
    fn tone_mapper_names_of_earlier_builds_still_select_one() {
        for (name, mapper) in [
            ("", 0),
            ("game", 0),
            (" Vanilla Plus ", 1),
            ("photopic", 2),
            ("PsychoV", 3),
            ("neutral", 5),
            ("aces", 1),
            ("renodx", 2),
            ("renodrt", 2),
        ] {
            assert_eq!(mapper_named(name), mapper, "{name}");
        }
    }

    #[test]
    #[ignore = "reports the actual Windows display capabilities"]
    fn hdr_display_probe() {
        let desc = output_desc().expect("a DXGI output for the primary monitor");
        let hdr = desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        let display = luminances(&desc);
        println!(
            "Windows HDR active={hdr}, bpc={}, DXGI luminance min={} peak={} full={}",
            desc.BitsPerColor, desc.MinLuminance, desc.MaxLuminance, desc.MaxFullFrameLuminance
        );
        assert!(display.min_nits <= display.max_full_frame_nits);
        assert!(display.max_full_frame_nits <= display.max_nits);
    }

    #[test]
    #[ignore = "D3D12 swap chain on a Windows HDR desktop"]
    fn hdr_output_switch() {
        use windows::Win32::Graphics::{Direct3D12::*, Dxgi::*};
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::w;
        let h = crate::host::host().expect("D3D12 adapter");
        // SAFETY: the hidden window and unused swap chain belong to this
        // thread. No presents or display mode changes are submitted.
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("VINT HDR probe"),
                WS_POPUP,
                0,
                0,
                64,
                64,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let queue: ID3D12CommandQueue = h
                .device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
                .unwrap();
            let factory: IDXGIFactory2 = CreateDXGIFactory1().unwrap();
            let chain: IDXGISwapChain3 = factory
                .CreateSwapChainForHwnd(
                    &queue,
                    hwnd,
                    &DXGI_SWAP_CHAIN_DESC1 {
                        Width: 64,
                        Height: 64,
                        Format: R10,
                        SampleDesc: Common::DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                        BufferCount: 2,
                        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                        ..Default::default()
                    },
                    None,
                    None,
                )
                .unwrap()
                .cast()
                .unwrap();
            let mut follow = Follow::new();
            ask_mode(Some(1.));
            assert!(
                follow.check(hwnd).unwrap().0,
                "enable Windows HDR for this check"
            );
            assert!(set_swap_chain(&chain, true, R10));
            ask_mode(Some(0.));
            assert!(!follow.check(hwnd).unwrap().0);
            assert!(!set_swap_chain(&chain, false, R10));
            assert!(!hdr_active());
            ask_mode(None);
            drop(chain);
            DestroyWindow(hwnd).unwrap();
        }
    }

    #[test]
    fn hdr_is_asked_for_by_1_with_spaces_around_it() {
        for value in ["1", "1 ", " 1", "\t1\r\n"] {
            assert!(asked_on(value), "{value:?} asks for HDR");
        }
        for value in ["", "0", " 0 ", "10", "on"] {
            assert!(!asked_on(value), "{value:?} does not");
        }
    }

    #[test]
    fn a_stated_colour_space_decides_over_the_format() {
        assert_eq!(plane_space(12, R10, true), Space::Pq2020);
        assert_eq!(plane_space(14, R10, true), Space::StudioPq2020);
        assert_eq!(plane_space(1, R16F, true), Space::Linear709);
        assert_eq!(plane_space(0, R10, true), Space::Gamma22);
        assert_eq!(plane_space(2, R8, false), Space::StudioGamma22);
    }

    #[test]
    fn an_unknown_word_falls_back_to_the_format() {
        assert_eq!(plane_space(UNKNOWN_SPACE, R16F, true), Space::Linear709);
        assert_eq!(plane_space(UNKNOWN_SPACE, R10, true), Space::Pq2020);
        assert_eq!(plane_space(UNKNOWN_SPACE, R10, false), Space::Gamma22);
        assert_eq!(plane_space(UNKNOWN_SPACE, R8, true), Space::Gamma22);
    }

    #[test]
    fn only_a_pq_10_bit_plane_is_copied_untouched() {
        assert!(passthrough(Space::Pq2020, R10));
        assert!(!passthrough(Space::Pq2020, R8));
        assert!(!passthrough(Space::Linear709, R10));
        assert!(!passthrough(Space::Gamma22, R10));
        assert!(!passthrough(Space::StudioPq2020, R10));
    }

    #[test]
    fn pq_encoding_ends_and_paper_white_land_where_the_standard_says() {
        assert!(pq_encode_nits(0.0) < 1e-6);
        assert!((pq_encode_nits(10_000.0) - 1.0).abs() < 1e-6);
        let code = pq_encode_nits(203.0) * 1023.0;
        assert!((592.0..=595.0).contains(&code), "203 nits is code {code}");
    }

    #[test]
    fn the_hdr_scene_second_is_what_gets_swapped() {
        assert!(scene_second(Space::Gamma22, Space::Pq2020));
        assert!(scene_second(Space::LinearPaper, Space::Linear709));
        assert!(!scene_second(Space::Pq2020, Space::Gamma22));
        assert!(!scene_second(Space::Gamma22, Space::Gamma22));
        assert!(!scene_second(Space::Pq2020, Space::Linear709));
    }
}
