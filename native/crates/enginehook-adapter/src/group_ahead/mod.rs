//! Seam `frame/group-ahead`: what stands next in the ring of the title's
//! submit thread, asked while that thread is in the call that submits a
//! group. The queue then sends a short next group together with this one
//! (`enginehook_d3d12::console::queue`, `ahead`).
//!
//! Only read: no byte of the title changes. The caller is the ring's one
//! consumer, so the record it took last and the read index stand still during
//! the call; a producer writes a record before it raises the count.

mod install;
#[cfg(test)]
mod tests;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Acquire};

use enginehook_d3d12::console::queue::{AHEAD_LISTS, Look, NextGroup};
use enginehook_d3d12::object::This;

pub use install::{audit, install};

/// Seam of the rows.
pub const SEAM: &str = "frame/group-ahead";

/// Places of the ring a producer may be filling again while the consumer
/// still works on the record it took: with so many records waiting nothing is
/// looked up.
const SPARE_PLACES: u32 = 2;

/// Where the ring lies and how its records and their entries are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ring {
    pub read: usize,
    pub count: usize,
    pub records: usize,
    pub places: u32,
    pub record_size: usize,
    pub queue_at: usize,
    pub entries_at: usize,
    pub room_at: usize,
    pub first_at: usize,
    pub entry_count_at: usize,
    pub entry_size: usize,
    pub kind_at: usize,
    pub flag_at: usize,
    pub list_at: usize,
}

/// The title's ring, set by [`install`] before the title starts.
static RING: OnceLock<Ring> = OnceLock::new();

/// One packet of the ring.
#[derive(Clone, Copy)]
struct Packet {
    queue: usize,
    entries: usize,
    room: u32,
    first: u32,
    count: u32,
}

/// An entry of a packet: a list the thread puts in its batch.
struct Entry {
    kind: u8,
    /// The frame's own list goes in a call of its own before it.
    flag: u8,
    list: usize,
}

impl Ring {
    /// # Safety
    /// The ring of a running title, or a test's of the same layout.
    unsafe fn packet(&self, place: u32) -> Packet {
        let at = self.records + place as usize * self.record_size;
        // SAFETY: by contract; aligned words of one record.
        unsafe {
            Packet {
                queue: ((at + self.queue_at) as *const usize).read_volatile(),
                entries: ((at + self.entries_at) as *const usize).read_volatile(),
                room: ((at + self.room_at) as *const u32).read_volatile(),
                first: ((at + self.first_at) as *const u32).read_volatile(),
                count: ((at + self.entry_count_at) as *const u32).read_volatile(),
            }
        }
    }

    /// Entry `n` of `packet`; the entries go round in their array.
    ///
    /// # Safety
    /// As [`Self::packet`]; `n` is below the packet's count.
    unsafe fn entry(&self, packet: &Packet, n: u32) -> Entry {
        let at = packet.entries + ((packet.first + n) % packet.room) as usize * self.entry_size;
        // SAFETY: by contract.
        unsafe {
            Entry {
                kind: ((at + self.kind_at) as *const u8).read_volatile(),
                flag: ((at + self.flag_at) as *const u8).read_volatile(),
                list: ((at + self.list_at) as *const usize).read_volatile(),
            }
        }
    }

    /// What stands behind the packet whose last call submits `lists` on
    /// `queue`.
    ///
    /// # Safety
    /// As [`Self::packet`], on the ring's consumer thread.
    pub(super) unsafe fn look(&self, queue: usize, lists: &[This]) -> Look {
        // SAFETY: by contract: an aligned word the producers raise after the
        // record is whole, and the consumer's own index.
        let (count, read) = unsafe { ((*(self.count as *const AtomicU32)).load(Acquire), (self.read as *const u32).read_volatile()) };
        if count == 0 {
            return Look::None;
        }
        if read >= self.places || count > self.places - SPARE_PLACES {
            return Look::Other;
        }
        // SAFETY: a place of the ring; the consumer took it and is not done.
        let own = unsafe { self.packet(read) };
        let sound = |packet: &Packet| packet.count != 0 && packet.count <= packet.room && packet.first < packet.room;
        if own.queue != queue || own.count as usize != lists.len() || !sound(&own) {
            return Look::NotLast;
        }
        for (n, list) in lists.iter().enumerate() {
            // SAFETY: below the packet's count.
            let entry = unsafe { self.entry(&own, n as u32) };
            // A flag on a later entry would end the batch in front of it.
            if entry.kind != 0 || entry.list != *list as usize || (n > 0 && entry.flag != 0) {
                return Look::NotLast;
            }
        }
        // SAFETY: the count says the next place is filled.
        let next = unsafe { self.packet((read + 1) % self.places) };
        if next.queue != queue || !sound(&next) || next.count as usize > AHEAD_LISTS {
            return Look::Other;
        }
        let mut found = [std::ptr::null(); AHEAD_LISTS];
        for (n, slot) in found.iter_mut().enumerate().take(next.count as usize) {
            // SAFETY: below the packet's count.
            let entry = unsafe { self.entry(&next, n as u32) };
            if entry.kind != 0 || entry.flag != 0 {
                return Look::Other;
            }
            *slot = entry.list as This;
        }
        NextGroup::new(&found[..next.count as usize]).map_or(Look::Other, Look::Next)
    }
}

/// The queue's question, from the submit thread's own call.
fn look(queue: This, lists: &[This]) -> Look {
    // SAFETY: the title's ring by the rows; every call of the direct queue's
    // execute slot is the submit thread's.
    RING.get().map_or(Look::None, |ring| unsafe { ring.look(queue as usize, lists) })
}
