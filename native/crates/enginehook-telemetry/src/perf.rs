//! The per-second performance line (compact form): one compact line a second
//! with the frame phases and the chosen counters' rates, written by its own
//! thread so it keeps coming when no frame is presented (a stall, a loop that
//! burns time). It reads running totals; nothing on the frame path formats.
//!
//! ```text
//! fps=59.8 present=16.7/33.4ms cpu=4.1/9.0ms binds=1.02M(38ns) barriers=12.3k fence=3/12.4ms ...
//! ```
//!
//! - `present`: the interval between two presents, mean / max in the second;
//! - `cpu`: frame begin (the engine's frame token) to its present, mean / max;
//! - a [`Show::Events`] field: events in the second; [`Show::Units`]: events /
//!   units (calls / lists);
//! - [`Show::Bytes`]: events / units in the second as MiB;
//! - [`Show::Timed`]: events / milliseconds spent inside `timed!` in the second;
//! - [`Show::Nanos`]: events / units as milliseconds, for counters whose
//!   units are nanoseconds measured elsewhere (GPU timestamps);
//! - [`Show::Sampled`]: events and the mean nanoseconds of the timed sample
//!   (one event in [`SAMPLE_EVERY`](crate::counter::SAMPLE_EVERY) per thread).
//!   Samples above [`SLOW_SAMPLE_NS`](crate::counter::SLOW_SAMPLE_NS) (a
//!   preempted call) stay out of the mean and follow it as `+N slow` when
//!   the second had any: `binds=1.02M(38ns +2 slow)`.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::clock;
use crate::counter::{Counter, Totals};

/// How a field shows its counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    Events,
    /// Events / units (calls / items) in the second.
    Units,
    Bytes,
    Timed,
    /// Events / units read as nanoseconds, shown in milliseconds.
    Nanos,
    Sampled,
}

/// One field of the line: the sum of `counters`, shown as `show`.
pub struct Field {
    pub label: &'static str,
    pub counters: Vec<&'static Counter>,
    pub show: Show,
}

// The frame phases, in TSC ticks. Written once per frame by the present
// thread (a locked add per frame is nothing), read by the perf thread.
static FRAMES: AtomicU64 = AtomicU64::new(0);
static LAST_PRESENT: AtomicU64 = AtomicU64::new(0);
static INTERVAL: AtomicU64 = AtomicU64::new(0);
static INTERVAL_MAX: AtomicU64 = AtomicU64::new(0);
static BEGIN: AtomicU64 = AtomicU64::new(0);
static CPU: AtomicU64 = AtomicU64::new(0);
static CPU_FRAMES: AtomicU64 = AtomicU64::new(0);
static CPU_MAX: AtomicU64 = AtomicU64::new(0);

// The heartbeat the stall watchdog reads (`crate::stall`): presents since
// start and the OS ids of the threads that last presented and opened a frame.
static PRESENTS: AtomicU64 = AtomicU64::new(0);
static PRESENT_THREAD: AtomicU32 = AtomicU32::new(0);
static BEGIN_THREAD: AtomicU32 = AtomicU32::new(0);

/// The frame heartbeat: how many frames were presented and by which threads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Heartbeat {
    /// Presents since start; 0 until the first.
    pub presents: u64,
    /// OS id of the thread that last presented (0: none yet).
    pub present_thread: u32,
    /// OS id of the thread that last opened a frame (0: none yet).
    pub begin_thread: u32,
}

/// The current heartbeat. Three relaxed loads.
pub fn heartbeat() -> Heartbeat {
    Heartbeat {
        presents: PRESENTS.load(Relaxed),
        present_thread: PRESENT_THREAD.load(Relaxed),
        begin_thread: BEGIN_THREAD.load(Relaxed),
    }
}

/// The calling thread's OS id (a TEB read on Windows).
#[inline]
pub(crate) fn thread_id() -> u32 {
    #[cfg(windows)]
    // SAFETY: no arguments, no failure.
    return unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    #[cfg(not(windows))]
    0
}

/// The engine opened a frame (its frame token). Once per frame.
#[inline]
pub fn frame_begin() {
    BEGIN.store(clock::ticks(), Relaxed);
    BEGIN_THREAD.store(thread_id(), Relaxed);
    crate::frame_cpu::began();
}

/// Presents since start (the frame heartbeat's count). One relaxed load.
#[inline]
pub fn presents() -> u64 {
    PRESENTS.load(Relaxed)
}

