//! Slow-path timers and cumulative counters. No clocks read while off.
use super::{AtomicU64, Event, Instant, Relaxed, send, session};

#[derive(Clone, Copy)]
pub(crate) struct Timer {
    pub(crate) id: u64,
    start: Instant,
}

impl Timer {
    #[inline]
    pub(crate) fn begin() -> Option<Self> {
        let id = session();
        (id != 0).then(|| Self {
            id,
            start: Instant::now(),
        })
    }

    pub(crate) fn elapsed(self, end: Instant) -> u64 {
        end.saturating_duration_since(self.start).as_micros() as u64
    }
}

static PACE_US: AtomicU64 = AtomicU64::new(0);
static PIPELINE_US: AtomicU64 = AtomicU64::new(0);
static PIPELINE_COUNT: AtomicU64 = AtomicU64::new(0);
static IO_REQUESTS: AtomicU64 = AtomicU64::new(0);
static IO_ERRORS: AtomicU64 = AtomicU64::new(0);
static IO_BYTES: AtomicU64 = AtomicU64::new(0);
static IO_US: AtomicU64 = AtomicU64::new(0);
static IO_QUEUE_US: AtomicU64 = AtomicU64::new(0);
static IO_REFUSED: AtomicU64 = AtomicU64::new(0);
static IO_ACTIVE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn pace(timer: Option<Timer>) {
    if let Some(t) = timer
        && t.id == session()
    {
        PACE_US.fetch_add(t.elapsed(Instant::now()), Relaxed);
    }
}

pub(crate) fn pipeline_wait(timer: Timer, kind: &'static str, key: &str) {
    if timer.id != session() {
        return;
    }
    let at = Instant::now();
    let cost_us = timer.elapsed(at);
    PIPELINE_US.fetch_add(cost_us, Relaxed);
    PIPELINE_COUNT.fetch_add(1, Relaxed);
    if cost_us >= 2_000 {
        let key = u128::from_str_radix(key, 16).unwrap_or(0);
        send(
            timer.id,
            Event::Pipeline {
                at,
                cost_us,
                kind,
                key,
            },
        );
    }
}

/// A worker's complete request, including mip landing. Cumulative worker
/// times may overlap one another, the title, and GPU execution.
pub struct StorageJob(Timer);

impl StorageJob {
    pub fn begin(queued_us: impl FnOnce() -> u64) -> Option<Self> {
        let t = Timer::begin()?;
        IO_QUEUE_US.fetch_add(queued_us(), Relaxed);
        IO_ACTIVE.fetch_add(1, Relaxed);
        Some(Self(t))
    }

    pub fn finish(self, bytes: u64, success: bool) {
        if self.0.id != session() {
            return;
        }
        IO_US.fetch_add(self.0.elapsed(Instant::now()), Relaxed);
        IO_REQUESTS.fetch_add(1, Relaxed);
        if success {
            IO_BYTES.fetch_add(bytes, Relaxed);
        } else {
            IO_ERRORS.fetch_add(1, Relaxed);
        }
    }
}

impl Drop for StorageJob {
    fn drop(&mut self) {
        IO_ACTIVE.fetch_sub(1, Relaxed);
    }
}

pub fn storage_refused() {
    if super::active() {
        IO_REFUSED.fetch_add(1, Relaxed);
    }
}

pub(super) fn active_jobs() -> u64 {
    IO_ACTIVE.load(Relaxed)
}

pub(crate) fn counts() -> [u64; 9] {
    [
        &PACE_US,
        &PIPELINE_US,
        &PIPELINE_COUNT,
        &IO_REQUESTS,
        &IO_ERRORS,
        &IO_BYTES,
        &IO_US,
        &IO_QUEUE_US,
        &IO_REFUSED,
    ]
    .map(|n| n.load(Relaxed))
}
