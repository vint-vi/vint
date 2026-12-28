use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

static LATE: OnceLock<Refresh> = OnceLock::new();
const BUDGET: Duration = Duration::from_micros(500);

pub(super) struct Refresh {
    wake: SyncSender<u64>,
    next: AtomicU64,
    published: AtomicU64,
}

impl Refresh {
    fn new() -> (Self, Receiver<u64>) {
        let (wake, rx) = sync_channel(1);
        (
            Self {
                wake,
                next: AtomicU64::new(1),
                published: AtomicU64::new(0),
            },
            rx,
        )
    }

    fn request(&self, budget: Duration) -> bool {
        let start = Instant::now();
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        if self.wake.try_send(ticket).is_err() {
            return false;
        }
        while self.published.load(Ordering::Acquire) != ticket {
            if start.elapsed() >= budget {
                return false;
            }
            std::thread::yield_now();
        }
        true
    }
}

fn enabled(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_none_or(|v| v != "0")
}

pub(super) fn period() -> Duration {
    if enabled(std::env::var_os("VINT_INPUT_FAST").as_deref()) {
        Duration::from_millis(2)
    } else {
        super::POLL
    }
}

pub(super) fn start() -> Option<Receiver<u64>> {
    if enabled(std::env::var_os("VINT_INPUT_LATE").as_deref()) {
        let (refresh, rx) = Refresh::new();
        LATE.set(refresh).ok()?;
        Some(rx)
    } else {
        None
    }
}

pub(super) fn published(ticket: Option<u64>) {
    if let Some(ticket) = ticket {
        LATE.get()
            .unwrap()
            .published
            .store(ticket, Ordering::Release);
    }
}

// Never initialise GameInput from the tick, or run device callbacks on it.
pub fn before_tick() {
    if let Some(refresh) = LATE.get() {
        #[cfg(feature = "bench")]
        let start = Instant::now();
        let _ready = refresh.request(BUDGET);
        #[cfg(feature = "bench")]
        if timing() {
            tracing::info!(
                wait_us = start.elapsed().as_micros() as u64,
                ready = _ready,
                "GameInput refresh"
            );
        }
    }
}

#[cfg(feature = "bench")]
fn timing() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("VINT_INPUT_TIMING").is_some_and(|v| v == "1"))
}

#[cfg(feature = "bench")]
pub(super) fn record_age(age: Duration) {
    if timing() {
        tracing::info!(age_us = age.as_micros() as u64, "GameInput pad sample");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_defaults_on_with_explicit_opt_out() {
        assert!(enabled(None));
        assert!(enabled(Some("1".as_ref())));
        assert!(!enabled(Some("0".as_ref())));
    }

    #[test]
    fn stale_completion_cannot_acknowledge_a_new_sample() {
        let (refresh, rx) = Refresh::new();
        assert!(!refresh.request(Duration::ZERO));
        assert!(!refresh.request(Duration::from_secs(1))); // bounded queue is full
        let stale = rx.recv().unwrap();
        refresh.published.store(stale, Ordering::Release);
        assert!(!refresh.request(Duration::ZERO));
        assert_ne!(rx.recv().unwrap(), stale);
        std::thread::scope(|s| {
            let r = &refresh;
            s.spawn(move || {
                let ticket = rx.recv_timeout(Duration::from_secs(2)).unwrap();
                assert_ne!(ticket, stale);
                r.published.store(ticket, Ordering::Release);
            });
            assert!(refresh.request(Duration::from_secs(2)));
        });
    }
}
