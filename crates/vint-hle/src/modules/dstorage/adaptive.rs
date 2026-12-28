//! Runtime V3 storage policy. Dispatch remains under the scheduler lock.
//! Reads, copies and publication use the existing per-request path.
use super::*;
use vint_gpu::runtime_v3 as v3;

fn profiling() -> bool {
    v3::profile() && vint_gpu::play_profile::active()
}

fn decode_limit(base: usize) -> usize {
    base.saturating_sub(base.div_ceil(4)).max(1)
}

pub(super) fn delay(options: u64, age: impl FnOnce() -> u64) -> Option<u64> {
    if options & (ZLIB | BCPACK) == 0 {
        return None;
    }
    let remaining = 16_000u64.saturating_sub(age());
    (remaining > 0).then_some(remaining)
}

// Bound priority credit to a single 64 KiB page within the selected
// class. Charge the original byte count, never move a lane's clock back.
pub(super) fn rank(clock: u64, urgent: bool) -> u64 {
    if urgent {
        clock.saturating_sub(65536)
    } else {
        clock
    }
}

// Slower service needs the full pool sooner. Use a bounded service-time
// estimate so a single outlier cannot suppress throttling indefinitely.
fn expiry(service_us: u64) -> u64 {
    6_000u64
        .saturating_sub(service_us.saturating_mul(4))
        .max(2_000)
}

#[test]
fn runtime_v4_service_pressure_and_bounded_priority() {
    assert_eq!(expiry(500), 4000);
    assert_eq!(expiry(4000), 2000);
    assert_eq!(rank(1, true), 0);
    assert!(rank(70000, true) > rank(4000, false));
}

impl Lanes {
    pub(super) fn decode_expiry(&self) -> u64 {
        if vint_gpu::runtime_v9::bursts() {
            deadline::expiry(self.service_us)
        } else if vint_gpu::runtime_v8::bursts() {
            2_000u64.saturating_sub(self.service_us).max(500)
        } else if vint_gpu::runtime_v4::streaming() {
            expiry(self.service_us)
        } else {
            16_000
        }
    }

    // Leave CPU time to rendering under pressure. Aged requests can use the
    // full pool including any V2 reserves. There is always a running decoder
    // to wake blocked workers when the gate is closed.
    pub(super) fn limit_decodes(&mut self) -> bool {
        self.decode_retry_us = None;
        if vint_gpu::runtime_v9::bursts() {
            return self.deadline_limit();
        }
        if vint_gpu::runtime_v8::bursts() {
            return self.burst_limit();
        }
        if !(v3::streaming() || vint_gpu::runtime_v4::streaming())
            || self.decoding < decode_limit(workers())
            || !v3::pressured()
        {
            return false;
        }
        let limit = self.decode_expiry();
        self.decode_retry_us = self
            .lanes
            .values()
            .filter_map(|lane| {
                let (_, request, queued, _) = lane.reads.front()?;
                let left = delay(request.options, || queued.micros())?;
                let left = left.saturating_sub(16_000 - limit);
                (left != 0).then_some(left)
            })
            .min();
        let blocked = self.decode_retry_us.is_some();
        if !blocked
            && vint_gpu::runtime_v4::streaming()
            && self.lanes.values().any(|l| {
                l.reads.front().is_some_and(|(_, r, stamp, _)| {
                    r.options & (ZLIB | BCPACK) != 0 && stamp.micros() < 16_000
                })
            })
        {
            vint_gpu::runtime_v4::STREAM_RELAXED.fetch_add(1, Ordering::Relaxed);
        }
        if blocked {
            self.starved = true;
            if profiling() {
                v3::DECODE_DEFERRED.fetch_add(1, Ordering::Relaxed);
            }
        }
        blocked
    }

    // A second start must pick this exact head under normal fair scheduling.
    // Restrict to the only waiting lane and never cross a status or cancellation.
    pub(super) fn adjacent(&mut self, job: &Job) -> Option<Job> {
        if vint_gpu::runtime_v9::bursts() || vint_gpu::runtime_v4::streaming() || !v3::streaming() || job.request.options != 0 {
            return None;
        }
        let (seq, request, _, into) = self.lanes.get(&job.lane)?.reads.front()?;
        if job.seq.checked_add(1)? != *seq
            || !matches!(
                job.into.as_ref(),
                Some(Destination::Title | Destination::Buffer(_))
            )
            || !matches!(into, Some(Destination::Title | Destination::Buffer(_)))
            || !can_pair(&job.request, request)
            || self
                .lanes
                .iter()
                .any(|(&id, lane)| id != job.lane && !lane.reads.is_empty())
        {
            return None;
        }
        self.start()
    }
}

