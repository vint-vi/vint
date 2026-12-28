//! Runtime V8 storage placement. Only the worker that owns a request
//! can transfer it to a helper. The scheduler still owns the completion.
use super::*;
use std::sync::{Arc, mpsc};
use std::time::Instant;
use vint_gpu::{play_profile::StorageJob, runtime_v8 as v8, runtime_v9 as v9};

// No lookahead within a lane. A very near submitted status and a destination
// in a transient texture are evidence of imminent consumption, never proof.
fn urgent_head(age: u64, distance: Option<u64>, texture: bool, idle: bool) -> bool {
    age >= 8_000
        || distance.is_some_and(|n| n <= 4)
        || (texture && (idle || age >= 1_000))
        || (distance.is_some() && age >= 3_000)
}

impl Lane {
    pub(super) fn urgent(&self, idle: bool) -> bool {
        let Some((seq, _, stamp, into)) = self.reads.front() else {
            return false;
        };
        urgent_head(
            stamp.micros(),
            self.statuses
                .front()
                .and_then(|(until, _)| until.checked_sub(*seq)),
            matches!(into, Some(Destination::Buffer(_))),
            idle,
        )
    }
}

// A burst may reserve CPU time for rendering for at most 2 ms after
// submission. New work cannot keep pushing that deadline back. Once the
// GPU goes idle use all available workers to clear the dependency.
fn throttle(base: usize, decoding: usize, idle: bool, busy_frame: bool) -> bool {
    let reserve = if busy_frame {
        base.div_ceil(3)
    } else {
        base.div_ceil(5)
    };
    !idle && decoding >= base.saturating_sub(reserve).max(1)
}

impl Lanes {
    pub(super) fn burst_limit(&mut self) -> bool {
        if !throttle(
            workers(),
            self.decoding,
            v8::gpu_idle(),
            vint_gpu::runtime_v3::pressured(),
        ) {
            return false;
        }
        let until = self.decode_expiry();
        self.decode_retry_us = self
            .lanes
            .values()
            .filter_map(|lane| {
                let (_, request, queued, _) = lane.reads.front()?;
                if request.options & (ZLIB | BCPACK) == 0 || lane.urgent(false) {
                    return None;
                }
                until.checked_sub(queued.micros()).filter(|&us| us != 0)
            })
            .min();
        if self.decode_retry_us.is_some() {
            self.starved = true;
            v8::BURST_DEFERRED.fetch_add(1, Ordering::Relaxed);
            return true;
        }
        false
    }
}

pub(super) fn worth_handoff(bytes: u32, pending: bool) -> bool {
    pending && bytes >= 16 * 1024
}

struct Landing {
    job: Job,
    served: Served,
    profile: Option<StorageJob>,
    service: Option<Instant>,
    detailed: bool,
}

impl Landing {
    fn complete(mut self, scheduler: &'static Scheduler) {
        let timer = (self.detailed || v9::landing()).then(Instant::now);
        #[cfg(feature = "bench")]
        let span = vint_gpu::streamtrace::span("io_land", self.job.seq, 0, 0);
        vint_gpu::mips::landed(self.job.into.take().unwrap(), true);
        #[cfg(feature = "bench")]
        drop(span);
        if let Some(start) = timer {
            let us = start.elapsed().as_micros() as u64;
            if v9::landing() {
                v9::LAND_JOBS.fetch_add(1, Ordering::Relaxed);
                v9::LAND_US.fetch_add(us, Ordering::Relaxed);
                v9::LAND_BYTES
                    .fetch_add(self.job.request.destination_size as u64, Ordering::Relaxed);
            }
            if self.detailed {
                vint_gpu::runtime_v2::IO_LAND_US.fetch_add(us, Ordering::Relaxed);
            }
            if self.detailed && matches!(self.served, Served::Stored) {
                vint_gpu::runtime_v2::IO_STORED.fetch_add(1, Ordering::Relaxed);
            }
        }
        if let Some(profile) = self.profile {
            profile.finish(self.job.request.destination_size as u64, true);
        }
        #[cfg(feature = "bench")]
        vint_gpu::streamtrace::event(
            "served",
            self.job.seq,
            self.job.request.destination_size as u64,
            self.served as u64,
        );
        self.job.request.release_file();
        drop(finish_io(scheduler, &self.job, Ok(()), self.service));
    }
}

// Leave at least half of the processors outside the configured storage
// workers and their reserves. A third helper, when available, serves only
// imminent texture reads. Even on smaller machines the last of two slots
// is held back for the next critical request.
fn helper_count(free: usize, critical: bool) -> usize {
    let reserved = usize::from(free >= 2);
    if critical {
        reserved
    } else {
        (free - reserved).min(2)
    }
}

#[test]
fn runtime_v9_landing_reserves_only_spare_capacity() {
    for n in 0..8 {
        assert_eq!(helper_count(n, true) + helper_count(n, false), n.min(3));
    }
    assert_eq!(helper_count(1, true), 0);
    assert_eq!(helper_count(2, false), 1);
}

