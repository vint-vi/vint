//! Bench-only CPU stages of the once-per-frame indexed buffer pass. One
//! group per actual pass. Only counts and durations, never memory addresses.
use std::time::Instant;

pub(crate) enum Point {
    Logs,
    WatchBegin,
    WatchEnd,
    Collected,
    Resolved,
    Published,
}

pub(crate) enum Step {
    Take,
    Mirror,
    Lookup,
    Put,
}

pub(crate) struct Pass {
    pub(crate) enabled: bool,
    started: Instant,
    ends: [u64; 6],
    ticks: [u64; 4],
    pub(crate) entries: usize,
    pub(crate) changes: usize,
    pub(crate) rebuilt: bool,
    pub(crate) same: usize,
    pub(crate) empty: usize,
}

impl Pass {
    pub(crate) fn new(started: Instant) -> Self {
        Self {
            enabled: super::record::enabled(),
            started,
            ends: [0; 6],
            ticks: [0; 4],
            entries: 0,
            changes: 0,
            rebuilt: false,
            same: 0,
            empty: 0,
        }
    }

    pub(crate) fn mark(&mut self, point: Point) {
        if self.enabled {
            self.ends[point as usize] = self.started.elapsed().as_micros() as u64;
        }
    }

    #[inline]
    fn sampled(&self, i: usize, frame: u64) -> bool {
        self.enabled && (i as u64 ^ frame) & 15 == 0
    }

    #[inline]
    pub(crate) fn sample(&self, i: usize, frame: u64) -> Option<u64> {
        self.sampled(i, frame).then(crate::prof::tsc)
    }

    #[inline]
    pub(crate) fn step(&mut self, sample: &mut Option<u64>, step: Step) {
        if let Some(last) = sample {
            let now = crate::prof::tsc();
            self.ticks[step as usize] += now.wrapping_sub(*last);
            *last = now;
        }
    }

    fn rows(
        &self,
        total: u64,
        why: [u64; 5],
        slots: usize,
        owned: usize,
        unowned: usize,
    ) -> [(&'static str, u64, u64); 11] {
        let [logs, begin, end, collected, resolved, published] = self.ends;
        let [take, mirror, lookup, put] = self.ticks;
        [
            ("K0", total, logs),
            ("K1", collected - logs, end - begin),
            ("K2", resolved - collected, published - resolved),
            ("K3", self.entries as u64, self.changes as u64),
            ("K4", why[0], why[1]),
            ("K5", why[2], why[3]),
            ("K6", slots as u64, self.same as u64),
            ("K7", owned as u64, unowned as u64),
            ("K8", take, mirror),
            ("K9", lookup, put),
            ("KA", u64::from(self.rebuilt), self.empty as u64),
        ]
    }

    pub(crate) fn finish(
        self,
        frame: u64,
        why: [u64; 5],
        slots: usize,
        owned: usize,
        unowned: usize,
    ) {
        if self.enabled
            && let Some(c) = super::capture()
        {
            let at = super::now();
            let total = self.started.elapsed().as_micros() as u64;
            for (kind, value, detail) in self.rows(total, why, slots, owned, unowned) {
                c.emit_at(at, kind, frame, value, detail);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heap_trace_keeps_nested_watch_time_separate_and_samples_one_slot_in_sixteen() {
        let mut pass = Pass::new(Instant::now());
        pass.enabled = true;
        pass.ends = [4, 5, 11, 14, 32, 41];
        pass.entries = 8;
        pass.changes = 17;
        pass.rebuilt = true;
        pass.same = 4;
        pass.ticks = [9, 12, 15, 25];
        let rows = pass.rows(46, [3, 5, 7, 0, 0], 12, 65, 3);
        assert_eq!(rows[0], ("K0", 46, 4));
        assert_eq!(rows[1], ("K1", 10, 6));
        assert_eq!(rows[2], ("K2", 18, 9));
        assert_eq!(rows[3], ("K3", 8, 17));
        assert_eq!(rows[4], ("K4", 3, 5));
        assert_eq!(rows[5], ("K5", 7, 0));
        assert_eq!(rows[6], ("K6", 12, 4));
        assert_eq!(rows[7], ("K7", 65, 3));
        assert_eq!(rows[8], ("K8", 9, 12));
        assert_eq!(rows[9], ("K9", 15, 25));
        assert_eq!(rows[10], ("KA", 1, 0));
        for frame in 0..16 {
            assert_eq!((0..64).filter(|&i| pass.sampled(i, frame)).count(), 4);
        }
        for slot in 0..32 {
            assert_eq!((0..16).filter(|&f| pass.sampled(slot, f)).count(), 1);
        }
        pass.enabled = false;
        assert!(!(0..32).any(|i| pass.sampled(i, 0)));
    }

    #[test]
    fn heap_trace_handles_full_rebuild_without_watch_intersection() {
        let mut pass = Pass::new(Instant::now());
        pass.ends = [10, 0, 0, 22, 33, 44];
        let rows = pass.rows(60, [0, 0, 0, 12, 0], 12, 1, 0);
        assert_eq!(rows[1], ("K1", 12, 0));
        assert_eq!(rows[5], ("K5", 0, 12));
    }
}
