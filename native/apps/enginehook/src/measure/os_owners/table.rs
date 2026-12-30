//! Live blocks by address, each with its owner: what the OS heap's hook adds
//! to and takes from on every call. Nothing here allocates from a heap, waits
//! without an end or panics: a shard that stays taken (its thread was stopped
//! or ended while it held it) costs a counted miss.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use enginehook_telemetry::doing;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};

/// Bits of an address a process can have; the owner lies above them.
const ADDRESS: u32 = 48;
/// Entries of a shard when it is first used.
const FIRST: usize = 1 << 10;
/// The thread's word while a table takes pages of its own: they are no
/// caller's, and booking them would come back into the table.
pub const GROWING: usize = 1 << 9;
/// Tries for a taken shard before the block is counted as missed.
const TRIES: u32 = 20_000;

/// A block: its address and owner in one word (0: empty), and one figure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
struct Entry {
    word: u64,
    value: u64,
}

impl Entry {
    fn base(self) -> usize {
        (self.word & ((1 << ADDRESS) - 1)) as usize
    }

    fn found(self) -> Found {
        Found { owner: (self.word >> ADDRESS) as u16, value: self.value }
    }
}

/// What the table held of an address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub owner: u16,
    pub value: u64,
}

struct Inner {
    entries: *mut Entry,
    /// A power of two; 0 before the first use.
    room: usize,
    held: usize,
}

#[repr(align(64))]
struct Shard {
    taken: AtomicBool,
    inner: UnsafeCell<Inner>,
}

// SAFETY: `inner` is reached only by the thread that set `taken`.
unsafe impl Sync for Shard {}

/// A table of `SHARDS` (a power of two) independent parts.
pub struct Blocks<const SHARDS: usize> {
    shards: [Shard; SHARDS],
    missed: AtomicU64,
}

