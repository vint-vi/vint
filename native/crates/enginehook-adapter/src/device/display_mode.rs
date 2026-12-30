//! Seam `present/display-mode`: the title asks which refresh rates its
//! output supports, and learns the real PC output's.
//!
//! The call is redirected to [`display_mode_query`]: it reads the monitor of
//! the engine's window (`enginehook_d3d12::present::monitor`: the one with
//! the largest part of the window, else the nearest one, so a window not yet
//! shown still names the monitor it will be shown on), writes the byte (1
//! when its output lists a mode of at least 120 Hz) and the refresh, whole Hz
//! over 1 as on the console, so 59.94 Hz is 60, and returns. Both data addresses are site fields, each
//! checked at install against the rip-relative target of the engine's own
//! store instruction. A monitor that cannot be found or read is a named
//! STRICT STOP; there is no default rate.
//!
//! The simulation rate does not follow this answer: the `policy/frame-cap`
//! rows replace the rate's settings loads with the cap N, so the minimum
//! game step is 1/N whatever the refresh (logged once with the answer).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, Value, stop, stop_with};
use enginehook_telemetry::count;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_MODE_DESC};
use windows::Win32::Graphics::Dxgi::{DXGI_ENUM_MODES, IDXGIOutput6};

/// Seam of the display-mode query call.
pub const SEAM_DISPLAY_MODE: &str = "present/display-mode";

enginehook_telemetry::counters! {
    pub QUERIES = "device/display-mode-queries";
}

const UNRESOLVED: Refusal = Refusal::new("display-mode-unresolved");
const NO_DEVICE: Refusal = Refusal::new("display-mode-no-device");
const NO_MONITOR: Refusal = Refusal::new("display-mode-no-monitor");
const OUTPUT_UNKNOWN: Refusal = Refusal::new("display-mode-output-unknown");
const REFRESH_UNKNOWN: Refusal = Refusal::new("display-mode-refresh-unknown");
const MODES_UNREAD: Refusal = Refusal::new("display-mode-list");

/// The lowest refresh, in Hz x 2, that counts as "120 Hz capable"
/// (119.88 Hz = 120000/1001 included).
const CAPABLE_HZ_X2: u64 = 239;

/// The engine's 120 Hz byte and refresh rational, set by `install` from the
/// verified row before any byte is patched.
static FLAG_AT: AtomicUsize = AtomicUsize::new(0);
static REFRESH_AT: AtomicUsize = AtomicUsize::new(0);
static LOGGED: AtomicBool = AtomicBool::new(false);

pub(super) fn set_targets(flag: usize, refresh: usize) {
    FLAG_AT.store(flag, Ordering::Release);
    REFRESH_AT.store(refresh, Ordering::Release);
}

/// The data address a rip-relative store reaches: `bytes` start with
/// `opcode`, then the disp32, then `imm` immediate bytes.
pub fn rip_store_target(rva: usize, bytes: &[u8], opcode: &[u8], imm: usize) -> Option<usize> {
    let len = opcode.len() + 4 + imm;
    if bytes.len() < len || &bytes[..opcode.len()] != opcode {
        return None;
    }
    let disp: [u8; 4] = bytes[opcode.len()..opcode.len() + 4].try_into().ok()?;
    usize::try_from((rva + len) as i64 + i64::from(i32::from_le_bytes(disp))).ok()
}

/// `mov byte [rip+d], 0`: the query's reset of the 120 Hz byte.
pub const FLAG_STORE: (&[u8], usize) = (&[0xC6, 0x05], 1);
/// `mov [rip+d], rcx`: the query's store of the refresh rational.
pub const REFRESH_STORE: (&[u8], usize) = (&[0x48, 0x89, 0x0D], 0);

/// Whether a mode list (numerator, denominator) holds a mode of at least
/// 120 Hz. A zero denominator is not a rate.
pub fn capable(modes: impl IntoIterator<Item = (u32, u32)>) -> bool {
    modes
        .into_iter()
        .any(|(num, den)| den != 0 && u64::from(num) * 2 >= CAPABLE_HZ_X2 * u64::from(den))
}