/// Presents since start and the TSC of the last one.
#[cfg(windows)]
pub(crate) fn last_present() -> (u64, u64) {
    (PRESENTS.load(Relaxed), LAST_PRESENT.load(Relaxed))
}

/// A frame was presented. Called by [`crate::frame_end`]; answers the
/// frame's index, its TSC, the interval since the previous present and the
/// time since the engine's frame begin (ticks), for the per-frame record.
#[inline]
pub(crate) fn presented() -> (u64, u64, Option<u64>, Option<u64>) {
    PRESENT_THREAD.store(thread_id(), Relaxed);
    let frame = PRESENTS.fetch_add(1, Relaxed) + 1;
    let now = clock::ticks();
    let last = LAST_PRESENT.swap(now, Relaxed);
    let mut wall = None;
    if last != 0 {
        let d = clock::elapsed(last, now);
        INTERVAL.fetch_add(d, Relaxed);
        INTERVAL_MAX.fetch_max(d, Relaxed);
        FRAMES.fetch_add(1, Relaxed);
        wall = Some(d);
    }
    let begin = BEGIN.swap(0, Relaxed);
    let mut cpu = None;
    if begin != 0 && begin <= now {
        let d = now - begin;
        CPU.fetch_add(d, Relaxed);
        CPU_MAX.fetch_max(d, Relaxed);
        CPU_FRAMES.fetch_add(1, Relaxed);
        cpu = Some(d);
    }
    (frame, now, wall, cpu)
}

/// The frame phases since start (the maxima since the previous reading).
#[derive(Clone, Copy, Default)]
struct Phases {
    frames: u64,
    interval: u64,
    interval_max: u64,
    cpu_frames: u64,
    cpu: u64,
    cpu_max: u64,
}

fn phases() -> Phases {
    Phases {
        frames: FRAMES.load(Relaxed),
        interval: INTERVAL.load(Relaxed),
        interval_max: INTERVAL_MAX.swap(0, Relaxed),
        cpu_frames: CPU_FRAMES.load(Relaxed),
        cpu: CPU.load(Relaxed),
        cpu_max: CPU_MAX.swap(0, Relaxed),
    }
}

fn sum(counters: &[&'static Counter]) -> Totals {
    counters.iter().fold(Totals::default(), |t, c| {
        let n = c.totals();
        Totals {
            events: t.events.wrapping_add(n.events),
            units: t.units.wrapping_add(n.units),
            ticks: t.ticks.wrapping_add(n.ticks),
            slow: t.slow.wrapping_add(n.slow),
        }
    })
}

/// `1234` -> `1234`, `12345` -> `12.3k`, `1234567` -> `1.23M`.
fn short(n: u64) -> String {
    match n {
        0..10_000 => n.to_string(),
        10_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.2}M", n as f64 / 1e6),
    }
}

/// One line from two readings `seconds` apart, at `ns_per_tick`.
fn line(fields: &[Field], before: &[Totals], now: &[Totals], p0: Phases, p1: Phases, seconds: f64, ns_per_tick: f64) -> String {
    let ms = |ticks: u64| ticks as f64 * ns_per_tick / 1e6;
    let frames = p1.frames.wrapping_sub(p0.frames);
    let mut out = format!("fps={:.1}", frames as f64 / seconds.max(1e-3));
    if frames != 0 {
        let mean = ms(p1.interval.wrapping_sub(p0.interval)) / frames as f64;
        let _ = write!(out, " present={mean:.1}/{:.1}ms", ms(p1.interval_max));
    }
    let cpu_frames = p1.cpu_frames.wrapping_sub(p0.cpu_frames);
    if cpu_frames != 0 {
        let mean = ms(p1.cpu.wrapping_sub(p0.cpu)) / cpu_frames as f64;
        let _ = write!(out, " cpu={mean:.1}/{:.1}ms", ms(p1.cpu_max));
    }
    for ((field, b), n) in fields.iter().zip(before).zip(now) {
        let d = n.since(*b);
        let _ = match field.show {
            Show::Events => write!(out, " {}={}", field.label, short(d.events)),
            Show::Units => write!(out, " {}={}/{}", field.label, short(d.events), short(d.units)),
            Show::Bytes => write!(out, " {}={}/{:.1}MiB", field.label, short(d.events), d.units as f64 / (1u64 << 20) as f64),
            Show::Timed => write!(out, " {}={}/{:.1}ms", field.label, short(d.events), ms(d.ticks)),
            Show::Nanos => write!(out, " {}={}/{:.1}ms", field.label, short(d.events), d.units as f64 / 1e6),
            Show::Sampled => {
                let _ = write!(out, " {}={}", field.label, short(d.events));
                match (d.units, d.slow) {
                    (0, 0) => Ok(()),
                    (0, slow) => write!(out, "(+{slow} slow)"),
                    (units, 0) => write!(out, "({:.0}ns)", d.ticks as f64 * ns_per_tick / units as f64),
                    (units, slow) => write!(out, "({:.0}ns +{slow} slow)", d.ticks as f64 * ns_per_tick / units as f64),
                }
            }
        };
    }
    out
}

