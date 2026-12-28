//! Keep phase across arrivals instead of replaying every arrival jitter.
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Clock {
    next: Option<Instant>,
    period: Duration,
    capped: Option<Duration>,
    adaptive: Adaptive,
}

#[derive(Default)]
struct Adaptive {
    last: Option<Instant>,
    jitter: Duration,
    trend: i8,
    reserve: Duration,
}

impl Clock {
    /// VINT controls these deadlines for native frames and manually buffered
    /// FSR pairs. AMD's synchronous proxy owns its own flip clock.
    pub(crate) fn playback(
        &mut self,
        now: Instant,
        interval: Duration,
        single: bool,
        output: Option<Duration>,
        drain: Duration,
    ) -> [Instant; 2] {
        let previous = self.next.filter(|_| self.capped == output);
        let due = if output.is_none() && crate::runtime_v3::pacing() {
            self.estimate(now, interval, single, drain, true)
        } else if output.is_none() && crate::runtime_v2::pacing() {
            self.variable(now, interval, single, drain)
        } else {
            self.paced(now, interval, single, output)
        };
        if output.is_none() && (crate::runtime_v2::profile() || crate::runtime_v3::profile()) {
            use crate::runtime_v2::{PACE_DRAIN_US, PACE_FRAMES, PACE_HOLD_US, PACE_MISSES};
            use std::sync::atomic::Ordering::Relaxed;
            PACE_FRAMES.fetch_add(1, Relaxed);
            PACE_HOLD_US.fetch_add((due[0] - now).as_micros() as u64, Relaxed);
            PACE_DRAIN_US.fetch_add(drain.as_micros() as u64, Relaxed);
            if previous.is_some_and(|deadline| now > deadline) {
                PACE_MISSES.fetch_add(1, Relaxed);
            }
        }
        due
    }

    fn variable(
        &mut self,
        now: Instant,
        initial: Duration,
        single: bool,
        drain: Duration,
    ) -> [Instant; 2] {
        self.estimate(now, initial, single, drain, false)
    }

    fn estimate(
        &mut self,
        now: Instant,
        initial: Duration,
        single: bool,
        drain: Duration,
        feedback: bool,
    ) -> [Instant; 2] {
        if self.capped.is_some() {
            *self = Self::default();
        }
        let a = &mut self.adaptive;
        let elapsed = a.last.replace(now).map(|last| now - last);
        // The prior native flip or a full FSR picture ring can delay this
        // arrival. Do not learn that delay as part of the producer's period.
        let sample = elapsed
            .unwrap_or(initial)
            .saturating_sub(drain)
            .clamp(Duration::from_millis(4), Duration::from_millis(100));
        if elapsed.is_none_or(|dt| dt > Duration::from_millis(250)) {
            self.period = initial.clamp(Duration::from_millis(4), Duration::from_millis(100));
            a.jitter = self.period / 8;
            a.trend = 0;
            a.reserve = Duration::ZERO;
            if elapsed.is_some() {
                // Resume immediately after a long interruption.
                self.next = Some(now);
            }
        } else {
            let period = self.period;
            let error = sample.abs_diff(period);
            let direction = if error < period / 8 {
                0
            } else if sample > period {
                1
            } else {
                -1
            };
            a.trend = if a.trend.signum() == direction {
                a.trend.saturating_add(direction)
            } else {
                direction
            };
            // Respond quickly to sustained shifts, gently to an isolated
            // miss. Limit jitter growth to avoid budgeting for a stall.
            let bounded = sample.clamp(period / 2, period + period / 2);
            self.period = if a.trend.unsigned_abs() >= 3 {
                (period + bounded) / 2
            } else {
                (period * 7 + bounded) / 8
            };
            a.jitter = (a.jitter * 7 + error.min(period / 2)) / 8;
        }
        let p = self.period;
        // A near miss is evidence that our reserve was too small. Decay the
        // extra margin on clean arrivals and never bank a long hitch. A
        // producer blocked on our own queue should shed latency instead.
        if feedback {
            let late = self
                .next
                .map_or(Duration::ZERO, |due| now.saturating_duration_since(due));
            a.reserve = if drain >= p / 8 || late > p / 2 {
                Duration::ZERO
            } else {
                (a.reserve * 15 / 16).max(late).min(p / 8)
            };
        }
        let goal = if single {
            (p / 8 + a.jitter * 2 + a.reserve)
                .min(p / 2)
                .min(Duration::from_millis(16))
        } else {
            // Leave a half-period for the generated picture even on stable input.
            (p / 2 + a.jitter * 2 + a.reserve).min(p)
        };
        let mut first = self.next.unwrap_or(now + goal).max(now);
        if single {
            first = first.min(now + goal * 2);
        }
        // Correct phase gradually. Never move an FSR pair ahead of the
        // previous kept picture. Ring rotation bounds outstanding frames.
        let hold = first - now;
        let span = if feedback && hold > goal && drain >= p / 8 {
            p - ((hold - goal) / 2).min(p / 4)
        } else if hold > goal {
            p - ((hold - goal) / 3).min(p / 4)
        } else if feedback && !a.reserve.is_zero() {
            p + ((goal - hold) / 4).min(p / 8)
        } else {
            p + (goal - hold) / 8
        };
        self.next = Some(first + span);
        [first, first + span / 2]
    }

