//! How the picture reaches the screen, in a measuring build (`screen.tsv`).
//!
//! Compiled in only with the crate's `telemetry` feature. One thread of its
//! own writes the table; the present path does nothing for it, and the window's
//! message hook does one compare a message and, on a focus change, one short
//! lock. Nothing reads these values to decide anything.
//!
//! Rows (`row`), all with the time on the CPU's clock (`at_us`, the clock of
//! `gpu-stops.tsv`) and the presented frame (`frame`, as in `frame-times.tsv`):
//!
//! - `focus`: the window's `WM_ACTIVATEAPP`; `a` is 1 when the game comes to
//!   the front and 0 when it leaves it;
//! - `over`: the visible windows of other programs that lie above ours and
//!   cover part of it, when that changed: `a` how many, `b` the largest share
//!   covered in percent, `c` the process of that one;
//! - `vblank`: two vertical blanks in a row of one output, every
//!   [`VBLANK_EVERY`]: `name` its size, `a` the second one's time minus the
//!   first's in 0.1 us (the refresh period), `b` the output's index. `at_us` is
//!   the first one, so the phase of any other time against the screen's
//!   refresh can be computed.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Dxgi::{IDXGIFactory4, IDXGIOutput, IDXGISwapChain3};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindow, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, GW_HWNDPREV, WM_ACTIVATEAPP,
};

/// How often the thread looks.
const LOOK: Duration = Duration::from_millis(250);
/// How often the outputs' vertical blanks are read.
const VBLANK_EVERY: Duration = Duration::from_secs(2);
/// Focus changes kept between two looks; later ones are dropped.
const KEPT: usize = 64;
/// Windows above ours looked at, at most.
const ABOVE: usize = 512;

const HEADER: &str = "at_us\tframe\trow\tname\ta\tb\tc\n";

static FILE: OnceLock<PathBuf> = OnceLock::new();
/// The watched window; 0 before [`start`].
static WINDOW: AtomicUsize = AtomicUsize::new(0);
static FOCUS: Mutex<Vec<(u64, u64, bool)>> = Mutex::new(Vec::new());

/// Names the run's `screen.tsv`; once. Without it nothing starts.
pub fn set_file(path: PathBuf) {
    let _ = FILE.set(path);
}

/// A message the window's procedure has handled (the lane's message hook).
#[inline]
pub(super) fn message(window: HWND, message: u32, wparam: usize) {
    if message != WM_ACTIVATEAPP || window.0 as usize != WINDOW.load(Ordering::Relaxed) {
        return;
    }
    enginehook_telemetry::count!(super::lane::PRESENT_FOCUS_CHANGES);
    let row = (now_ns(), frame(), wparam != 0);
    let mut kept = FOCUS.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.len() < KEPT {
        kept.push(row);
    }
}

/// Starts the thread for `chain`, once, when the app named the file.
pub(super) fn start(chain: &IDXGISwapChain3) {
    let Some(path) = FILE.get() else { return };
    // SAFETY: a live chain made on a window.
    let Ok(window) = (unsafe { chain.GetHwnd() }) else { return };
    if WINDOW.swap(window.0 as usize, Ordering::Relaxed) != 0 {
        return;
    }
    let chain = Shared(chain.clone());
    let spawned = std::thread::Builder::new().name("telemetry-screen".into()).spawn(move || run(chain, path));
    if let Err(error) = spawned {
        tracing::warn!(%error, "telemetry: screen.tsv not started");
    }
}

/// The chain on the watching thread.
struct Shared(IDXGISwapChain3);
// SAFETY: a DXGI swap chain is a free-threaded COM object; the thread only
// asks for its statistics and its device.
unsafe impl Send for Shared {}

fn frame() -> u64 {
    enginehook_telemetry::frame_times::frame_index()
}