/// Starts the perf thread: every second one line through `emit` (the app
/// puts it under the `[perf]` log category). Call once.
pub fn start(fields: Vec<Field>, emit: fn(&str)) {
    let spawned = std::thread::Builder::new().name("enginehook-perf".into()).spawn(move || {
        let read = |fields: &[Field]| fields.iter().map(|f| sum(&f.counters)).collect::<Vec<_>>();
        let mut before = read(&fields);
        let mut p0 = phases();
        let mut t0 = (Instant::now(), clock::ticks());
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let t1 = (Instant::now(), clock::ticks());
            let now = read(&fields);
            let p1 = phases();
            let seconds = t1.0.duration_since(t0.0).as_secs_f64();
            crate::counter::set_slow_ticks(clock::rate(t0, t1));
            emit(&line(&fields, &before, &now, p0, p1, seconds, 1.0 / clock::rate(t0, t1)));
            (before, p0, t0) = (now, p1, t1);
        }
    });
    if let Err(error) = spawned {
        emit(&format!("perf thread not started: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static BINDS: Counter = Counter::new("test/perf-binds");
    static BYTES: Counter = Counter::new("test/perf-bytes");

    #[test]
    fn a_line_shows_rates_phases_and_the_sampled_cost() {
        let fields = vec![
            Field { label: "binds", counters: vec![&BINDS], show: Show::Sampled },
            Field { label: "uploads", counters: vec![&BYTES], show: Show::Bytes },
        ];
        let before = [Totals::default(), Totals::default()];
        let now = [
            Totals { events: 1_020_000, units: 1000, ticks: 38_000, slow: 0 },
            Totals { events: 3, units: 3 << 20, ticks: 0, slow: 0 },
        ];
        let p0 = Phases::default();
        let p1 = Phases { frames: 60, interval: 60 * 16_700_000, interval_max: 33_400_000, cpu_frames: 60, cpu: 60 * 4_100_000, cpu_max: 9_000_000 };
        let text = line(&fields, &before, &now, p0, p1, 1.0, 1.0);
        assert_eq!(text, "fps=60.0 present=16.7/33.4ms cpu=4.1/9.0ms binds=1.02M(38ns) uploads=3/3.0MiB");
    }

    #[test]
    fn slow_samples_follow_the_mean_and_never_enter_it() {
        let fields = vec![Field { label: "binds", counters: vec![&BINDS], show: Show::Sampled }];
        let show = |units, ticks, slow| {
            let now = [Totals { events: 2048, units, ticks, slow }];
            line(&fields, &[Totals::default()], &now, Phases::default(), Phases::default(), 1.0, 1.0)
        };
        assert_eq!(show(2, 80, 0), "fps=0.0 binds=2048(40ns)");
        assert_eq!(show(2, 80, 3), "fps=0.0 binds=2048(40ns +3 slow)");
        assert_eq!(show(0, 0, 1), "fps=0.0 binds=2048(+1 slow)");
        assert_eq!(show(0, 0, 0), "fps=0.0 binds=2048");
    }

    #[test]
    fn nanosecond_units_show_as_milliseconds() {
        let fields = vec![Field { label: "gpu-direct", counters: vec![&BYTES], show: Show::Nanos }];
        let now = [Totals { events: 120, units: 812_400_000, ticks: 0, slow: 0 }];
        let text = line(&fields, &[Totals::default()], &now, Phases::default(), Phases::default(), 1.0, 1.0);
        assert_eq!(text, "fps=0.0 gpu-direct=120/812.4ms");
    }

    #[test]
    fn a_second_without_frames_still_has_a_line() {
        let fields = vec![Field { label: "binds", counters: vec![&BINDS], show: Show::Events }];
        let text = line(&fields, &[Totals::default()], &[Totals { events: 12_345, units: 0, ticks: 0, slow: 0 }], Phases::default(), Phases::default(), 1.0, 1.0);
        assert_eq!(text, "fps=0.0 binds=12.3k");
    }
}
