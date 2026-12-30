//! Live frame pacing preference and the single outstanding native present.
use crate::framegen::smooth::Clock;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;

static OVERRIDE: AtomicU8 = AtomicU8::new(0);
static ACTIVE: AtomicU8 = AtomicU8::new(0);

fn profiling() -> bool {
    crate::runtime_v3::profile() && crate::play_profile::active()
}

/// Call-entry error is separate from the producer missing a predicted slot.
pub(crate) fn deadline(due: Instant) {
    if !profiling() {
        return;
    }
    use crate::runtime_v3::{PACE_EARLY_US, PACE_LATE_US, PACE_PRESENTS};
    let now = Instant::now();
    PACE_PRESENTS.fetch_add(1, Relaxed);
    if now >= due {
        PACE_LATE_US.fetch_add((now - due).as_micros() as u64, Relaxed);
    } else {
        PACE_EARLY_US.fetch_add((due - now).as_micros() as u64, Relaxed);
    }
}

pub(crate) fn occupancy(pending: usize) {
    if profiling() {
        crate::runtime_v3::PACE_PENDING.fetch_add(pending as u64, Relaxed);
        crate::runtime_v3::PACE_SAMPLES.fetch_add(1, Relaxed);
    }
}

#[derive(Clone, Copy)]
struct Sample {
    session: u64,
    chain: usize,
    present: u32,
    refresh: u32,
    qpc: i64,
}

impl Sample {
    fn interval(self, prev: Self, frequency: i64) -> Option<u64> {
        if self.session != prev.session
            || self.chain != prev.chain
            || self.present.wrapping_sub(prev.present) != 1
            || self.refresh.wrapping_sub(prev.refresh) >= (1 << 31)
            || self.refresh == prev.refresh
            || self.qpc <= prev.qpc
            || prev.qpc <= 0
            || frequency <= 0
        {
            return None;
        }
        let us = i128::from(self.qpc - prev.qpc) * 1_000_000 / i128::from(frequency);
        u64::try_from(us).ok().filter(|us| *us > 0)
    }
}

/// SyncQPCTime timestamps SyncRefreshCount. Only use that timestamp when
/// DXGI identifies it as the refresh of the displayed picture as well.
pub(crate) fn display(chain: &IDXGISwapChain3) {
    use crate::runtime_v3::{DISPLAY_INTERVALS, DISPLAY_INVALID, DISPLAY_SKIPS, DISPLAY_US};
    use windows::Win32::Graphics::Dxgi::DXGI_FRAME_STATISTICS;
    use windows::core::Interface;
    use windows_sys::Win32::System::Performance::QueryPerformanceFrequency;
    static FREQ: OnceLock<i64> = OnceLock::new();
    static PREVIOUS: std::sync::Mutex<Option<Sample>> = std::sync::Mutex::new(None);
    if !profiling() {
        return;
    }
    let session = crate::play_profile::session();
    let freq = *FREQ.get_or_init(|| {
        let mut ticks = 0;
        // SAFETY: writable output, frequency is constant over system uptime.
        unsafe { QueryPerformanceFrequency(&mut ticks) };
        ticks
    });
    let mut stats = DXGI_FRAME_STATISTICS::default();
    let mut previous = PREVIOUS.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the presenter owns a live swap chain throughout the query.
    if unsafe { chain.GetFrameStatistics(&mut stats) }.is_err()
        || freq <= 0
        || stats.SyncQPCTime <= 0
        || stats.PresentCount == 0
        || stats.PresentRefreshCount != stats.SyncRefreshCount
    {
        *previous = None;
        DISPLAY_INVALID.fetch_add(1, Relaxed);
        return;
    }
    let sample = Sample {
        session,
        chain: chain.as_raw() as usize,
        present: stats.PresentCount,
        refresh: stats.PresentRefreshCount,
        qpc: stats.SyncQPCTime,
    };
    if let Some(us) = previous
        .replace(sample)
        .and_then(|prev| sample.interval(prev, freq))
    {
        DISPLAY_US.fetch_add(us, Relaxed);
        DISPLAY_INTERVALS.fetch_add(1, Relaxed);
    } else {
        DISPLAY_SKIPS.fetch_add(1, Relaxed);
    }
}

