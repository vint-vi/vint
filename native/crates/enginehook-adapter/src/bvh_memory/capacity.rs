//! The booked range behind an address the title hands to a build or a list of
//! instances, for the size checks. The size
//! of a structure is its node's ([`super::structure_bytes`]).

use enginehook_core::resources::{Backend, Key, ResourceBook, State as EntryState};

/// The GPU range `[start, end)` of a booked buffer, true while the book's
/// entry it came from lives: the address may be another buffer's afterwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Covered {
    key: Key,
    start: u64,
    end: u64,
}

impl Covered {
    /// Whether `[address, address + len)` lies inside the range.
    pub fn holds(&self, address: u64, len: u64) -> bool {
        address >= self.start && address <= self.end && self.end - address >= len
    }

    /// Whether the buffer is still booked and not released (one shared lock
    /// of its shard).
    pub fn is_live<B: Backend>(&self, book: &ResourceBook<B>) -> bool {
        book.with(self.key, |_, _| ()).is_ok()
    }

    /// The range as `(start, end)`.
    pub fn range(&self) -> (u64, u64) {
        (self.start, self.end)
    }
}

/// The range of the live booked buffer that holds `[address, address + len)`.
/// One lookup of the book's GPU address index: callers keep the answer and
/// ask again outside it or once it is not live.
pub fn covering<B: Backend>(book: &ResourceBook<B>, address: u64, len: u64) -> Option<Covered> {
    let mut found = None;
    book.gpu_hits(address, |offset, view| {
        if matches!(view.state, EntryState::Retiring { .. }) {
            return;
        }
        let room = book.backend().measure(view.host, view.plan).gpu_len;
        if offset <= room && room - offset >= len {
            found = Some(Covered { key: view.key, start: address - offset, end: address - offset + room });
        }
    });
    found
}
