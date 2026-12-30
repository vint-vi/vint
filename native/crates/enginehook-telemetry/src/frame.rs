//! The frame boundary: per-frame differences, folded into a window that the
//! reporter thread formats and writes.

use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use crate::clock;
use crate::counter::{Counter, Totals};
use crate::report::{Report, Row, Sink};

#[derive(Clone, Copy, Default)]
struct Acc {
    events: u64,
    events_max: u64,
    units: u64,
    units_max: u64,
    ticks: u64,
    ticks_max: u64,
}

impl Acc {
    fn fold(&mut self, f: Totals) {
        self.events += f.events;
        self.events_max = self.events_max.max(f.events);
        self.units += f.units;
        self.units_max = self.units_max.max(f.units);
        self.ticks += f.ticks;
        self.ticks_max = self.ticks_max.max(f.ticks);
    }
}

/// Turns running totals into per-frame numbers over a window of frames.
/// The global [`frame_end`] drives one; tests drive their own.
pub struct Aggregator {
    counters: Vec<&'static Counter>,
    prev: Vec<Totals>,
    acc: Vec<Acc>,
    window_frames: u32,
    frames: u32,
    window_start: (Instant, u64),
    last_frame: Option<Instant>,
    frame_ns: u64,
    frame_ns_max: u64,
}

impl Aggregator {
    pub fn new(window_frames: u32) -> Self {
        Self {
            counters: Vec::new(),
            prev: Vec::new(),
            acc: Vec::new(),
            window_frames: window_frames.max(1),
            frames: 0,
            window_start: (Instant::now(), clock::ticks()),
            last_frame: None,
            frame_ns: 0,
            frame_ns_max: 0,
        }
    }

    /// Adds counters; a counter already present is skipped.
    pub fn register(&mut self, counters: &[&'static Counter]) {
        for &c in counters {
            if self.counters.iter().any(|k| std::ptr::eq(*k, c)) {
                continue;
            }
            self.counters.push(c);
            self.prev.push(c.totals());
            self.acc.push(Acc::default());
        }
    }

    /// Closes one frame. Returns the window's report when it is full. The
    /// first call only sets the baseline.
    pub fn frame_end(&mut self) -> Option<Report> {
        let now = (Instant::now(), clock::ticks());
        let Some(last) = self.last_frame.replace(now.0) else {
            self.restart(now);
            return None;
        };
        let ns = now.0.duration_since(last).as_nanos() as u64;
        self.frame_ns += ns;
        self.frame_ns_max = self.frame_ns_max.max(ns);
        for (i, c) in self.counters.iter().enumerate() {
            let t = c.totals();
            self.acc[i].fold(t.since(self.prev[i]));
            self.prev[i] = t;
        }
        self.frames += 1;
        if self.frames < self.window_frames {
            return None;
        }
        let report = self.report(now);
        self.restart(now);
        Some(report)
    }

    fn restart(&mut self, now: (Instant, u64)) {
        self.window_start = now;
        self.frames = 0;
        self.frame_ns = 0;
        self.frame_ns_max = 0;
        self.acc.iter_mut().for_each(|a| *a = Acc::default());
        for (i, c) in self.counters.iter().enumerate() {
            self.prev[i] = c.totals();
        }
    }

    fn report(&self, now: (Instant, u64)) -> Report {
        let frames = f64::from(self.frames);
        let ms_per_tick = 1.0 / clock::rate(self.window_start, now) / 1e6;
        let rows = self
            .counters
            .iter()
            .zip(&self.acc)
            .filter(|(_, a)| a.events != 0)
            .map(|(c, a)| Row {
                name: c.name(),
                events_avg: a.events as f64 / frames,
                events_total: a.events,
                events_max: a.events_max,
                units_avg: a.units as f64 / frames,
                units_total: a.units,
                units_max: a.units_max,
                ms_avg: a.ticks as f64 * ms_per_tick / frames,
                ms_max: a.ticks_max as f64 * ms_per_tick,
            })
            .collect();
        Report {
            frames: self.frames,
            frame_ms_avg: self.frame_ns as f64 / 1e6 / frames,
            frame_ms_max: self.frame_ns_max as f64 / 1e6,
            dropped: 0,
            rows,
        }
    }
}

struct Global {
    agg: Aggregator,
    tx: Option<SyncSender<Report>>,
    dropped: u64,
}

static GLOBAL: Mutex<Option<Global>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Global) -> R) -> R {
    let mut g = GLOBAL.lock().unwrap_or_else(PoisonError::into_inner);
    let g = g.get_or_insert_with(|| Global { agg: Aggregator::new(60), tx: None, dropped: 0 });
    f(g)
}

/// The registered counter called `name`.
pub(crate) fn counter(name: &str) -> Option<&'static Counter> {
    with(|g| g.agg.counters.iter().copied().find(|counter| counter.name() == name))
}

/// Registers a crate's `COUNTERS`. Call once per crate at startup.
pub fn register(counters: &[&'static Counter]) {
    with(|g| g.agg.register(counters));
}

/// Starts the reporter thread: one report every `window_frames` frames,
/// formatted and written by `sink` off the frame path.
pub fn start(window_frames: u32, mut sink: Box<dyn Sink>) {
    let (tx, rx) = sync_channel::<Report>(8);
    std::thread::Builder::new()
        .name("enginehook-telemetry".into())
        .spawn(move || {
            for report in rx {
                sink.write(&report);
            }
        })
        .expect("telemetry: spawn the reporter thread");
    with(|g| {
        g.agg.window_frames = window_frames.max(1);
        g.tx = Some(tx);
    });
}

/// Closes a frame. Call once per presented frame, from the present path.
pub fn frame_end() {
    let (frame, at, wall, cpu) = crate::perf::presented();
    crate::frame_times::presented(frame, at, wall, cpu);
    crate::reload::frame(frame, wall);
    crate::ab::presented(frame);
    let _cycles = crate::frame_cpu::presented(frame, at, cpu);
    #[cfg(windows)]
    crate::hitch::presented(frame, at, wall, _cycles);
    with(|g| {
        let Some(mut report) = g.agg.frame_end() else { return };
        let Some(tx) = &g.tx else { return };
        report.dropped = g.dropped;
        match tx.try_send(report) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => g.dropped += 1,
            Err(TrySendError::Disconnected(_)) => g.tx = None,
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    static DRAWS: Counter = Counter::new("test/draws");
    static IDLE: Counter = Counter::new("test/idle");

    #[test]
    fn a_window_reports_per_frame_average_and_max() {
        let mut agg = Aggregator::new(3);
        agg.register(&[&DRAWS, &IDLE, &DRAWS]);
        DRAWS.add(100); // before the baseline: not counted
        assert!(agg.frame_end().is_none());
        for n in [1u64, 5, 3] {
            for _ in 0..n {
                DRAWS.add(10);
            }
            if let Some(r) = agg.frame_end() {
                assert_eq!(r.frames, 3);
                assert_eq!(r.rows.len(), 1, "idle counters are left out");
                let row = &r.rows[0];
                assert_eq!(row.name, "test/draws");
                assert_eq!(row.events_avg, 3.0);
                assert_eq!(row.events_max, 5);
                assert_eq!(row.events_total, 9, "exact total over the three frames");
                assert_eq!(row.units_total, 90);
                assert_eq!(row.units_avg, 30.0);
                assert_eq!(row.units_max, 50);
                return;
            }
        }
        panic!("no report after three frames");
    }
}
