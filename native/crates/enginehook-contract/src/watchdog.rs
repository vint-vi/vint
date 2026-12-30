//! The stall watchdog: a thread that wakes once a second, reads the progress
//! counters ([`crate::progress`]) and, when nothing has moved for
//! [`STALL_SECONDS`] (60), writes the stall report and stops
//! by name (`seam=watchdog refusal=present-stalled`; before a real screen,
//! `boot-stalled` when frames go on and an input arrived that no work
//! answered: a start screen waiting for a key is not a stall; and
//! `storage-wait-stalled` when a thread waits for a disk load and none
//! completed for two minutes; `disk-work-stalled` when one disk call of the
//! preparation has not returned for ten minutes ([`crate::progress::DiskWork`]);
//! `preparation-stalled` when the preparation before play made no progress
//! for ten minutes; or,
//! after a real screen, `load-stalled` when frames go on but no load step
//! moves while work is pending: [`crate::pending`]).
//!
//! It only stops. It never signals, times out, resets or retires anything a
//! wait depends on: a stall is a port defect to read in the log, not a state
//! to unblock. While a thread waits for a disk load, the other rules wait for
//! those two minutes too: a drive that wakes up is not a hang. If the title's main
//! loop is the one held, its own watchdog still ends the run after 30 seconds
//! (`title-hang-watchdog`, with the same stall report). A minute, not less: work that is only slow must never be stopped.
//!
//! The report, bounded: the progress counters, the preparation step before
//! play ([`crate::boot_step`]), each wait of ours in progress (with the
//! fence's completed value where known); then the `STRICT STOP` line, flushed;
//! then every thread's stack with its CPU time over a short span (a spinning
//! thread from a blocked one; the loader registers it,
//! [`set_thread_report`]) and the book report. The stacks come after the line
//! because walking them can fault, and a fault ends the process.
//!
//! Fixed values, no runtime switch. It is a diagnostic, never a path.

use std::fmt::Write as _;
use std::sync::OnceLock;

use crate::progress::{self, Progress, Signal, Stall, Watch};
use crate::refusal::{Refusal, Value, stop_reporting};
use crate::screen::{Stats, Watcher};

/// Default seconds without progress before a stop.
pub const STALL_SECONDS: u64 = 60;
/// Default draws per frame that mark a real screen.
pub const MENU_DRAWS: u64 = 32;

/// Appends every other thread's state (stack, CPU time, name) to `out`, one
/// item per line, newline-terminated, bounded. May take a few seconds (it
/// samples CPU time); must not wait on a lock our threads hold.
pub type ThreadReport = fn(&mut String);

static THREADS: OnceLock<ThreadReport> = OnceLock::new();

static TICK: OnceLock<fn()> = OnceLock::new();

/// A report of another crate run on the watchdog's thread at every wake (the
/// backend's submission ledger). The first registration wins; it only reports.
pub fn set_tick(tick: fn()) {
    let _ = TICK.set(tick);
}

/// Registers the thread report. The first registration wins.
pub fn set_thread_report(report: ThreadReport) {
    let _ = THREADS.set(report);
}

/// Starts the watchdog once (a second call does nothing).
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    // Fixed values, no runtime switch: a stall always stops by name.
    let (seconds, menu) = (STALL_SECONDS, MENU_DRAWS);
    let spawned = std::thread::Builder::new().name("enginehook-watchdog".to_owned()).spawn(move || run(seconds, menu));
    match spawned {
        Ok(_) => crate::elog!(hang, info, seconds, menu_draws = menu, "watchdog on"),
        Err(error) => crate::elog!(hang, error, %error, "watchdog thread not started: a stall will not stop by name"),
    }
}

fn run(seconds: u64, menu: u64) {
    let mut watch = Watch::new(seconds * 1000, menu, progress::now_ms(), progress::snapshot());
    let mut screen = Watcher::default();
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let now = progress::now_ms();
        let sample = progress::snapshot();
        if let Some(tick) = TICK.get() {
            tick();
        }
        let stall = watch.check(now, sample, crate::pending::total);
        screen.tick(now, watch.booted);
        if let Some(stall) = stall {
            stall_stop(stall, &watch, now, sample, &mut screen);
        }
    }
}

/// The report text (pure apart from the registered sources): the header and
/// the progress lines.
pub fn header(stall: Stall, watch: &Watch, now_ms: u64, p: &Progress) -> String {
    let (work, present) = watch.idle(now_ms);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "[hang] watchdog: {} after {} s without progress; the report and the STRICT STOP follow, then the threads",
        stall.refusal(),
        stall.limit_ms(watch.limit_ms) / 1000
    );
    let _ = writeln!(
        out,
        "[hang] progress: {p}; last work {work} ms ago, last present {present} ms ago; draws/frame now {} best {} (a real screen is >= {}), booted={}",
        watch.recent_draws, watch.best_draws, watch.menu_draws, watch.booted
    );
    out.push_str("[hang] signals:");
    for (i, (signal, name)) in progress::SIGNALS.into_iter().enumerate() {
        let _ = write!(out, " {name}={} ({} ms ago)", p.get(signal), now_ms.saturating_sub(watch.moved_ms[i]));
    }
    out.push('\n');
    out
}