const SMOOTH: u8 = 1;
const PLUS: u8 = 2;
const ENGINEHOOK: u8 = 3;

/// 0 Immediate, 1 Smooth, 2 Smooth+, 3 EngineHook. None restores the launcher preference.
pub fn ask(mode: Option<u8>) {
    let next = mode.map_or(0, |v| 1 + v.min(ENGINEHOOK));
    if OVERRIDE.swap(next, Relaxed) != next {
        crate::frame::enginehook::reset();
    }
}

fn mode() -> u8 {
    static LAUNCH: OnceLock<u8> = OnceLock::new();
    match OVERRIDE.load(Relaxed) {
        0 => *LAUNCH.get_or_init(|| launch(std::env::var("VINT_FG_SCHEDULER").ok().as_deref())),
        asked => asked - 1,
    }
}

fn launch(value: Option<&str>) -> u8 {
    match value {
        Some("immediate") => 0,
        Some("smooth+") => PLUS,
        Some("enginehook") => ENGINEHOOK,
        _ => SMOOTH,
    }
}

/// Smooth or Smooth+.
pub(crate) fn requested() -> bool {
    matches!(mode(), SMOOTH | PLUS)
}

/// The EngineHook cap has no buffered presentation worker.
pub(crate) fn enginehook() -> bool {
    mode() == ENGINEHOOK
}

/// Smooth+ is asked for. The swap chain made now gets its present queue.
pub(crate) fn plus_asked() -> bool {
    mode() == PLUS
}

/// Smooth+: pictures are timed by when the game began them ([`crate::motion`]).
/// It needs the queue made with the swap chain. Chosen in play without one,
/// it is Smooth until the next start.
pub(crate) fn plus() -> bool {
    plus_asked() && crate::present_queue::current().is_some()
}

pub(crate) fn active(smooth: bool) {
    ACTIVE.store(if smooth { SMOOTH } else { 0 }, Relaxed);
}

pub(crate) fn active_plus() {
    ACTIVE.store(PLUS, Relaxed);
}

/// Last actual presentation path, including unsupported generators and fallbacks.
pub fn status() -> &'static str {
    match ACTIVE.load(Relaxed) {
        PLUS => "Smooth+",
        SMOOTH => "Smooth",
        _ if enginehook() => "EngineHook",
        _ => "Immediate",
    }
}

/// The picture's copy on the present queue, and the value behind it.
type Copied = (std::sync::Arc<crate::present_queue::PresentQueue>, u64);

struct Job {
    chain: IDXGISwapChain3,
    /// Smooth+: timed here, once the card has finished the picture.
    copied: Option<(
        Copied,
        std::sync::Arc<std::sync::Mutex<crate::motion::Clock>>,
    )>,
    due: Instant,
    /// Smooth+ or a trace: the frame's start, when it was ready and how long our own
    /// queue had held it up by then.
    timed: Option<(crate::motion::Start, Instant, Duration)>,
    frame: u64,
    flown: u64,
    air: u64,
}

struct Worker {
    send: mpsc::SyncSender<Job>,
    done: mpsc::Receiver<()>,
}

