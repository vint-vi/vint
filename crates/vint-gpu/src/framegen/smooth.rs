//! Select the shared Smooth clock variant and retain VINT's profile counters.
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Clock(vint_pacing::smooth::Clock);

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
        let previous = self.0.previous(output);
        let due = if output.is_none() && crate::runtime_v3::pacing() {
            self.0.estimate(now, interval, single, drain, true)
        } else if output.is_none() && crate::runtime_v2::pacing() {
            self.0.variable(now, interval, single, drain)
        } else {
            self.0.paced(now, interval, single, output)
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
