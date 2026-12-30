//! The pool's blocks by room: each block filed under the bucket of its
//! largest free bound ([`RangeAllocator::largest_free_bound`]), found in
//! `(bound, block)` order with bitmaps and `tzcnt`.
//!
//! The order is the one an ordered set of `(bound, block)` gives: buckets
//! ascending (their bounds are distinct and ordered, `range::bucket_index`),
//! blocks ascending inside one. A summary bit per bucket says which hold a
//! block; each bucket has a bitmap over the block slots. A lookup is a
//! `tzcnt` over the summary, then over the bucket's words: a few hundred
//! blocks are a handful of words.
//!
//! [`RangeAllocator::largest_free_bound`]: super::range::RangeAllocator::largest_free_bound

use super::range::{BUCKETS, bucket_index};

const SUMMARY: usize = BUCKETS.div_ceil(64);

pub struct Rooms {
    shift: u32,
    /// Bit `b`: bucket `b` holds a block.
    summary: [u64; SUMMARY],
    /// Per bucket: one bit per block slot. Grown when a slot past the words
    /// is filed (a new block), never on a lookup.
    members: Vec<Vec<u64>>,
    /// Per bucket: how many blocks it holds.
    counts: Vec<u32>,
}

impl Rooms {
    /// For blocks whose ranges are in units of `granule` bytes.
    pub fn new(granule: u64) -> Self {
        Self {
            shift: granule.trailing_zeros(),
            summary: [0; SUMMARY],
            members: vec![Vec::new(); BUCKETS],
            counts: vec![0; BUCKETS],
        }
    }

    /// The bucket of a bound in bytes: the first whose bounds reach it.
    fn bucket(&self, bytes: u64) -> Option<usize> {
        bucket_index(bytes.div_ceil(1u64 << self.shift))
    }

    /// Files block `idx` under `bound` (a bound of 0 is never filed).
    pub fn file(&mut self, bound: u64, idx: u32) {
        let Some(b) = self.bucket(bound).filter(|_| bound > 0) else { return };
        let (word, bit) = (idx as usize / 64, 1u64 << (idx % 64));
        let words = &mut self.members[b];
        if words.len() <= word {
            words.resize(word + 1, 0);
        }
        if words[word] & bit == 0 {
            words[word] |= bit;
            self.counts[b] += 1;
            self.summary[b / 64] |= 1 << (b % 64);
        }
    }

    /// Removes block `idx` filed under `bound` (nothing if it is not).
    pub fn unfile(&mut self, bound: u64, idx: u32) {
        let Some(b) = self.bucket(bound).filter(|_| bound > 0) else { return };
        let (word, bit) = (idx as usize / 64, 1u64 << (idx % 64));
        let Some(w) = self.members[b].get_mut(word) else { return };
        if *w & bit != 0 {
            *w &= !bit;
            self.counts[b] -= 1;
            if self.counts[b] == 0 {
                self.summary[b / 64] &= !(1 << (b % 64));
            }
        }
    }

    /// Fills `out` with the first blocks whose bound is at least `need`
    /// bytes, in `(bound, block)` order; returns how many.
    pub fn first_at_least(&self, need: u64, out: &mut [u32]) -> usize {
        let Some(mut b) = self.bucket(need) else { return 0 };
        let mut n = 0;
        while n < out.len() {
            let Some(next) = self.next_bucket(b) else { break };
            for (i, &word) in self.members[next].iter().enumerate() {
                let mut w = word;
                while w != 0 && n < out.len() {
                    out[n] = (i * 64) as u32 + w.trailing_zeros();
                    n += 1;
                    w &= w - 1;
                }
                if n == out.len() {
                    break;
                }
            }
            b = next + 1;
        }
        n
    }

    /// The first bucket at or above `b` that holds a block.
    fn next_bucket(&self, b: usize) -> Option<usize> {
        let mut word = b / 64;
        if word >= SUMMARY {
            return None;
        }
        let mut bits = self.summary[word] & (!0u64 << (b % 64));
        loop {
            if bits != 0 {
                return Some(word * 64 + bits.trailing_zeros() as usize);
            }
            word += 1;
            if word >= SUMMARY {
                return None;
            }
            bits = self.summary[word];
        }
    }

    pub fn clear(&mut self) {
        self.summary = [0; SUMMARY];
        self.members.iter_mut().for_each(Vec::clear);
        self.counts.fill(0);
    }
}