/// The engine's refresh word: numerator low, denominator high.
pub const fn refresh_word(num: u32, den: u32) -> u64 {
    (den as u64) << 32 | num as u64
}

/// What the output answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub capable: bool,
    pub hz: u32,
    pub highest_hz: u32,
}

type Failure = (Refusal, u64);

fn mode_list(output: &IDXGIOutput6) -> Result<Vec<DXGI_MODE_DESC>, Failure> {
    let mut count = 0u32;
    // SAFETY: the count query with no array.
    unsafe { output.GetDisplayModeList(DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_ENUM_MODES(0), &mut count, None) }
        .map_err(|e| (MODES_UNREAD, e.code().0 as u32 as u64))?;
    let mut modes = vec![DXGI_MODE_DESC::default(); count as usize];
    // SAFETY: `modes` holds `count` entries.
    unsafe { output.GetDisplayModeList(DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_ENUM_MODES(0), &mut count, Some(modes.as_mut_ptr())) }
        .map_err(|e| (MODES_UNREAD, e.code().0 as u32 as u64))?;
    modes.truncate(count as usize);
    Ok(modes)
}

/// The answer of the monitor `hwnd` is on, which becomes the shared fact.
pub fn output_answer(hwnd: usize) -> Result<Answer, Failure> {
    use enginehook_d3d12::present::{monitor, screen};
    let window = HWND(hwnd as *mut core::ffi::c_void);
    let at = screen::of_window(window).ok_or((NO_MONITOR, hwnd as u64))?;
    let (output, _) = screen::output(at).ok_or((OUTPUT_UNKNOWN, at.0 as u64))?;
    if !monitor::read(window) {
        return Err((OUTPUT_UNKNOWN, at.0 as u64));
    }
    let rate = enginehook_contract::monitor::rate().ok_or((REFRESH_UNKNOWN, at.0 as u64))?;
    let modes = mode_list(&output)?;
    let rates = || modes.iter().map(|m| (m.RefreshRate.Numerator, m.RefreshRate.Denominator));
    let highest_hz = rates().filter(|&(_, d)| d != 0).map(|(n, d)| n.div_ceil(d)).max().unwrap_or(0);
    Ok(Answer { capable: capable(rates()), hz: rate.rounded(), highest_hz })
}

/// The hook: answers the engine's two display facts from the real output.
/// Returns 0 (the caller ignores the value).
pub extern "system" fn display_mode_query() -> u64 {
    count!(QUERIES);
    let (flag_at, refresh_at) = (FLAG_AT.load(Ordering::Acquire), REFRESH_AT.load(Ordering::Acquire));
    if flag_at == 0 || refresh_at == 0 {
        stop(SEAM_DISPLAY_MODE, UNRESOLVED);
    }
    let Some(owner) = super::owner() else { stop(SEAM_DISPLAY_MODE, NO_DEVICE) };
    let answer = output_answer(owner.hwnd());
    let answer = answer.unwrap_or_else(|(refusal, detail)| {
        stop_with(SEAM_DISPLAY_MODE, refusal, &[("hwnd", Value::Hex(owner.hwnd() as u64)), ("detail", Value::Hex(detail))])
    });
    // SAFETY: the engine's own byte and 8-byte field (addresses verified at
    // install against its store instructions); the refresh field is 4-byte
    // aligned, so the store is unaligned.
    unsafe {
        std::ptr::write_volatile(flag_at as *mut u8, u8::from(answer.capable));
        std::ptr::write_unaligned(refresh_at as *mut u64, refresh_word(answer.hz, 1));
    }
    if !LOGGED.swap(true, Ordering::Relaxed) {
        tracing::info!(
            target: "enginehook::present",
            flag_120hz = answer.capable,
            refresh = format_args!("{}/1", answer.hz),
            highest_hz = answer.highest_hz,
            rate_source = "frame-cap rows (settings +0x210/+0x214 not read by the rate)",
            rate = crate::pacing::CEILING,
            "[present] display mode answered from the output"
        );
    }
    0
}

#[cfg(test)]
#[path = "display_mode_tests.rs"]
mod tests;