    /// A known output cap supplies the spacing. Only estimate it for
    /// uncapped playback. Reset phase when the user changes the target.
    pub(crate) fn paced(
        &mut self,
        now: Instant,
        interval: Duration,
        single: bool,
        output: Option<Duration>,
    ) -> [Instant; 2] {
        if self.capped != output {
            self.next = None;
            self.capped = output;
        }
        let Some(step) = output else {
            return self.deadlines(now, interval, single);
        };
        let period = if single { step } else { step * 2 };
        let reserve = if single {
            (step / 2).min(Duration::from_millis(16))
        } else {
            period
        };
        let mut first = self.next.unwrap_or(now + reserve).max(now);
        if single {
            first = first.min(now + reserve * 2);
        }
        self.next = Some(first + period);
        [first, first + step]
    }

    #[cfg(test)]
    pub(super) fn schedule(&mut self, now: Instant, interval: Duration) -> [Instant; 2] {
        self.paced(now, interval, false, None)
    }

    #[cfg(test)]
    pub(crate) fn original(&mut self, now: Instant, interval: Duration) -> Instant {
        self.paced(now, interval, true, None)[0]
    }

    fn deadlines(&mut self, now: Instant, interval: Duration, single: bool) -> [Instant; 2] {
        // A native present owns the current DXGI buffer until Present returns.
        // Leave room for the next copy, even with a fast renderer.
        let target = |period: Duration| {
            if single {
                (period / 2).min(Duration::from_millis(16))
            } else {
                period
            }
        };
        let sample = interval.clamp(Duration::from_millis(4), Duration::from_millis(100));
        let first = match self.next {
            Some(next) => {
                // A late renderer has already spent its reserve. Adding a
                // new period here turns a small miss into a second hitch.
                // Keep the cadence estimate and limit the influence of a
                // single long sample to 1/32 of the previous period.
                let limit = self.period / 4;
                let bounded = sample.clamp(self.period - limit, self.period + limit);
                self.period = (self.period * 7 + bounded) / 8;
                next.max(now)
            }
            None => {
                self.period = sample;
                now + target(sample)
            }
        };
        let goal = target(self.period);
        let first = if single {
            first.min(now + goal * 2)
        } else {
            first
        };
        let reserve = first - now;
        // Refill gradually. When rendering speeds up again, drain excess
        // reserve faster so it cannot train the clock on its own backpressure.
        let span = if reserve > goal {
            self.period - (reserve - goal).min(self.period / 2) / 4
        } else {
            self.period + (goal - reserve).min(self.period / 2) / 8
        };
        self.next = Some(first + span);
        [first, first + span / 2]
    }
}

