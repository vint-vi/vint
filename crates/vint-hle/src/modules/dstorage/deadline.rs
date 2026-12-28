//! Deadline hints apply only at lane heads. Preserve class service, queue order,
//! staging charges and status barriers. A request never loses time already waited.
use super::*;

pub(super) fn expiry(service: u64) -> u64 {
    3000u64.saturating_sub(service.saturating_mul(2)).max(500)
}

pub(super) fn critical(
    age: u64,
    distance: Option<u64>,
    texture: bool,
    idle: bool,
    service: u64,
) -> bool {
    let budget: u64 = match distance {
        Some(0..=4) => 0,
        Some(5..=16) if texture => 1000,
        _ if texture => 2000,
        Some(_) => 4000,
        None => 8000,
    };
    age.saturating_add(service.min(1500)) >= budget || (texture && idle)
}

impl Lane {
    pub(super) fn distance(&self, seq: u64) -> Option<u64> {
        self.statuses
            .front()
            .and_then(|(until, _)| until.checked_sub(seq))
    }

    pub(super) fn critical(&self, idle: bool, service: u64) -> bool {
        self.reads.front().is_some_and(|(seq, _, stamp, into)| {
            critical(
                stamp.micros(),
                self.distance(*seq),
                matches!(into, Some(Destination::Buffer(_))),
                idle,
                service,
            )
        })
    }
}

// Wake one spare early for an imminent dependency. Release other spares
// progressively. Long frames keep the reserve conservative until starvation.
fn wake(
    index: usize,
    depth: usize,
    age: u64,
    early: bool,
    idle: bool,
    busy: bool,
    service: u64,
) -> Option<u64> {
    if depth <= index {
        return None;
    }
    let step = if idle {
        500
    } else if busy {
        PRESSURE_US
    } else {
        2500
    };
    let due = if early && index == 0 {
        0
    } else {
        step * (index as u64 + 1)
    };
    Some(due.saturating_sub(age.saturating_add(service.min(step / 2))))
}

impl Lanes {
    pub(super) fn deadline_delay(&self, index: usize) -> Option<u64> {
        let idle = vint_gpu::runtime_v8::gpu_idle();
        let mut depth = 0;
        let mut oldest = 0;
        let mut early = false;
        for lane in self.lanes.values() {
            if let Some((_, _, stamp, _)) = lane.reads.front() {
                depth += lane.reads.len();
                oldest = oldest.max(stamp.micros());
                early |= lane.critical(idle, self.service_us);
            }
        }
        wake(
            index,
            depth,
            oldest,
            early,
            idle,
            vint_gpu::runtime_v3::pressured(),
            self.service_us,
        )
    }

    pub(super) fn deadline_limit(&mut self) -> bool {
        let base = workers();
        let headroom = if vint_gpu::runtime_v3::pressured() {
            base.div_ceil(3)
        } else {
            1
        };
        if self.decoding < base.saturating_sub(headroom).max(1) || vint_gpu::runtime_v8::gpu_idle()
        {
            return false;
        }
        let until = expiry(self.service_us);
        self.decode_retry_us = self
            .lanes
            .values()
            .filter_map(|lane| {
                let (_, request, queued, _) = lane.reads.front()?;
                if request.options & (ZLIB | BCPACK) == 0 || lane.critical(false, self.service_us) {
                    return None;
                }
                until.checked_sub(queued.micros()).filter(|&us| us != 0)
            })
            .min();
        if self.decode_retry_us.is_some() {
            self.starved = true;
            vint_gpu::runtime_v9::THROTTLED.fetch_add(1, Ordering::Relaxed);
            return true;
        }
        false
    }
}

#[test]
fn runtime_v9_deadline_preserves_reserve_bounds_and_ages() {
    assert_eq!(wake(1, 1, 9000, true, true, false, 500), None);
    assert_eq!(wake(0, 1, 0, true, false, true, 0), Some(0));
    assert_eq!(wake(1, 3, 0, true, false, true, 500), Some(7500));
    assert_eq!(wake(1, 3, 1000, false, true, true, 0), Some(0));
    assert_eq!(expiry(0), 3000);
    assert_eq!(expiry(16_000), 500);
    assert!(!critical(0, None, false, false, 16_000));
    assert!(critical(0, Some(3), false, false, 0));
    assert!(critical(0, None, true, true, 0));
    assert!(critical(500, Some(11), true, false, 500));
    assert!(critical(8000, None, false, false, 0));
}