/// The performance counter in nanoseconds, as `gpu_time::exposed` maps the
/// GPU's timestamps.
fn now_ns() -> u64 {
    let (mut now, mut frequency) = (0i64, 0i64);
    // SAFETY: live out pointers; the calls cannot fail on a supported Windows.
    unsafe {
        let _ = QueryPerformanceCounter(&mut now);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (i128::from(now) * 1_000_000_000 / i128::from(frequency.max(1))) as u64
}


/// The share of `ours` that `other` covers, in percent (0: none).
pub fn covered(ours: RECT, other: RECT) -> u32 {
    let side = |a: i32, b: i32| i64::from((b - a).max(0));
    let area = side(ours.left, ours.right) * side(ours.top, ours.bottom);
    let common = side(ours.left.max(other.left), ours.right.min(other.right))
        * side(ours.top.max(other.top), ours.bottom.min(other.bottom));
    if area == 0 || common == 0 { 0 } else { (common * 100 / area).max(1) as u32 }
}

/// Other programs' visible windows above `window` that cover part of it: how
/// many, the largest share and that one's process.
fn above(window: HWND) -> (u32, u32, u32) {
    let mut ours = RECT::default();
    // SAFETY: a live out value; a window that is gone answers an error.
    if unsafe { GetWindowRect(window, &mut ours) }.is_err() {
        return (0, 0, 0);
    }
    let own = std::process::id();
    let (mut found, mut at) = ((0, 0, 0), window);
    for _ in 0..ABOVE {
        // SAFETY: plain queries; a window that is gone ends the walk.
        let Ok(next) = (unsafe { GetWindow(at, GW_HWNDPREV) }) else { break };
        at = next;
        let (mut rect, mut process, mut cloaked) = (RECT::default(), 0u32, 0u32);
        // SAFETY: as above, with live out values of the sizes given.
        let shown = unsafe {
            GetWindowThreadProcessId(at, Some(&mut process));
            IsWindowVisible(at).as_bool()
                && GetWindowRect(at, &mut rect).is_ok()
                && DwmGetWindowAttribute(at, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32).is_ok()
        };
        let share = if shown && cloaked == 0 && process != own { covered(ours, rect) } else { 0 };
        if share > 0 {
            found.0 += 1;
            if share > found.1 {
                (found.1, found.2) = (share, process);
            }
        }
    }
    found
}

/// The outputs of the chain's adapter with their sizes.
fn outputs(chain: &IDXGISwapChain3) -> Vec<(IDXGIOutput, String)> {
    // The device of a D3D12 chain is its queue, which names no adapter: the
    // factory's first adapter with outputs is asked instead.
    // SAFETY: a live chain; the factory that made it.
    let factory: Option<IDXGIFactory4> = unsafe { chain.GetParent() }.ok();
    let Some(factory) = factory else { return Vec::new() };
    let mut found = Vec::new();
    // SAFETY: plain enumerations that end with an error.
    unsafe {
        let adapters = (0..).map_while(|i| factory.EnumAdapters(i).ok());
        for adapter in adapters {
            for output in (0..).map_while(|i| adapter.EnumOutputs(i).ok()) {
                let Ok(desc) = output.GetDesc() else { continue };
                let at = desc.DesktopCoordinates;
                found.push((output, format!("{}x{}", at.right - at.left, at.bottom - at.top)));
            }
        }
    }
    found
}

fn run(Shared(chain): Shared, path: &PathBuf) {
    if std::fs::write(path, HEADER).is_err() {
        return;
    }
    let window = HWND(WINDOW.load(Ordering::Relaxed) as *mut _);
    let outputs = outputs(&chain);
    let mut over = (0, 0, 0);
    let mut vblank_at = Instant::now();
    let mut text = String::new();
    loop {
        std::thread::sleep(LOOK);
        for (at, frame, front) in std::mem::take(&mut *FOCUS.lock().unwrap_or_else(PoisonError::into_inner)) {
            row(&mut text, at, frame, "focus", "", [u64::from(front), 0, 0]);
        }
        let now = above(window);
        if now != over {
            over = now;
            row(&mut text, now_ns(), frame(), "over", "", [now.0, now.1, now.2].map(u64::from));
        }
        if vblank_at.elapsed() >= VBLANK_EVERY {
            for (index, (output, size)) in outputs.iter().enumerate() {
                // SAFETY: a live output; it blocks this thread for up to two
                // refreshes. A screen that is off answers an error.
                let blank = || unsafe { output.WaitForVBlank() }.ok().map(|()| now_ns());
                if let Some((first, second)) = blank().zip(blank()) {
                    row(&mut text, first, frame(), "vblank", size, [(second - first) / 100, index as u64, 0]);
                }
            }
            vblank_at = Instant::now();
        }
        if !text.is_empty() {
            if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path) {
                // A failed write loses a measurement, not a frame.
                let _ = file.write_all(text.as_bytes());
            }
            text.clear();
        }
    }
}

fn row(text: &mut String, at_ns: u64, frame: u64, kind: &str, name: &str, [a, b, c]: [u64; 3]) {
    let _ = writeln!(text, "{:.1}\t{frame}\t{kind}\t{name}\t{a}\t{b}\t{c}", at_ns as f64 / 1e3);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn a_window_beside_ours_covers_nothing_and_a_small_one_counts() {
        let ours = rect(0, 0, 3840, 2160);
        assert_eq!(covered(ours, rect(-1920, 0, 0, 1080)), 0);
        assert_eq!(covered(ours, rect(0, 0, 1920, 1080)), 25);
        assert_eq!(covered(ours, rect(-10, -10, 4000, 3000)), 100);
        assert_eq!(covered(ours, rect(10, 10, 20, 20)), 1, "under one percent still covers");
        assert_eq!(covered(rect(0, 0, 0, 0), ours), 0, "a minimised window");
    }

    #[test]
    fn a_row_has_the_columns_of_the_header() {
        let mut text = String::new();
        row(&mut text, 1_234_567, 7, "vblank", "2560x1440", [1, 2, 3]);
        assert_eq!(text, "1234.6\t7\tvblank\t2560x1440\t1\t2\t3\n");
        assert_eq!(text.split('\t').count(), HEADER.split('\t').count());
    }

    /// Only our own window's change is kept, and only this message.
    #[test]
    fn other_messages_and_other_windows_are_not_focus_changes() {
        WINDOW.store(0x10, Ordering::Relaxed);
        message(HWND(0x20 as *mut _), WM_ACTIVATEAPP, 1);
        message(HWND(0x10 as *mut _), WM_ACTIVATEAPP + 1, 1);
        assert!(FOCUS.lock().unwrap().is_empty());
        message(HWND(0x10 as *mut _), WM_ACTIVATEAPP, 0);
        let kept = std::mem::take(&mut *FOCUS.lock().unwrap());
        assert_eq!(kept.len(), 1);
        assert!(!kept[0].2 && kept[0].0 > 0);
    }
}