impl Worker {
    fn start() -> std::io::Result<Self> {
        let (send, jobs) = mpsc::sync_channel::<Job>(1);
        let (finish, done) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("native-present".into())
            .spawn(move || {
                while let Ok(mut job) = jobs.recv() {
                    if let (Some(((queue, value), clock)), Some((start, ready, blocked))) =
                        (&job.copied, &mut job.timed)
                    {
                        queue.wait(*value);
                        *ready = Instant::now();
                        job.due = (clock.lock().unwrap_or_else(|e| e.into_inner()))
                            .due(*start, *ready, *blocked)
                            .unwrap_or(*ready);
                    }
                    crate::frame::pace_sleep(job.due.saturating_duration_since(Instant::now()));
                    deadline(job.due);
                    crate::host::present_original(&job.chain, job.frame, job.flown, job.air, false);
                    display(&job.chain);
                    if let Some((start, ready, blocked)) = job.timed {
                        crate::motion::record(start, ready, job.due, blocked);
                    }
                    drop(job);
                    if finish.send(()).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self { send, done })
    }
}

#[derive(Default)]
pub(crate) struct Native {
    worker: Option<Worker>,
    pending: bool,
    last: Option<Instant>,
    clock: Clock,
    motion: std::sync::Arc<std::sync::Mutex<crate::motion::Clock>>,
    drained: Duration,
    failed: bool,
}

impl Native {
    // Complete the flip before anyone resizes, queries the current index or
    // hands the chain to a generator. No worker takes the presenter lock.
    pub(crate) fn drain(&mut self) {
        if std::mem::take(&mut self.pending) {
            let start = (crate::runtime_v2::pacing()
                || crate::runtime_v2::profile()
                || crate::runtime_v3::pacing()
                || plus()
                || profiling())
            .then(Instant::now);
            let done = &self.worker.as_ref().unwrap().done;
            let complete = if profiling() {
                let ready = done.try_recv();
                occupancy(usize::from(matches!(ready, Err(mpsc::TryRecvError::Empty))));
                ready.is_ok() || done.recv().is_ok()
            } else {
                done.recv().is_ok()
            };
            if !complete {
                self.failed = true;
                tracing::error!("native present worker stopped, reverting to Immediate");
            }
            if let Some(start) = start {
                self.drained = start.elapsed();
            }
        }
    }

    pub(crate) fn reset(&mut self) {
        self.last = None;
        self.clock = Clock::default();
        self.motion = Default::default();
        self.drained = Duration::ZERO;
    }

    pub(crate) fn queue(
        &mut self,
        chain: &IDXGISwapChain3,
        copied: Option<Copied>,
        frame: u64,
        flown: u64,
        air: u64,
    ) -> bool {
        debug_assert!(!self.pending);
        if self.failed {
            return false;
        }
        if self.worker.is_none() {
            match Worker::start() {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    tracing::warn!(%error, "cannot start Smooth, using Immediate");
                    self.failed = true;
                    return false;
                }
            }
        }
        let now = Instant::now();
        let interval = self
            .last
            .replace(now)
            .map(|last| now - last)
            .unwrap_or(Duration::from_micros(16667));
        if interval > Duration::from_millis(250) {
            self.clock = Clock::default();
            self.motion = Default::default();
            return false;
        }
        let drained = std::mem::take(&mut self.drained);
        let start = plus().then(crate::motion::shown).flatten();
        let due = if start.is_some() {
            self.clock = Clock::default();
            now
        } else {
            // Smooth, or a picture the game did not simulate (menus).
            self.motion = Default::default();
            self.clock.playback(
                now,
                interval,
                true,
                crate::frame::output_interval(),
                drained,
            )[0]
        };
        let job = Job {
            chain: chain.clone(),
            copied: (copied.filter(|_| start.is_some()))
                .map(|copied| (copied, self.motion.clone())),
            due,
            timed: start
                .or_else(crate::motion::traced)
                .map(|start| (start, now, drained)),
            frame,
            flown,
            air,
        };
        self.pending = self.worker.as_ref().unwrap().send.send(job).is_ok();
        self.failed = !self.pending;
        if self.pending && start.is_some() {
            active_plus();
        } else {
            active(self.pending);
        }
        self.pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_modes() {
        for (value, expected) in [
            (None, SMOOTH),
            (Some("immediate"), 0),
            (Some("smooth"), SMOOTH),
            (Some("smooth+"), PLUS),
            (Some("enginehook"), ENGINEHOOK),
        ] {
            assert_eq!(launch(value), expected);
        }
    }

    #[test]
    fn runtime_v3_display_requires_consecutive_samples() {
        let prev = Sample {
            session: 1,
            chain: 2,
            present: 3,
            refresh: 4,
            qpc: 100,
        };
        let next = Sample {
            present: 4,
            refresh: 6,
            qpc: 300,
            ..prev
        };
        assert_eq!(next.interval(prev, 10_000), Some(20_000));
        for invalid in [
            Sample { session: 2, ..next },
            Sample { chain: 3, ..next },
            Sample { present: 5, ..next },
            Sample { refresh: 4, ..next },
            Sample { refresh: 3, ..next },
            Sample { qpc: 90, ..next },
            prev,
        ] {
            assert_eq!(invalid.interval(prev, 10_000), None);
        }
        assert_eq!(next.interval(prev, 0), None);
    }
}