/// Independent of the title-frame CSV. Use monotonic deltas for pacing
/// and wall time only to join the walk boundaries. Present return is not scanout.
#[cfg(feature = "bench")]
pub(super) fn record(arrival: Instant, generated: bool, result: i32, proxy_generated: bool) {
    use std::io::{BufWriter, Write};
    use std::sync::{Mutex, OnceLock};
    use std::time::{SystemTime, UNIX_EPOCH};
    type Trace = Mutex<(Instant, BufWriter<std::fs::File>, u32)>;
    static TRACE: OnceLock<Option<Trace>> = OnceLock::new();
    let now = Instant::now();
    let Some(trace) = TRACE.get_or_init(|| {
        if !std::env::var_os("VINT_FG_TIMING").is_some_and(|s| s == "1") {
            return None;
        }
        let path = std::env::current_dir()
            .ok()?
            .join(format!("fg-{}.csv", std::process::id()));
        vint_core::ensure_outside_repo(&path).ok()?;
        let mut out = BufWriter::new(std::fs::File::create_new(path).ok()?);
        writeln!(
            out,
            "unix_us,return_us,arrival_us,generated,result,proxy_generated"
        )
        .ok()?;
        Some(Mutex::new((arrival, out, 0)))
    }) else {
        return;
    };
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let mut guard = trace.lock().unwrap_or_else(|e| e.into_inner());
    let (base, out, n) = &mut *guard;
    let _ = writeln!(
        out,
        "{},{},{},{},{},{}",
        unix.as_micros(),
        (now - *base).as_micros(),
        (arrival - *base).as_micros(),
        u8::from(generated),
        result,
        u8::from(proxy_generated)
    );
    *n += 1;
    if *n % 32 == 0 {
        let _ = out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_v3_small_miss_refills_then_releases_reserve() {
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        let mut now = Instant::now();
        for _ in 0..80 {
            clock.estimate(now, ms(20), true, Duration::ZERO, true);
            now += ms(20);
        }
        now = clock.next.unwrap() + ms(2);
        let due = clock.estimate(now, ms(20), true, Duration::ZERO, true);
        assert_eq!(due[0], now);
        assert_eq!(clock.adaptive.reserve, ms(2));
        assert!(clock.next.unwrap() > now + clock.period);
        for _ in 0..100 {
            now += ms(20);
            let [due, _] = clock.estimate(now, ms(20), true, Duration::ZERO, true);
            assert!(due >= now && due <= now + ms(22));
        }
        assert!(clock.adaptive.reserve < Duration::from_micros(10));
        let resume = now + ms(500);
        assert_eq!(
            clock.estimate(resume, ms(20), true, Duration::ZERO, true)[0],
            resume
        );
        assert_eq!(clock.adaptive.reserve, Duration::ZERO);
    }

    #[test]
    fn runtime_v3_drain_clears_extra_margin_without_reordering_pairs() {
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        let mut now = Instant::now();
        let mut previous = now;
        for i in 0..160 {
            let drain = if i % 4 == 0 { ms(6) } else { Duration::ZERO };
            now += ms(if i % 3 == 0 { 32 } else { 18 });
            let [a, b] = clock.estimate(now, ms(24), false, drain, true);
            assert!(a >= now && a >= previous && b > a);
            assert!(clock.adaptive.reserve <= clock.period / 8);
            if !drain.is_zero() {
                assert!(clock.adaptive.reserve.is_zero());
            }
            previous = b;
        }
    }

    #[test]
    fn runtime_v2_stable_input_releases_reserve_and_excludes_drain() {
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        let mut now = Instant::now();
        for _ in 0..100 {
            now += ms(24);
            clock.variable(now, ms(24), true, ms(4));
        }
        assert!(clock.period.abs_diff(ms(20)) < Duration::from_micros(10));
        for _ in 0..100 {
            now += ms(20);
            clock.variable(now, ms(20), true, Duration::ZERO);
        }
        let [first, _] = clock.variable(now + ms(20), ms(20), true, Duration::ZERO);
        assert!((ms(22)..ms(23)).contains(&(first - now)));
    }

    #[test]
    fn runtime_v2_buffers_jitter_and_adapts_to_sustained_rate_changes() {
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        let mut now = Instant::now();
        let mut last = now;
        for i in 0..120 {
            let dt = ms(if i % 2 == 0 { 14 } else { 22 });
            now += dt;
            let first = clock.variable(now, ms(18), true, Duration::ZERO)[0];
            if i >= 40 {
                assert!((ms(16)..ms(20)).contains(&(first - last)));
            }
            last = first;
        }
        assert!(clock.adaptive.jitter > ms(3));
        for dt in [ms(36), ms(12)] {
            for _ in 0..20 {
                now += dt;
                let first = clock.variable(now, dt, true, Duration::ZERO)[0];
                assert!(first >= now && first > last && first <= now + ms(32));
                last = first;
            }
            assert!(clock.period.abs_diff(dt) < ms(2));
        }
    }

    #[test]
    fn runtime_v2_pairs_stay_ordered_and_explicit_caps_rebase() {
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        let mut now = Instant::now();
        let mut kept = now;
        for dt in [33, 16, 24, 32, 19, 26, 80, 28, 300, 33] {
            now += ms(dt);
            let [a, b] = clock.variable(now, ms(33), false, Duration::ZERO);
            assert!(a > kept && b > a && a >= now);
            if dt >= 80 {
                assert_eq!(a, now);
            }
            kept = b;
        }
        now += ms(40);
        assert_eq!(
            clock.playback(now, ms(22), false, Some(ms(16)), Duration::ZERO),
            [now + ms(32), now + ms(48)]
        );
        let [a, b] = clock.variable(now + ms(60), ms(20), false, Duration::ZERO);
        assert!(a > now + ms(60) && b - a == ms(10));
    }

    #[test]
    fn capped_pairs_keep_display_spacing_and_rebase_when_changed() {
        let mut clock = Clock::default();
        let now = Instant::now();
        let step = Duration::from_nanos(16_666_667);
        let jitter = Duration::from_millis(31);
        let [a, b] = clock.paced(now, jitter, false, Some(step));
        let [c, d] = clock.paced(now + jitter, jitter, false, Some(step));
        assert_eq!([b - a, c - b, d - c], [step; 3]);
        let late = now + Duration::from_secs(1);
        assert_eq!(
            clock.paced(late, jitter, false, Some(step)),
            [late, late + step]
        );
        let faster = step / 2;
        assert_eq!(
            clock.paced(late, jitter, false, Some(faster))[0],
            late + faster * 2
        );
        assert_eq!(clock.paced(late, jitter, false, None)[0], late + jitter);
    }

    #[test]
    fn capped_originals_follow_the_display_clock_and_bound_the_reserve() {
        let mut clock = Clock::default();
        let now = Instant::now();
        let step = Duration::from_nanos(16_666_667);
        let first = clock.paced(now, Duration::ZERO, true, Some(step))[0];
        let jitter = Duration::from_millis(18);
        assert_eq!(
            clock.paced(now + jitter, jitter, true, Some(step))[0] - first,
            step
        );
        let slow = Duration::from_millis(80);
        clock.paced(now, jitter, true, Some(slow));
        assert_eq!(
            clock.paced(now, jitter, true, Some(slow))[0] - now,
            Duration::from_millis(32)
        );
    }

    #[test]
    fn originals_absorb_jitter_and_spend_reserve_on_a_miss() {
        let mut c = Clock::default();
        let t = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(c.original(t, ms(20)), t + ms(10));
        assert_eq!(c.original(t + ms(24), ms(24)), t + ms(30));
        assert_eq!(c.original(t + ms(90), ms(66)), t + ms(90));
        let recovered = c.original(t + ms(110), ms(20));
        assert!(recovered >= t + ms(110) && recovered < t + ms(115));
        assert_eq!(Clock::default().original(t, ms(90)), t + ms(16));
    }

    #[test]
    fn one_frame_reserve_with_even_spacing() {
        let mut c = Clock::default();
        let start = Instant::now();
        for i in 0..100 {
            let t = start + Duration::from_millis(20 * i);
            assert_eq!(
                c.schedule(t, Duration::from_millis(20)),
                [t + Duration::from_millis(20), t + Duration::from_millis(30)]
            );
        }
    }

    #[test]
    fn jitter_keeps_phase_and_stall_presents_without_repriming() {
        let mut c = Clock::default();
        let start = Instant::now();
        let ms = Duration::from_millis;
        c.schedule(start, ms(20));
        let [a, b] = c.schedule(start + ms(24), ms(24));
        assert_eq!(a, start + ms(40));
        assert!((ms(10)..ms(11)).contains(&(b - a)));
        let late = start + ms(500);
        let [first, kept] = c.schedule(late, ms(100));
        assert_eq!(first, late);
        assert!((ms(10)..ms(12)).contains(&(kept - first)));
    }

    #[test]
    fn small_miss_does_not_add_a_period_and_reserve_recovers() {
        let mut c = Clock::default();
        let start = Instant::now();
        let ms = Duration::from_millis;
        c.schedule(start, ms(26));
        let mut t = start + ms(53);
        let [mut first, mut last] = c.schedule(t, ms(40));
        assert_eq!(first, t);
        for _ in 0..60 {
            t += ms(26);
            let [a, b] = c.schedule(t, ms(26));
            assert!((ms(11)..ms(15)).contains(&(a - last)));
            assert!((ms(11)..ms(15)).contains(&(b - a)));
            assert!(b - t < ms(43));
            (first, last) = (a, b);
        }
        assert!((ms(25)..ms(27)).contains(&(first - t)));
    }

    #[test]
    fn turn_slowdown_does_not_leave_a_deep_queue() {
        let mut c = Clock::default();
        let mut t = Instant::now();
        let ms = Duration::from_millis;
        let mut interval = ms(26);
        let mut kept = c.schedule(t, interval)[1];
        for dt in [33, 35, 33, 40, 38, 26, 29, 27, 26, 27, 29]
            .into_iter()
            .chain(std::iter::repeat_n(26, 40))
        {
            t += ms(dt);
            interval = (interval + ms(dt)) / 2;
            let [a, b] = c.schedule(t, interval);
            assert!(a > kept && b > a);
            assert!(a - kept < ms(32));
            assert!(b - t < ms(50));
            kept = b;
        }
    }
}