fn mixed(base: usize) -> usize {
    ((base as u64 >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 24) as usize
}

fn pages(entries: usize) -> *mut Entry {
    struct Growing(usize);
    impl Drop for Growing {
        fn drop(&mut self) {
            doing::set(self.0);
        }
    }
    let _growing = Growing(doing::get());
    doing::set(doing::get() | GROWING);
    // SAFETY: a fresh zeroed allocation, or null.
    unsafe { VirtualAlloc(std::ptr::null(), entries * size_of::<Entry>(), MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) }.cast()
}

impl Inner {
    fn all(&mut self) -> &mut [Entry] {
        if self.room == 0 {
            return &mut [];
        }
        // SAFETY: `room` entries of this shard's own pages.
        unsafe { std::slice::from_raw_parts_mut(self.entries, self.room) }
    }

    /// Makes room for one more; false when the system has none.
    fn grow(&mut self) -> bool {
        if self.held < self.room / 4 * 3 {
            return true;
        }
        let room = if self.room == 0 { FIRST } else { self.room * 2 };
        let entries = pages(room);
        if entries.is_null() {
            return false;
        }
        let mut next = Inner { entries, room, held: 0 };
        for entry in self.all().iter().filter(|e| e.word != 0) {
            next.put(*entry);
        }
        if self.room != 0 {
            // SAFETY: this shard's old pages, read for the last time above.
            unsafe { VirtualFree(self.entries.cast(), 0, MEM_RELEASE) };
        }
        *self = next;
        true
    }

    /// Adds `entry`, or replaces the one of its address and answers it.
    fn put(&mut self, entry: Entry) -> Option<Found> {
        let mask = self.room - 1;
        let mut at = mixed(entry.base()) & mask;
        let all = self.all();
        while all[at].word != 0 {
            if all[at].base() == entry.base() {
                return Some(std::mem::replace(&mut all[at], entry).found());
            }
            at = (at + 1) & mask;
        }
        all[at] = entry;
        self.held += 1;
        None
    }

    fn at(&mut self, base: usize) -> Option<usize> {
        let mask = self.room.checked_sub(1)?;
        let mut at = mixed(base) & mask;
        let all = self.all();
        while all[at].word != 0 {
            if all[at].base() == base {
                return Some(at);
            }
            at = (at + 1) & mask;
        }
        None
    }

    fn take(&mut self, base: usize) -> Option<Found> {
        let mut at = self.at(base)?;
        let mask = self.room - 1;
        let all = self.all();
        let found = all[at].found();
        // The entries after it move back: no probe ever crosses a hole.
        let mut next = (at + 1) & mask;
        while all[next].word != 0 {
            let from = mixed(all[next].base()) & mask;
            if (next.wrapping_sub(from) & mask) >= (next.wrapping_sub(at) & mask) {
                all[at] = all[next];
                at = next;
            }
            next = (next + 1) & mask;
        }
        all[at].word = 0;
        self.held -= 1;
        Some(found)
    }
}

impl<const SHARDS: usize> Blocks<SHARDS> {
    pub const fn new() -> Self {
        Self {
            shards: [const {
                Shard { taken: AtomicBool::new(false), inner: UnsafeCell::new(Inner { entries: std::ptr::null_mut(), room: 0, held: 0 }) }
            }; SHARDS],
            missed: AtomicU64::new(0),
        }
    }

    /// Runs `work` on the shard of `base`; `None`, and a miss, when it stays taken.
    fn on<R>(&self, base: usize, work: impl FnOnce(&mut Inner) -> R) -> Option<R> {
        // The bits the shard's own index does not use.
        self.shard((base >> 4).wrapping_mul(0x2545_F491) >> 16 & (SHARDS - 1), work)
    }

    fn shard<R>(&self, index: usize, work: impl FnOnce(&mut Inner) -> R) -> Option<R> {
        let shard = &self.shards[index];
        let mut tries = 0;
        while shard.taken.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            tries += 1;
            if tries > TRIES {
                self.missed.fetch_add(1, Ordering::Relaxed);
                return None;
            }
            if tries > 64 {
                std::thread::yield_now();
            } else {
                std::hint::spin_loop();
            }
        }
        // SAFETY: this thread holds the shard until the store below.
        let out = work(unsafe { &mut *shard.inner.get() });
        shard.taken.store(false, Ordering::Release);
        Some(out)
    }

    /// Books the block at `base`: whether it did, and what was still booked there.
    pub fn add(&self, base: usize, owner: u16, value: u64) -> (bool, Option<Found>) {
        let entry = Entry { word: base as u64 & ((1 << ADDRESS) - 1) | u64::from(owner) << ADDRESS, value };
        match self.on(base, |inner| inner.grow().then(|| inner.put(entry))) {
            Some(Some(old)) => (true, old),
            Some(None) => {
                self.missed.fetch_add(1, Ordering::Relaxed);
                (false, None)
            }
            None => (false, None),
        }
    }

    /// Takes the block at `base` out.
    pub fn take(&self, base: usize) -> Option<Found> {
        self.on(base, |inner| inner.take(base)).flatten()
    }

    pub fn get(&self, base: usize) -> Option<Found> {
        self.on(base, |inner| inner.at(base).map(|at| inner.all()[at].found())).flatten()
    }

    /// Blocks that found no room or a shard that stayed taken.
    pub fn missed(&self) -> u64 {
        self.missed.load(Ordering::Relaxed)
    }

    /// Hands every block to `see`, a shard at a time: copied while the shard is
    /// held, seen after, so `see` may allocate.
    pub fn each(&self, mut see: impl FnMut(usize, Found)) {
        let mut copied: Vec<Entry> = Vec::new();
        for i in 0..SHARDS {
            // The room asked for outside the shard; more may come meanwhile.
            for _ in 0..4 {
                copied.clear();
                let held = self.shard(i, |inner| inner.held).unwrap_or(0);
                copied.reserve(held + held / 8 + 16);
                let room = copied.capacity();
                let whole = self.shard(i, |inner| {
                    if inner.held > room {
                        return false;
                    }
                    copied.extend(inner.all().iter().filter(|e| e.word != 0));
                    true
                });
                if whole != Some(false) {
                    break;
                }
            }
            copied.iter().for_each(|e| see(e.base(), e.found()));
        }
    }

    /// The bases of the table's own pages.
    pub fn own_pages(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(SHARDS);
        for i in 0..SHARDS {
            let base = self.shard(i, |inner| if inner.room == 0 { 0 } else { inner.entries as usize });
            out.extend(base.filter(|&b| b != 0));
        }
        out
    }

    /// The bytes of the table's own pages.
    pub fn bytes(&self) -> u64 {
        (0..SHARDS).filter_map(|i| self.shard(i, |inner| inner.room * size_of::<Entry>())).sum::<usize>() as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_come_and_go_and_every_one_is_found() {
        static TABLE: Blocks<4> = Blocks::new();
        let base = |n: usize| 0x1_0000 + n * 0x10;
        for n in 0..20_000 {
            assert_eq!(TABLE.add(base(n), (n % 1000) as u16, n as u64), (true, None));
        }
        for n in (0..20_000).step_by(3) {
            assert_eq!(TABLE.take(base(n)), Some(Found { owner: (n % 1000) as u16, value: n as u64 }));
            assert_eq!(TABLE.take(base(n)), None);
        }
        for n in 0..20_000 {
            assert_eq!(TABLE.get(base(n)).is_some(), n % 3 != 0, "{n}");
        }
        assert_eq!(TABLE.add(base(1), 7, 9), (true, Some(Found { owner: 1, value: 1 })), "an address used again");
        assert_eq!(TABLE.get(base(1)), Some(Found { owner: 7, value: 9 }));
        assert_eq!(TABLE.missed(), 0);
        assert!(TABLE.bytes() >= 13_000 * 16);
        let mut seen = std::collections::HashMap::new();
        TABLE.each(|base, found| assert_eq!(seen.insert(base, found), None));
        assert_eq!(seen.len(), 20_000 - 20_000usize.div_ceil(3) + usize::from(1 % 3 == 0));
        assert_eq!(seen[&base(1)], Found { owner: 7, value: 9 });
        assert_eq!(TABLE.own_pages().len(), 4);
    }

    #[test]
    fn threads_leave_an_empty_table() {
        static TABLE: Blocks<8> = Blocks::new();
        std::thread::scope(|s| {
            for t in 0..6usize {
                s.spawn(move || {
                    for n in 0..30_000 {
                        let base = 0x7FF0_0000_0000 + t * 0x1000_0000 + n * 0x20;
                        assert!(TABLE.add(base, t as u16, 1).0);
                        if n >= 10 {
                            assert!(TABLE.take(base - 10 * 0x20).is_some());
                        }
                    }
                });
            }
        });
        let left: usize = (0..8).map(|i| TABLE.shard(i, |inner| inner.held).unwrap()).sum();
        assert_eq!((left, TABLE.missed()), (60, 0));
    }

    /// A stopped thread's shard costs a miss, not a hang.
    #[test]
    fn a_shard_that_stays_taken_is_given_up() {
        static TABLE: Blocks<1> = Blocks::new();
        TABLE.shards[0].taken.store(true, Ordering::Release);
        assert_eq!(TABLE.add(0x1000, 1, 1), (false, None));
        assert_eq!(TABLE.missed(), 1);
    }
}