fn can_pair(a: &Request, b: &Request) -> bool {
    let valid = |r: &Request| {
        r.options == 0
            && !r.source.is_null()
            && !r.destination.is_null()
            && r.source_size != 0
            && r.source_size <= r.destination_size
    };
    let before = |a: &Request, b: &Request| {
        (a.destination as usize)
            .checked_add(a.destination_size as usize)
            .is_some_and(|end| end <= b.destination as usize)
    };
    valid(a)
        && valid(b)
        && a.source == b.source
        && a.offset.checked_add(u64::from(a.source_size)) == Some(b.offset)
        && b.offset.checked_add(u64::from(b.source_size)).is_some()
        && u64::from(a.source_size) + u64::from(b.source_size) <= 256 * 1024
        && (before(a, b) || before(b, a))
}

pub(super) fn read_pair(a: &Request, b: &Request) -> Option<ScratchBuf> {
    let mut bytes = ScratchBuf::take(&SCRATCH_A, a.source_size as usize + b.source_size as usize);
    // On short reads or errors retry both independently to retain per-request
    // results. No title memory has been touched at this point.
    read_into(a, &mut bytes).ok()?;
    if profiling() {
        v3::COALESCED_READS.fetch_add(1, Ordering::Relaxed);
    }
    Some(bytes)
}

pub(super) fn deliver(job: &Job, data: &[u8]) -> Result<Served, HRESULT> {
    stats::timed(Phase::Write, || {
        into_destination(&job.request, job.into.as_ref(), data.len(), |out| {
            out.copy_from_slice(data);
            Ok(data.len())
        })
    })
    .map(|()| Served::Plain)
}

pub(super) fn read(request: &Request, out: &mut [u8]) -> Result<(), HRESULT> {
    let start = profiling().then(std::time::Instant::now);
    let result = read_from(request, out);
    if let Some(start) = start {
        let counter = if request.options & MEMORY_SOURCE == 0 {
            &v3::FILE_READ_US
        } else {
            &v3::MEMORY_COPY_US
        };
        counter.fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
    result
}

pub(super) fn lookup<T>(get: impl FnOnce() -> Option<T>) -> Option<T> {
    let start = profiling().then(std::time::Instant::now);
    let result = get();
    if let Some(start) = start {
        let (time, count) = if result.is_some() {
            (&v3::STORE_HIT_US, &v3::STORE_HITS)
        } else {
            (&v3::STORE_MISS_US, &v3::STORE_MISSES)
        };
        time.fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
        count.fetch_add(1, Ordering::Relaxed);
    }
    result
}

pub(super) fn record_status(stamp: Stamp) {
    if profiling() {
        v3::STATUS_US.fetch_add(stamp.micros(), Ordering::Relaxed);
        v3::STATUS_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

pub(super) fn record_age(stamp: Stamp) {
    if profiling() {
        let bin = match stamp.micros() {
            0..=999 => &v3::AGE_UNDER_1MS,
            1000..=3999 => &v3::AGE_1_4MS,
            4000..=15999 => &v3::AGE_4_16MS,
            _ => &v3::AGE_OVER_16MS,
        };
        bin.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn runtime_v3_decode_pressure_keeps_progress_and_releases_old_heads() {
    assert_eq!(decode_limit(1), 1);
    assert_eq!(decode_limit(8), 6);
    assert_eq!(delay(ZLIB, || 15_999), Some(1));
    assert_eq!(delay(BCPACK | MEMORY_SOURCE, || 50), Some(15950));
    assert_eq!(delay(ZLIB, || 16_000), None);
    assert_eq!(delay(0, || panic!()), None);
}

#[test]
fn runtime_v3_pairs_only_bounded_adjacent_file_ranges_with_distinct_destinations() {
    let mut data = [0u8; 64];
    let a = Request {
        options: 0,
        destination: data.as_mut_ptr().cast(),
        _page_offset: 0,
        destination_size: 32,
        source: data.as_ptr().cast(),
        offset: 0,
        source_size: 32,
        intermediate_size: 0,
        tag: 0,
        name: std::ptr::null(),
    };
    let b = Request {
        destination: data[32..].as_mut_ptr().cast(),
        offset: 32,
        ..a
    };
    assert!(can_pair(&a, &b));
    for bad in [
        Request {
            destination: a.destination,
            ..b
        },
        Request {
            source: b.destination.cast_const(),
            ..b
        },
        Request { offset: 33, ..b },
        Request {
            options: MEMORY_SOURCE,
            ..b
        },
        Request { options: ZLIB, ..b },
        Request {
            destination_size: 31,
            ..b
        },
        Request {
            destination_size: 262144,
            source_size: 262144,
            ..b
        },
    ] {
        assert!(!can_pair(&a, &bad));
    }
}
