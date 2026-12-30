//! The staging ring's bookkeeping: pure arithmetic, no D3D12.
//!
//! A [`Ring`] is a linear bump allocator over `cap` bytes. Positions grow
//! monotonically (`head` = oldest live byte, `tail` = next free byte) and the
//! offset in the buffer is `pos % cap`, so wrap-around needs no second state.
//! An allocation never straddles the end: when it would, the tail skips to the
//! next lap and the skipped bytes are charged to the allocation that caused
//! the skip (they free with it).
//!
//! Every allocation carries a **tag**: the fence value of the submission that
//! reads it. It starts [`PENDING`] (recorded but not yet submitted, never
//! reclaimable), becomes the submission's value at submit, or `0` when the
//! lease is dropped unsubmitted. Space returns in FIFO order once
//! `completed >= tag` of the oldest entry; nothing ever waits.

use std::collections::VecDeque;

/// The tag of an allocation whose submission has no fence value yet.
pub const PENDING: u64 = u64::MAX;

#[derive(Clone, Copy, Debug)]
struct Entry {
    seq: u64,
    /// Absolute position just past this allocation.
    end: u64,
    tag: u64,
}

/// One allocation: the byte offset inside the ring's buffer and its identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Alloc {
    pub seq: u64,
    pub offset: u64,
}

#[derive(Debug)]
pub struct Ring {
    cap: u64,
    head: u64,
    tail: u64,
    next_seq: u64,
    live: VecDeque<Entry>,
}

pub const fn align_up(value: u64, align: u64) -> u64 {
    value.div_ceil(align) * align
}

impl Ring {
    /// A ring of `cap` bytes (callers keep it a multiple of every alignment
    /// they will ask for).
    pub fn new(cap: u64) -> Self {
        assert!(cap > 0, "an empty ring");
        Self { cap, head: 0, tail: 0, next_seq: 0, live: VecDeque::new() }
    }

    pub fn capacity(&self) -> u64 {
        self.cap
    }

    /// Bytes between the oldest live allocation and the tail (padding included).
    pub fn used(&self) -> u64 {
        self.tail - self.head
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    /// Returns the space of every leading allocation whose tag is complete.
    pub fn reclaim(&mut self, completed: u64) {
        while let Some(front) = self.live.front() {
            if front.tag > completed {
                break;
            }
            self.head = front.end;
            self.live.pop_front();
        }
        self.restart_if_empty();
    }

    /// Nothing live: restart at a lap boundary so the next request has the
    /// whole ring (the skipped bytes belong to no one).
    fn restart_if_empty(&mut self) {
        if self.live.is_empty() {
            self.tail = align_up(self.tail, self.cap);
            self.head = self.tail;
        }
    }

    /// Reserves `size` bytes at `align` (a power of two dividing `cap`);
    /// `None` when it does not fit right now (the caller grows, never waits).
    pub fn alloc(&mut self, size: u64, align: u64) -> Option<Alloc> {
        debug_assert!(align.is_power_of_two() && self.cap % align == 0);
        let size = size.max(1);
        if size > self.cap {
            return None;
        }
        self.restart_if_empty();
        let mut start = align_up(self.tail, align);
        if start % self.cap + size > self.cap {
            start = align_up(start, self.cap);
        }
        let end = start.checked_add(size)?;
        if end - self.head > self.cap {
            return None;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.tail = end;
        self.live.push_back(Entry { seq, end, tag: PENDING });
        Some(Alloc { seq, offset: start % self.cap })
    }

    /// Sets the fence value that proves allocation `seq` no longer read.
    /// Returns false for an unknown (already reclaimed) allocation.
    pub fn tag(&mut self, seq: u64, value: u64) -> bool {
        let at = self.live.partition_point(|e| e.seq < seq);
        match self.live.get_mut(at) {
            Some(e) if e.seq == seq => {
                e.tag = value;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests;
