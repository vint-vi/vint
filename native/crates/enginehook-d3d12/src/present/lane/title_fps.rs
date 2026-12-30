//! The frame rate in the title bar: what a PC title shows in a debug build.
//!
//! The present path pays one relaxed counter add per presented frame
//! ([`presented`]). A helper thread, off the frame path, reads the counter
//! once per second and writes `"<engine title> | N fps (M ms)"` into the
//! title bar with `SendMessageTimeoutW(WM_SETTEXT)`: the text is set by the
//! owning thread when it pumps messages, never by the present, and a busy
//! or hung message pump only times the update out (`SMTO_ABORTIFHUNG`). The
//! thread ends when the handle no longer answers (the process is closing).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, SMTO_ABORTIFHUNG, SMTO_NORMAL, WM_GETTEXT, WM_SETTEXT,
};

/// Frames presented since start (read once per second by the helper).
static PRESENTED: AtomicU64 = AtomicU64::new(0);

/// When the last frame was presented, in ms of [`clock_ms`]; 0 before any.
static LAST_MS: AtomicU64 = AtomicU64::new(0);

/// Milliseconds on a clock of this module, from 1.
fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// Milliseconds since the last presented frame; `None` before the first. A
/// removal report tells a GPU that stopped (the system's two-second limit)
/// from one that faulted while frames were still running.
pub fn since_last_ms() -> Option<u64> {
    match LAST_MS.load(Ordering::Relaxed) {
        0 => None,
        last => Some(clock_ms().saturating_sub(last)),
    }
}

/// Counts one presented frame (one relaxed add, one clock read and store)
/// and answers its number, from 1.
#[inline]
pub fn presented() -> u64 {
    LAST_MS.store(clock_ms(), Ordering::Relaxed);
    PRESENTED.fetch_add(1, Ordering::Relaxed) + 1
}

/// Title frames presented so far (one relaxed load; the stall clock's input).
#[inline]
pub fn count() -> u64 {
    PRESENTED.load(Ordering::Relaxed)
}

/// Longest the helper waits for the owning thread to take the text.
const SEND_TIMEOUT_MS: u32 = 200;

/// The text for `frames` presented over `elapsed`: `"<base> | N fps (M ms)"`
/// (`base` empty: no prefix). Pure.
pub fn title_text(base: &str, frames: u64, elapsed: Duration) -> String {
    let seconds = elapsed.as_secs_f64();
    let fps = if seconds > 0.0 { frames as f64 / seconds } else { 0.0 };
    let rate = if fps > 0.0 {
        format!("{fps:.0} fps ({:.1} ms)", 1000.0 / fps)
    } else {
        "0 fps".to_owned()
    };
    if base.is_empty() { rate } else { format!("{base} | {rate}") }
}

/// Starts the helper for `hwnd` (once per lane). A spawn the host refuses
/// leaves the title bar unchanged: the counter is a display, not a path.
pub fn start(hwnd: HWND) {
    let raw = hwnd.0 as usize;
    let _ = std::thread::Builder::new()
        .name("enginehook-title-fps".into())
        .spawn(move || run(HWND(raw as *mut core::ffi::c_void)));
}

fn run(hwnd: HWND) {
    // The title's loading keeps the owning thread busy past the timeout: ask
    // again until it answers or the window is gone.
    let base = loop {
        if let Some(base) = read_text(hwnd) {
            break base;
        }
        if !exists(hwnd) {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    let mut last = (Instant::now(), PRESENTED.load(Ordering::Relaxed));
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let now = (Instant::now(), PRESENTED.load(Ordering::Relaxed));
        let text = title_text(&base, now.1.wrapping_sub(last.1), now.0 - last.0);
        last = now;
        if !write_text(hwnd, &text) {
            return;
        }
    }
}

fn exists(hwnd: HWND) -> bool {
    // SAFETY: `IsWindow` accepts any handle value.
    unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool()
}

/// The engine's own title (`None` when the owning thread does not answer in time).
fn read_text(hwnd: HWND) -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut copied = 0usize;
    // SAFETY: `buffer` outlives the bounded synchronous send; WM_GETTEXT
    // writes at most `wParam` UTF-16 units including the terminator.
    let answered = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_GETTEXT,
            WPARAM(buffer.len()),
            LPARAM(buffer.as_mut_ptr() as isize),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            SEND_TIMEOUT_MS,
            Some(&mut copied),
        )
    };
    (answered.0 != 0).then(|| String::from_utf16_lossy(&buffer[..copied.min(buffer.len())]))
}

/// Sets `text`; `false` when the handle no longer answers. A timeout (busy
/// pump) keeps the helper running.
fn write_text(hwnd: HWND, text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the bounded send.
    let answered = unsafe {
        SendMessageTimeoutW(
            hwnd,
            WM_SETTEXT,
            WPARAM(0),
            LPARAM(wide.as_ptr() as isize),
            SMTO_NORMAL | SMTO_ABORTIFHUNG,
            SEND_TIMEOUT_MS,
            None,
        )
    };
    answered.0 != 0 || exists(hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_shows_the_rate_and_frame_time_after_the_engine_title() {
        assert_eq!(title_text("Game", 60, Duration::from_secs(1)), "Game | 60 fps (16.7 ms)");
        assert_eq!(title_text("", 120, Duration::from_secs(2)), "60 fps (16.7 ms)");
        assert_eq!(title_text("Game", 0, Duration::from_secs(1)), "Game | 0 fps");
    }
}