/// The registered thread report, each line prefixed with `lead`; nothing
/// without one. A panic inside it is caught and named.
#[cold]
pub fn thread_report(lead: &str) -> String {
    let Some(threads) = THREADS.get() else { return String::new() };
    let mut more = String::new();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| threads(&mut more)));
    if caught.is_err() {
        more.push_str("thread report panicked\n");
    }
    crate::sink::tagged(lead, &more)
}

/// The progress counters and our waits now, each line prefixed with `lead`:
/// what a stall report says without the watchdog's own history (the crash
/// handler's report for the title's own hang watchdog).
#[cold]
pub fn progress_report(lead: &str) -> String {
    let mut text = format!("{lead}progress: {}\n", progress::snapshot());
    progress::render_waits(&format!("{lead}wait: "), &mut text);
    text
}

/// How long a stall waits for a fresh screen sample while frames are still
/// presented (the next present records it).
const SCREEN_WAIT_MS: u64 = 1_000;

#[cold]
fn stall_stop(stall: Stall, watch: &Watch, now_ms: u64, p: Progress, screen: &mut Watcher) -> ! {
    let (_, since_present) = watch.idle(now_ms);
    let shown: Option<(Stats, u64)> = screen.at_stall(now_ms, since_present < 2_000, SCREEN_WAIT_MS);
    let mut text = header(stall, watch, now_ms, &p);
    match shown {
        Some((s, age)) => {
            let _ = writeln!(text, "[hang] {s} (sample {age} ms old)");
        }
        None => text.push_str("[hang] screen=unknown (no sample taken)\n"),
    }
    progress::render_waits("[hang] wait: ", &mut text);
    crate::pending::render("[hang] pending ", &mut text);
    crate::boot_step::render("[hang] preparing ", &mut text);
    crate::sink::urgent(&text);
    let (work, present) = watch.idle(now_ms);
    stop_reporting(
        "watchdog",
        Refusal::new(stall.refusal()),
        &[
            ("seconds", Value::U(stall.limit_ms(watch.limit_ms) / 1000)),
            ("presents", Value::U(p.get(Signal::Present))),
            ("draws-per-frame", Value::U(watch.recent_draws)),
            ("best-draws-per-frame", Value::U(watch.best_draws)),
            ("creates", Value::U(p.get(Signal::Create))),
            ("psos", Value::U(p.get(Signal::Pso))),
            ("shaders", Value::U(p.get(Signal::Shader))),
            ("file-reads", Value::U(p.get(Signal::FileRead))),
            ("loads", Value::U(p.get(Signal::Load))),
            ("conversions", Value::U(p.get(Signal::Convert))),
            ("inputs", Value::U(p.get(Signal::Input))),
            ("since-unanswered-input-ms", Value::U(watch.unanswered_input_ms.map_or(0, |at| now_ms.saturating_sub(at)))),
            ("pending", Value::U(watch.pending)),
            ("since-work-ms", Value::U(work)),
            ("since-present-ms", Value::U(present)),
            ("screen", Value::Name(shown.map_or("unknown", |(s, _)| s.class.name()))),
            ("screen-age-ms", Value::U(shown.map_or(0, |(_, age)| age))),
        ],
        || crate::sink::urgent(&thread_report("[hang] ")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    static WRITTEN: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

    /// The stop is written before the thread report and once, and it goes on
    /// when the report fails.
    #[test]
    fn a_stop_is_named_before_a_report_that_fails() {
        crate::sink::set_urgent(|text| WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).push_str(text));
        let stopped = std::panic::catch_unwind(|| {
            stop_reporting("test/watchdog", Refusal::new("test-stalled"), &[], || {
                crate::sink::urgent("[hang] the report starts\n");
                panic!("the report failed");
            })
        })
        .unwrap_err();
        let line = stopped.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(line.starts_with("STRICT STOP seam=test/watchdog refusal=test-stalled"), "{line}");
        let written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(written.matches(&line).count(), 1, "{written}");
        assert!(written.find(&line) < written.find("[hang] the report starts"), "{written}");
        assert!(written.contains("[hang] the report starts"), "{written}");
    }

    #[test]
    fn the_header_names_the_stall_and_the_counters() {
        let mut p = Progress::default();
        p.counts[Signal::Present as usize] = 600;
        p.counts[Signal::Draws as usize] = 1800;
        p.counts[Signal::Input as usize] = 1;
        let mut w = Watch::new(20_000, 32, 0, Progress::default());
        let stall = (1..=21).find_map(|s| {
            let mut q = p;
            q.counts[0] = 30 * s;
            q.counts[1] = 90 * s;
            w.step(s * 1000, q)
        });
        assert_eq!(stall, Some(Stall::BootStalled));
        let text = header(Stall::BootStalled, &w, 21_000, &p);
        assert!(text.starts_with("[hang] watchdog: boot-stalled after 20 s"), "{text}");
        assert!(text.contains("presents=600 draws=1800"), "{text}");
        assert!(text.contains("draws/frame now 3 best 3 (a real screen is >= 32), booted=false"), "{text}");
    }
}
