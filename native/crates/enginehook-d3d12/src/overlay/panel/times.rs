// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The frames' times: the present thread writes each into a ring (two plain
//! stores), the panel's worker takes them out four times a second and keeps
//! the last minute.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use super::figures::Frames;

/// Frames the ring holds between two visits of the worker.
const RING: usize = 4096;
/// What the frame rate is taken over.
const RATE_MS: f32 = 1_000.0;
/// What the graph shows.
pub const GRAPH_MS: f32 = 10_000.0;
/// What the lows and the longest frame are taken over.
const MINUTE_MS: f32 = 60_000.0;

/// One writer (the lane's lock is held), one reader.
pub struct Ring {
    times: [AtomicU32; RING],
    written: AtomicU64,
}

impl Ring {
    pub const fn new() -> Self {
        Ring { times: [const { AtomicU32::new(0) }; RING], written: AtomicU64::new(0) }
    }

    #[inline]
    pub fn push(&self, ms: f32) {
        let n = self.written.load(Ordering::Relaxed);
        self.times[n as usize % RING].store(ms.to_bits(), Ordering::Relaxed);
        self.written.store(n + 1, Ordering::Release);
    }
}

/// The worker's side.
#[derive(Default)]
pub struct Minute {
    read: u64,
    times: VecDeque<f32>,
    sum: f32,
    scratch: Vec<f32>,
}

impl Minute {
    /// Starts anew with the frames from here on.
    pub fn restart(&mut self, ring: &Ring) {
        self.read = ring.written.load(Ordering::Acquire);
        self.times.clear();
        self.sum = 0.0;
    }

    pub fn take(&mut self, ring: &Ring) {
        let written = ring.written.load(Ordering::Acquire);
        // Frames the ring no longer holds are lost, never read as others.
        self.read = self.read.max(written.saturating_sub(RING as u64 / 2));
        while self.read < written {
            self.add(f32::from_bits(ring.times[self.read as usize % RING].load(Ordering::Relaxed)));
            self.read += 1;
        }
    }

    pub fn add(&mut self, ms: f32) {
        self.times.push_back(ms);
        while self.times.len() > 1 && self.times.iter().next().is_some_and(|first| self.sum + ms - first >= MINUTE_MS) {
            self.sum -= self.times.pop_front().unwrap_or(0.0);
        }
        self.sum += ms;
    }

    /// The mean of the last second's frames, and the graph in `slices`
    /// slices: what changes at every picture.
    pub fn now(&self, out: &mut Frames, slices: usize) {
        let (mut sum, mut count) = (0.0, 0);
        for ms in self.times.iter().rev() {
            if count > 0 && sum + ms > RATE_MS {
                break;
            }
            sum += ms;
            count += 1;
        }
        out.mean = (count > 0).then(|| sum / count as f32);
        out.graph.clear();
        out.recent.clear();
        out.variance = None;
        if slices == 0 {
            return;
        }
        out.recent.extend(self.times.iter().skip(self.times.len() - count).copied());
        if count > 1 {
            let mean = f64::from(sum) / count as f64;
            let squares = out.recent.iter().map(|&ms| (f64::from(ms) - mean).powi(2));
            out.variance = Some(squares.sum::<f64>() / count as f64);
        }
        out.graph.resize(slices, f32::NAN);
        let mut age = 0.0;
        for &ms in self.times.iter().rev() {
            let back = (age / GRAPH_MS * slices as f32) as usize;
            if back >= slices {
                break;
            }
            let slot = &mut out.graph[slices - 1 - back];
            *slot = slot.max(ms);
            age += ms;
        }
        // Between two frames longer than a slice the line goes straight.
        let mut last: Option<usize> = None;
        for i in 0..slices {
            if out.graph[i].is_nan() {
                continue;
            }
            if let Some(before) = last.filter(|&b| i - b > 1) {
                let (from, to) = (out.graph[before], out.graph[i]);
                for k in before + 1..i {
                    out.graph[k] = from + (to - from) * (k - before) as f32 / (i - before) as f32;
                }
            }
            last = Some(i);
        }
    }

    /// The lows and the longest frame: once a second.
    pub fn lows(&mut self, out: &mut Frames) {
        out.covered = self.sum / 1000.0;
        self.scratch.clear();
        self.scratch.extend(self.times.iter().copied());
        out.longest = self.scratch.iter().copied().reduce(f32::max);
        // VINT reports both lows and stutters from the first hundred frames.
        let len = self.scratch.len();
        if len < 100 {
            (out.low_1, out.low_01, out.stutters) = (None, None, None);
            return;
        }
        let median = *self.scratch.select_nth_unstable_by(len / 2, f32::total_cmp).1;
        let threshold = (2.0 * median).max(median + 4.0);
        let count = self.scratch.iter().filter(|&&ms| ms > threshold).count();
        out.stutters = Some((count, count as f32 * 100.0 / len as f32));
        // Round up to match the slowest fractions in the VINT HUD.
        let mut slowest = |share: usize| {
            let n = len.div_ceil(share);
            self.scratch.select_nth_unstable_by(n - 1, |a, b| b.total_cmp(a));
            let mean = self.scratch[..n].iter().sum::<f32>() / n as f32;
            (mean > 0.0).then(|| 1000.0 / mean)
        };
        (out.low_1, out.low_01) = (slowest(100), slowest(1000));
    }
}
