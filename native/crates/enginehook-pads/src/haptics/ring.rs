//! One mixer writes complete batches. Only the WASAPI reader owns a cursor.
//! Each stereo pair fits in one atomic word on our x64 target. A stalled
//! reader can lose old frames but the writer never has to wait for space.
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub(super) struct Ring<const N: usize> {
    reserved: AtomicUsize,
    published: AtomicUsize,
    frames: [AtomicU64; N],
}

impl<const N: usize> Ring<N> {
    pub(super) const fn new() -> Self {
        assert!(N.is_power_of_two());
        Self {
            reserved: AtomicUsize::new(0),
            published: AtomicUsize::new(0),
            frames: [const { AtomicU64::new(0) }; N],
        }
    }

    /// Sole producer. Announce the entire range before overwriting any slot.
    pub(super) fn push(&self, left: &[f32], right: &[f32]) {
        let first = self.published.load(Ordering::Relaxed);
        let end = first.wrapping_add(left.len().min(right.len()));
        self.reserved.store(end, Ordering::Relaxed);
        for (i, (&l, &r)) in left.iter().zip(right).enumerate() {
            let pair = u64::from(l.to_bits()) | (u64::from(r.to_bits()) << 32);
            self.frames[first.wrapping_add(i) & (N - 1)].store(pair, Ordering::Release);
        }
        self.published.store(end, Ordering::Release);
    }

    /// A new endpoint starts here, skipping samples from a previous session.
    pub(super) fn tail(&self) -> usize {
        self.published.load(Ordering::Acquire)
    }

    /// Take only the latest `backlog` frames to limit latency. If a producer
    /// laps the reader mid-copy, discard this read. Acquiring any overwritten
    /// pair also observes its reservation, even before the batch is published.
    pub(super) fn pop(&self, cursor: &mut usize, backlog: usize, out: &mut [[f32; 2]]) -> usize {
        let end = self.tail();
        let count = end.wrapping_sub(*cursor).min(backlog).min(N);
        let start = end.wrapping_sub(count);
        let take = count.min(out.len());
        for (i, frame) in out[..take].iter_mut().enumerate() {
            let pair = self.frames[start.wrapping_add(i) & (N - 1)].load(Ordering::Acquire);
            *frame = [
                f32::from_bits(pair as u32),
                f32::from_bits((pair >> 32) as u32),
            ];
        }
        if self.reserved.load(Ordering::Relaxed).wrapping_sub(start) > N {
            return 0;
        }
        *cursor = start.wrapping_add(take);
        take
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_overwrite_partial_read_and_trim() {
        let ring = Ring::<4>::new();
        let mut cursor = ring.tail();
        ring.push(&[1.0, 2.0, 3.0], &[-1.0, -2.0, -3.0]);
        ring.push(&[4.0, 5.0], &[-4.0, -5.0]);
        let mut out = [[0.0; 2]; 8];
        assert_eq!(ring.pop(&mut cursor, 4, &mut out[..1]), 1);
        assert_eq!(out[0], [2.0, -2.0]);
        assert_eq!(ring.pop(&mut cursor, 4, &mut out), 3);
        assert_eq!(out[..3], [[3.0, -3.0], [4.0, -4.0], [5.0, -5.0]]);
        assert_eq!(ring.pop(&mut cursor, 4, &mut out), 0);
        ring.push(&[6.0, 7.0, 8.0], &[0.0; 3]);
        assert_eq!(ring.pop(&mut cursor, 1, &mut out), 1);
        assert_eq!(out[0], [8.0, 0.0]);
    }

    #[test]
    fn overwritten_batch_is_not_played_before_publication() {
        let ring = Ring::<4>::new();
        let mut cursor = ring.tail();
        ring.push(&[1.0; 4], &[2.0; 4]);
        ring.reserved.store(6, Ordering::Relaxed);
        let mut out = [[0.0; 2]; 4];
        assert_eq!(ring.pop(&mut cursor, 4, &mut out), 0);
        ring.push(&[3.0, 4.0], &[5.0, 6.0]);
        assert_eq!(ring.pop(&mut cursor, 4, &mut out), 4);
        assert_eq!(out, [[1.0, 2.0], [1.0, 2.0], [3.0, 5.0], [4.0, 6.0]]);
    }

    #[test]
    fn reconnect_drops_old_audio_and_cursor_wraps() {
        let ring = Ring::<4>::new();
        ring.published.store(usize::MAX - 1, Ordering::Relaxed);
        ring.push(&[1.0], &[2.0]);
        let mut cursor = ring.tail();
        let mut out = [[0.0; 2]; 4];
        assert_eq!(ring.pop(&mut cursor, 4, &mut out), 0);
        ring.push(&[3.0; 2], &[4.0; 2]);
        assert_eq!(ring.pop(&mut cursor, 4, &mut out), 2);
        assert_eq!(out[..2], [[3.0, 4.0]; 2]);
        assert_eq!(cursor, 1);
    }
}
