//! The live native texture pointers with lock-free lookups, for the facts the
//! console layer needs about a texture it only knows by its `ID3D12Resource*`
//! (`companion`, `common_rest`, `readback`). The table owns the facts; a key
//! keeps its index and its facts' address while it lives.
//!
//! The directory is open addressing with linear probing; one word holds the
//! pointer and its index. A lookup is one load while nothing is live, else the
//! directory's address, a hash and a probe that ends at the first empty word.
//! A removal closes the gap it leaves (the words after it move back), so no
//! removed entry stays to lengthen later misses. A hit is always right: the
//! word is read whole. A miss could have passed a word while it moved, so it
//! counts only when no removal ran meanwhile ([`PtrTable::moves`]); else the
//! lookup repeats under the writer lock. Inserts and removals (texture create
//! and drop) take that lock.
//!
//! The table grows with its keys. A directory three quarters full is copied
//! into one of twice the size and published by its address: the old one is
//! never written again and never freed, so a lookup still on it answers as of
//! the moment it began (all old directories together are smaller than the
//! live one). Facts live in segments that never move. The one limit is the
//! index field: [`MAX_KEYS`] live keys.

use std::alloc::{Layout, alloc_zeroed, handle_alloc_error};
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence};

/// Bits of a directory word that hold the index.
const INDEX_BITS: u32 = 16;
/// Live keys at most: every index a directory word can name.
pub(crate) const MAX_KEYS: usize = 1 << INDEX_BITS;
/// The first directory has `1 << FIRST_BITS` words.
const FIRST_BITS: u32 = 10;
/// Facts per segment.
const SEGMENT: usize = 1024;
/// Alignment of a directory: the low bits of its address hold its log2 size.
const ALIGN: usize = 64;

/// The indices no live key holds: `freed`, then `fresh..MAX_KEYS`.
struct Free {
    freed: Vec<u16>,
    fresh: usize,
}

/// One directory: `1 << bits` words, `pointer << INDEX_BITS | index`; 0 is
/// empty.
#[derive(Clone, Copy)]
struct Dir {
    words: &'static [AtomicU64],
    bits: u32,
}

impl Dir {
    fn new(bits: u32) -> Self {
        let layout = Layout::array::<AtomicU64>(1 << bits).and_then(|l| l.align_to(ALIGN)).expect("a directory's size");
        // SAFETY: the layout is not empty; zeroed words are empty words; the
        // memory is never freed.
        let words = unsafe {
            let at = enginehook_telemetry::zeroed!(PAGES_TABLES, layout.size(), alloc_zeroed(layout)).cast::<AtomicU64>();
            if at.is_null() {
                handle_alloc_error(layout);
            }
            std::slice::from_raw_parts(at, 1 << bits)
        };
        Self { words, bits }
    }

    /// The address and the log2 size in one word.
    fn tagged(self) -> usize {
        self.words.as_ptr() as usize | self.bits as usize
    }

    /// The directory of a non-zero word [`Dir::tagged`] made.
    #[inline]
    fn of(tagged: usize) -> Self {
        let bits = (tagged & (ALIGN - 1)) as u32;
        // SAFETY: `tagged` names a directory of `1 << bits` words, never freed.
        let words = unsafe { std::slice::from_raw_parts((tagged & !(ALIGN - 1)) as *const AtomicU64, 1 << bits) };
        Self { words, bits }
    }

    #[inline]
    fn mask(self) -> usize {
        self.words.len() - 1
    }

    #[inline]
    fn home(self, key: u64) -> usize {
        // Fibonacci hashing of the pointer (its low bits are alignment).
        (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (u64::BITS - self.bits)) as usize
    }

    /// The directory entry and index of `key`, as the words read now.
    #[inline]
    fn probe(self, key: u64) -> Option<(usize, usize)> {
        let mut at = self.home(key);
        for _ in 0..self.words.len() {
            let word = self.words[at].load(Ordering::Acquire);
            if word == 0 {
                return None;
            }
            if word >> INDEX_BITS == key {
                return Some((at, (word & ((1 << INDEX_BITS) - 1)) as usize));
            }
            at = (at + 1) & self.mask();
        }
        None
    }