fn helpers(
    scheduler: &'static Scheduler,
    critical: bool,
) -> Option<&'static mpsc::SyncSender<Landing>> {
    static POOLS: [OnceLock<Option<mpsc::SyncSender<Landing>>>; 2] = [const { OnceLock::new() }; 2];
    POOLS[usize::from(critical)]
        .get_or_init(|| {
            let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
            let free = (cpus / 2).saturating_sub(workers());
            let helpers = if v9::landing() {
                let reserves = if vint_gpu::runtime_v2::streaming() || v8::bursts() || v9::bursts()
                {
                    reserve_count(workers(), cpus, total_ram_gib())
                } else {
                    0
                };
                helper_count(free.saturating_sub(reserves), critical)
            } else {
                free.min(2)
            };
            if helpers == 0 {
                return None;
            }
            let (tx, rx) = mpsc::sync_channel::<Landing>(0);
            let rx = Arc::new(Mutex::new(rx));
            let mut started = false;
            for index in 0..helpers {
                let inbox = rx.clone();
                started |= std::thread::Builder::new()
                    .name(format!("vint-land-{critical}-{index}"))
                    .spawn(move || {
                        #[cfg(windows)]
                        unsafe {
                            windows_sys::Win32::System::Threading::SetThreadPriority(
                                windows_sys::Win32::System::Threading::GetCurrentThread(),
                                priority_constant(super::priority()),
                            );
                        }
                        loop {
                            let message = inbox.lock().unwrap_or_else(|e| e.into_inner()).recv();
                            let Ok(work) = message else { break };
                            work.complete(scheduler);
                        }
                    })
                    .is_ok();
            }
            started.then_some(tx)
        })
        .as_ref()
}

// Independent textures can now land while the original worker decodes
// another read. A zero-length channel bounds both concurrency and latency:
// with no idle receiver, ownership immediately returns to the caller. Keep
// the staging charge, destination hold and running entry until landed()
// returns. In particular a close or cancellation cannot release them early.
pub(super) fn steal(
    scheduler: &'static Scheduler,
    job: Job,
    served: Served,
    profile: Option<StorageJob>,
    service: Option<Instant>,
    detailed: bool,
    critical: bool,
) -> Result<(), (Job, Option<StorageJob>)> {
    let item = Landing {
        job,
        served,
        profile,
        service,
        detailed,
    };
    let mut returned = item;
    for reserved in [true, false] {
        if reserved && !critical {
            continue;
        }
        let Some(tx) = helpers(scheduler, reserved) else {
            continue;
        };
        match tx.try_send(returned) {
            Ok(()) => {
                if v8::detile() {
                    v8::DETILE_STOLEN.fetch_add(1, Ordering::Relaxed);
                }
                return Ok(());
            }
            Err(mpsc::TrySendError::Full(item) | mpsc::TrySendError::Disconnected(item)) => {
                returned = item
            }
        }
    }
    if v8::detile() {
        v8::DETILE_INLINE.fetch_add(1, Ordering::Relaxed);
    }
    if v9::landing() {
        v9::LAND_INLINE.fetch_add(1, Ordering::Relaxed);
    }
    Err((returned.job, returned.profile))
}

#[test]
fn runtime_v8_burst_bounds_and_urgent_head() {
    assert!(!throttle(1, 0, false, true));
    assert!(!throttle(8, 8, true, true));
    assert!(throttle(8, 6, false, true));
    assert!(!urgent_head(0, None, true, false));
    assert!(urgent_head(0, None, true, true));
    assert!(urgent_head(0, Some(3), false, false));
    assert!(urgent_head(8000, None, false, false));
    assert!(!worth_handoff(32_768, false));
    assert!(!worth_handoff(4096, true));
    assert!(worth_handoff(16_384, true));
}

#[test]
fn runtime_v8_handed_off_read_holds_the_status_until_landing() {
    let mut raw = std::ptr::null_mut();
    assert_eq!(
        create_status_array(
            std::ptr::null(),
            1,
            std::ptr::null(),
            std::ptr::null(),
            &mut raw
        ),
        S_OK
    );
    let array: Array = raw.cast();
    let status = Status {
        array,
        index: 0,
        submitted: Stamp::now(),
    };
    add_ref_instance(array);
    status.entry().store(E_PENDING, Ordering::Release);
    let mut lane = Lane::new(0, 8);
    lane.running.insert(1, None);
    lane.running.insert(2, None);
    lane.statuses.push_back((3, status));
    // The decoder finishes a later request while a helper still owns #1.
    lane.running.remove(&2);
    lane.failures.insert(2, E_INVALIDARG);
    lane.flush();
    assert_eq!(status_result(array, 0), E_PENDING);
    lane.running.remove(&1);
    lane.flush();
    assert_eq!(status_result(array, 0), E_INVALIDARG);
    assert!(lane.statuses.is_empty());
    release(array);
}
