//! Who owns each block of the program heap (`gpu_time::program_on`): the pure
//! table, with no device or lock.
//!
//! A recording thread takes a free block, records into it and closes it with
//! what the reader needs to read it later. The reader thread
//! (`gpu_time::reader_on`) moves the closed payloads out ([`Blocks::pick`]),
//! waits for their values, aggregates them on its own, and gives the blocks
//! back ([`Blocks::free`]). So the lock around the table is held for a few
//! moves, never for a read, a sum or a file.

use std::time::{Duration, Instant};

enum State<T> {
    Free,
    /// Reserved by a recording generation at the instant.
    Armed(Instant),
    Closed(Instant, T),
    /// The reader has the payload.
    Reading,
}

struct Slot<T> {
    ticket: u64,
    state: State<T>,
}

/// A closed block the reader took.
pub struct Picked<T> {
    pub block: u32,
    pub closed: Instant,
    pub payload: T,
}

pub struct Blocks<T> {
    slots: Vec<Slot<T>>,
    next: usize,
    tickets: u64,
    free: usize,
}

impl<T> Blocks<T> {
    pub fn new(count: u32) -> Self {
        let slots: Vec<Slot<T>> = (0..count).map(|_| Slot { ticket: 0, state: State::Free }).collect();
        Self { next: 0, tickets: 0, free: slots.len(), slots }
    }

    /// The next free block and its new ticket.
    pub fn take(&mut self, now: Instant) -> Option<(u32, u64)> {
        if self.free == 0 {
            return None;
        }
        let count = self.slots.len();
        let at = (0..count).map(|step| (self.next + step) % count).find(|&at| matches!(self.slots[at].state, State::Free))?;
        self.tickets += 1;
        self.slots[at] = Slot { ticket: self.tickets, state: State::Armed(now) };
        self.next = (at + 1) % count;
        self.free -= 1;
        Some((at as u32, self.tickets))
    }

    /// Fewer than half the blocks are free: the reader should not wait for
    /// its period.
    pub fn low(&self) -> bool {
        self.free < self.slots.len() / 2
    }

    /// Whether the generation of `ticket` still holds `block`.
    pub fn armed(&self, block: u32, ticket: u64) -> bool {
        let slot = &self.slots[block as usize];
        slot.ticket == ticket && matches!(slot.state, State::Armed(_))
    }

    /// Closes the generation's block with `payload`; gives the payload back
    /// when the block was given up meanwhile.
    pub fn close(&mut self, block: u32, ticket: u64, now: Instant, payload: T) -> Result<(), T> {
        if !self.armed(block, ticket) {
            return Err(payload);
        }
        self.slots[block as usize].state = State::Closed(now, payload);
        Ok(())
    }

    /// Closed under `ticket` and not given back: its values may still be
    /// resolved.
    pub fn live(&self, block: u32, ticket: u64) -> bool {
        let slot = &self.slots[block as usize];
        slot.ticket == ticket && matches!(slot.state, State::Closed(..) | State::Reading)
    }

    /// Moves every closed payload to `out`, and frees the blocks whose
    /// generation did not close within `stale`.
    pub fn pick(&mut self, now: Instant, stale: Duration, out: &mut Vec<Picked<T>>) {
        for (at, slot) in self.slots.iter_mut().enumerate() {
            match std::mem::replace(&mut slot.state, State::Reading) {
                State::Closed(closed, payload) => out.push(Picked { block: at as u32, closed, payload }),
                State::Armed(since) if now.duration_since(since) >= stale => {
                    slot.state = State::Free;
                    self.free += 1;
                }
                other => slot.state = other,
            }
        }
    }

    /// Gives back a block in use.
    pub fn free(&mut self, block: u32) {
        let slot = &mut self.slots[block as usize];
        if !matches!(slot.state, State::Free) {
            slot.state = State::Free;
            self.free += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STALE: Duration = Duration::from_secs(5);

    #[test]
    fn a_block_is_read_once_and_free_only_after_the_reader_gives_it_back() {
        let now = Instant::now();
        let mut b: Blocks<&str> = Blocks::new(2);
        let (first, t1) = b.take(now).unwrap();
        let (second, t2) = b.take(now).unwrap();
        assert!(b.take(now).is_none() && b.low());
        assert!(!b.live(first, t1), "nothing to resolve before the close");
        assert_eq!(b.close(first, t1, now, "a"), Ok(()));
        assert_eq!(b.close(first, t1, now, "again"), Err("again"));
        let mut out = Vec::new();
        b.pick(now, STALE, &mut out);
        assert_eq!(out.iter().map(|p| (p.block, p.payload)).collect::<Vec<_>>(), [(first, "a")]);
        // The reader waits for its values: still resolvable, not free, not
        // handed out twice.
        assert!(b.live(first, t1) && b.take(now).is_none());
        b.pick(now, STALE, &mut out);
        assert_eq!(out.len(), 1);
        b.free(first);
        b.free(first);
        assert!(!b.live(first, t1));
        let (again, t3) = b.take(now).unwrap();
        assert!(again == first && t3 > t2 && !b.live(first, t1));
        assert!(b.take(now).is_none(), "a second free counts once");
        assert!(b.armed(second, t2));
    }

    #[test]
    fn a_generation_that_never_closes_loses_its_block_and_its_late_close_is_refused() {
        let now = Instant::now();
        let mut b: Blocks<u8> = Blocks::new(1);
        let (block, old) = b.take(now).unwrap();
        let mut out = Vec::new();
        b.pick(now, STALE, &mut out);
        assert!(b.armed(block, old));
        b.pick(now + STALE, STALE, &mut out);
        assert!(out.is_empty() && !b.armed(block, old));
        let (_, new) = b.take(now).unwrap();
        assert_eq!(b.close(block, old, now, 1), Err(1));
        assert!(b.armed(block, new), "the new holder keeps it");
    }
}