    /// Stores `word` at the first empty entry of its key's probe.
    fn put(self, word: u64) {
        let mut at = self.home(word >> INDEX_BITS);
        while self.words[at].load(Ordering::Relaxed) != 0 {
            at = (at + 1) & self.mask();
        }
        self.words[at].store(word, Ordering::Release);
    }
}

pub(crate) struct PtrTable<T> {
    /// The live directory ([`Dir::tagged`]); 0 before the first insert.
    dir: AtomicUsize,
    live: AtomicU32,
    /// Odd while a removal moves words.
    moves: AtomicU32,
    /// The facts, [`SEGMENT`] to a segment, allocated with the first index in
    /// it and never moved or freed.
    facts: [AtomicPtr<T>; MAX_KEYS / SEGMENT],
    writer: Mutex<Free>,
}

impl<T: Default + Send + Sync + 'static> PtrTable<T> {
    pub(crate) const fn new() -> Self {
        Self {
            dir: AtomicUsize::new(0),
            live: AtomicU32::new(0),
            moves: AtomicU32::new(0),
            facts: [const { AtomicPtr::new(std::ptr::null_mut()) }; MAX_KEYS / SEGMENT],
            writer: Mutex::new(Free { freed: Vec::new(), fresh: 0 }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Free> {
        self.writer.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether any key is live (one load).
    #[inline]
    pub(crate) fn any(&self) -> bool {
        self.live.load(Ordering::Acquire) != 0
    }

    #[inline]
    fn dir(&self) -> Option<Dir> {
        match self.dir.load(Ordering::Acquire) {
            0 => None,
            tagged => Some(Dir::of(tagged)),
        }
    }

    /// The facts at `index`; `None` for an index no key ever had a segment
    /// for.
    #[inline]
    pub(crate) fn at(&self, index: usize) -> Option<&'static T> {
        let segment = self.facts.get(index / SEGMENT)?.load(Ordering::Acquire);
        // SAFETY: a published segment holds `SEGMENT` facts and is never
        // freed; `T` is `Sync` and `'static`.
        (!segment.is_null()).then(|| unsafe { &*segment.add(index % SEGMENT) })
    }

    /// The index and facts of the live `key`.
    #[inline]
    pub(crate) fn find(&self, key: usize) -> Option<(usize, &'static T)> {
        if !self.any() || key == 0 {
            return None;
        }
        let before = self.moves.load(Ordering::Acquire);
        if let Some((_, index)) = self.dir()?.probe(key as u64) {
            return self.at(index).map(|facts| (index, facts));
        }
        fence(Ordering::Acquire);
        if before & 1 == 0 && self.moves.load(Ordering::Relaxed) == before {
            return None;
        }
        self.find_locked(key as u64)
    }

    #[cold]
    #[inline(never)]
    fn find_locked(&self, key: u64) -> Option<(usize, &'static T)> {
        let _writer = self.lock();
        let (_, index) = self.dir()?.probe(key)?;
        self.at(index).map(|facts| (index, facts))
    }

    /// The directory the next key goes into, with the writer lock held: the
    /// live one, or its copy of twice the size when it is three quarters full.
    fn room(&self) -> Dir {
        let live = self.live.load(Ordering::Relaxed) as usize;
        let grown = match self.dir() {
            None => Dir::new(FIRST_BITS),
            Some(dir) if live < dir.words.len() / 4 * 3 => return dir,
            Some(dir) => {
                let grown = Dir::new(dir.bits + 1);
                for word in dir.words {
                    match word.load(Ordering::Relaxed) {
                        0 => {}
                        word => grown.put(word),
                    }
                }
                grown
            }
        };
        self.dir.store(grown.tagged(), Ordering::Release);
        grown
    }

    /// The facts at the new `index`, with the writer lock held.
    fn facts(&self, index: usize) -> &'static T {
        if self.at(index).is_none() {
            let segment: Box<[T]> = (0..SEGMENT).map(|_| T::default()).collect();
            self.facts[index / SEGMENT].store(Box::leak(segment).as_mut_ptr(), Ordering::Release);
        }
        self.at(index).expect("the segment is published")
    }

    /// Adds `key` (not live yet); `publish` stores the caller's facts before
    /// the key is visible. `false`: [`MAX_KEYS`] keys are live, or `key` is no
    /// user pointer or already live.
    pub(crate) fn insert(&self, key: usize, publish: impl FnOnce(&T)) -> bool {
        let key = key as u64;
        let mut free = self.lock();
        if key == 0
            || key >> (u64::BITS - INDEX_BITS) != 0
            || (free.freed.is_empty() && free.fresh == MAX_KEYS)
            || self.dir().is_some_and(|dir| dir.probe(key).is_some())
        {
            return false;
        }
        let dir = self.room();
        let index = free.freed.pop().map_or_else(
            || {
                free.fresh += 1;
                free.fresh - 1
            },
            usize::from,
        );
        publish(self.facts(index));
        self.live.fetch_add(1, Ordering::AcqRel);
        dir.put(key << INDEX_BITS | index as u64);
        true
    }

    /// Removes `key`; `retire` clears the caller's facts, after the key is
    /// gone and before the index is reused. `false`: not live.
    pub(crate) fn remove(&self, key: usize, retire: impl FnOnce(&T)) -> bool {
        let mut free = self.lock();
        let Some(dir) = self.dir() else { return false };
        let Some((mut gap, index)) = dir.probe(key as u64) else { return false };
        let moves = self.moves.load(Ordering::Relaxed);
        self.moves.store(moves.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        let mut at = gap;
        loop {
            at = (at + 1) & dir.mask();
            let word = dir.words[at].load(Ordering::Relaxed);
            if word == 0 {
                break;
            }
            // A word moves into the gap unless its home lies after the gap.
            let home = dir.home(word >> INDEX_BITS);
            if (at.wrapping_sub(home) & dir.mask()) >= (at.wrapping_sub(gap) & dir.mask()) {
                dir.words[gap].store(word, Ordering::Release);
                gap = at;
            }
        }
        dir.words[gap].store(0, Ordering::Release);
        self.moves.store(moves.wrapping_add(2), Ordering::Release);
        self.live.fetch_sub(1, Ordering::AcqRel);
        retire(self.facts(index));
        free.freed.push(index as u16);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Table = PtrTable<AtomicUsize>;

    impl<T: Default + Send + Sync + 'static> PtrTable<T> {
        /// Words a lookup of the absent `key` reads.
        fn steps(&self, key: usize) -> usize {
            let dir = self.dir().unwrap();
            let home = dir.home(key as u64);
            1 + (0..dir.words.len())
                .take_while(|i| dir.words[(home + i) & dir.mask()].load(Ordering::Relaxed) != 0)
                .count()
        }
    }

    /// Texture-like pointers: distinct, 256-byte aligned.
    fn pointer(i: usize) -> usize {
        0x1_0000_0000 + (i.wrapping_mul(2_654_435_761) & 0xFFFF_FFFF) * 256
    }

    /// Adds key `i` with `i` as its fact.
    fn add(table: &Table, i: usize) -> bool {
        table.insert(pointer(i), |fact| fact.store(i, Ordering::Relaxed))
    }

    /// The fact found for key `i`.
    fn get(table: &Table, i: usize) -> Option<usize> {
        table.find(pointer(i)).map(|(_, fact)| fact.load(Ordering::Relaxed))
    }

    #[test]
    fn keys_are_found_at_their_facts_and_gone_after_removal() {
        let table = Table::new();
        assert!(!table.any() && table.find(pointer(0)).is_none() && table.at(0).is_none());
        assert!(!table.remove(pointer(0), |_| ()), "never live");
        assert!((0..12).all(|i| add(&table, i)));
        assert!(!table.insert(0, |_| ()), "no pointer");
        for i in (0..12).step_by(2) {
            assert!(table.remove(pointer(i), |fact| assert_eq!(fact.load(Ordering::Relaxed), i)));
        }
        assert!(!table.remove(pointer(0), |_| ()), "gone");
        for i in 0..12 {
            assert_eq!(get(&table, i), (i % 2 == 1).then_some(i), "key {i}");
        }
        assert!(!add(&table, 1), "already live");
    }

    #[test]
    fn an_emptied_table_is_empty() {
        let table = Table::new();
        assert!((0..48).all(|i| add(&table, i)));
        assert!((0..48).all(|i| table.remove(pointer(i * 5 % 48), |_| ())));
        assert!(!table.any());
        assert!(table.dir().unwrap().words.iter().all(|k| k.load(Ordering::Relaxed) == 0));
    }

    /// Every index is usable, indices and facts do not move when the
    /// directory grows, and only the key past the last index is refused.
    #[test]
    fn the_table_grows_to_every_index() {
        let table = Table::new();
        let mut first = Vec::new();
        for i in 0..MAX_KEYS {
            assert!(add(&table, i), "key {i}");
            if i < 700 {
                let (index, fact) = table.find(pointer(i)).unwrap();
                first.push((index, std::ptr::from_ref(fact)));
            }
        }
        assert!(!add(&table, MAX_KEYS), "no index left");
        for (i, &(index, fact)) in first.iter().enumerate() {
            let now = table.find(pointer(i)).unwrap();
            assert_eq!((now.0, std::ptr::from_ref(now.1)), (index, fact), "key {i}");
        }
        assert!((0..MAX_KEYS).all(|i| get(&table, i) == Some(i)));
        assert!(table.remove(pointer(5), |_| ()) && add(&table, MAX_KEYS), "a freed index serves again");
        assert_eq!((get(&table, 5), get(&table, MAX_KEYS)), (None, Some(MAX_KEYS)));
    }

    /// The defect this replaces: after enough churn every miss walked the
    /// whole table.
    #[test]
    fn churn_does_not_lengthen_the_misses() {
        let table = Table::new();
        const LIVE: usize = 320;
        assert!((0..LIVE).all(|i| add(&table, i)));
        // Replace a pseudo-random live key 200,000 times.
        let mut live: Vec<usize> = (0..LIVE).collect();
        let mut seed = 1u64;
        for next in LIVE..LIVE + 200_000 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let slot = (seed >> 33) as usize % LIVE;
            assert!(table.remove(pointer(live[slot]), |_| ()));
            assert!(add(&table, next));
            live[slot] = next;
        }
        let misses = 10_000;
        let steps: usize = (1_000_000..1_000_000 + misses).map(|i| table.steps(pointer(i))).sum();
        let mean = steps as f64 / misses as f64;
        println!("mean miss {mean:.2} entries");
        assert!(mean < 3.0, "mean miss {mean}");
        assert!(live.iter().all(|&i| get(&table, i) == Some(i)));
        assert_eq!(table.dir().unwrap().bits, FIRST_BITS, "churn alone does not grow it");
    }

    /// Lookups of keys that stay live never miss while others churn and the
    /// directory grows under them.
    #[test]
    fn a_live_key_is_always_found_beside_churn_and_growth() {
        use std::sync::atomic::AtomicBool;
        let table = Table::new();
        assert!((0..16).all(|i| add(&table, i)));
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        for i in 0..16 {
                            assert_eq!(get(&table, i), Some(i), "key {i}");
                        }
                    }
                });
            }
            // Four keys in, three out: 25,000 more live at the end.
            for i in 16..100_016 {
                assert!(add(&table, i));
                if i % 4 != 0 {
                    assert!(table.remove(pointer(i), |_| ()));
                }
            }
            done.store(true, Ordering::Relaxed);
        });
        assert!(table.dir().unwrap().bits > FIRST_BITS + 4);
    }
}
