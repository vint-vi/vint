//! CPU-side measurements for VINT_REFRESH_STATS. An accepted registration
//! cannot tell us whether the SDK actually marked each displayed picture.
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Default, Debug, PartialEq)]
pub(crate) struct Window {
    pub(crate) ticks: u32,
    pub(crate) input_max_us: u64,
    pub(crate) ends: u32,
    pub(crate) registrations: u32,
    pub(crate) errors: u32,
    pub(crate) entry_gap_max_us: u64,
    pub(crate) prepare_max_us: u64,
    pub(crate) hold_us: u64,
    pub(crate) hold_max_us: u64,
    pub(crate) present_max_us: u64,
}

pub(crate) enum Event {
    Input(Duration),
    End,
    Registered,
    Error,
    Proxy {
        gap: Duration,
        prepare: Duration,
        hold: Duration,
        present: Duration,
    },
}

impl Window {
    fn record(&mut self, event: Event) {
        let peak = |max: &mut u64, time: Duration| *max = (*max).max(time.as_micros() as u64);
        match event {
            Event::Input(delay) => {
                self.ticks += 1;
                peak(&mut self.input_max_us, delay);
            }
            Event::End => self.ends += 1,
            Event::Registered => self.registrations += 1,
            Event::Error => self.errors += 1,
            Event::Proxy {
                gap,
                prepare,
                hold,
                present,
            } => {
                peak(&mut self.entry_gap_max_us, gap);
                peak(&mut self.prepare_max_us, prepare);
                self.hold_us += hold.as_micros() as u64;
                peak(&mut self.hold_max_us, hold);
                peak(&mut self.present_max_us, present);
            }
        }
    }
}

static WINDOW: OnceLock<Mutex<Window>> = OnceLock::new();

/// Only the opt-in DXGI sampler starts recording. Hold no lock across
/// simulation, driver waits, graphics calls or tracing.
pub(crate) fn sample() -> Window {
    let window = WINDOW.get_or_init(Default::default);
    std::mem::take(&mut *window.lock().unwrap_or_else(|e| e.into_inner()))
}

pub(crate) fn start() -> Option<Instant> {
    WINDOW.get().map(|_| Instant::now())
}

/// The usual counters only include calls that return. Record the outstanding
/// call in the stall report too, including during a separate DRED run.
pub(crate) fn watching(what: crate::stall::Doing) -> Option<crate::stall::Noted> {
    (WINDOW.get().is_some() || crate::host::dred_on())
        .then(|| crate::stall::doing(what, crate::frame::current()))
}

pub(crate) fn record(event: Event) {
    if let Some(window) = WINDOW.get() {
        window
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration as D;

    #[test]
    fn input_and_proxy_delays_are_distinct_from_markers_and_failures() {
        let mut w = Window::default();
        w.record(Event::Input(D::from_micros(5100)));
        w.record(Event::Input(D::from_micros(150)));
        w.record(Event::Registered);
        w.record(Event::End);
        w.record(Event::Error);
        for (gap, prep, present) in [(33500, 300, 6100), (59000, 2350, 200)] {
            w.record(Event::Proxy {
                gap: D::from_micros(gap),
                prepare: D::from_micros(prep),
                hold: D::from_micros(2300),
                present: D::from_micros(present),
            });
        }
        assert_eq!(
            w,
            Window {
                ticks: 2,
                input_max_us: 5100,
                ends: 1,
                registrations: 1,
                errors: 1,
                entry_gap_max_us: 59000,
                prepare_max_us: 2350,
                hold_us: 4600,
                hold_max_us: 2300,
                present_max_us: 6100,
            }
        );
    }
}
