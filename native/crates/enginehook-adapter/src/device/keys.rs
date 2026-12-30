//! The exact map `resource pointer -> entry` of the resources EngineHook wrote
//! into engine records.
//!
//! The pointer is the identity of an object the adapter itself created and
//! published at `+0x20` of an engine record: a lookup answers "is this one of
//! mine, and which book entry", never "what is at this address". An entry is
//! inserted before the pointer is published and removed when the engine
//! releases it; a resource the book still holds for the GPU cannot be
//! reallocated at the same address, so a stale pointer cannot match a new
//! object.
//!
//! Reads (every buffer lock, from every engine thread) take no lock and
//! allocate nothing: an open-addressing table of atomic slots, each
//! guarded by a per-slot sequence number. Inserts and removals (create,
//! release) serialize on one small mutex. The facts a lock needs (`Key`,
//! purpose, mapped CPU pointer) are fixed at create and stored with the
//! pointer, so the lock never reaches the `ResourceBook`.
//!
//! Not a second owner (rule "One owner"): the map holds no host object, no
//! state and no lifetime. It is the reverse index the engine forces on us
//! (the engine hands back only the pointer; the book is indexed by `Key`),
//! every `Key` it returns is generation-checked again by the book, and
//! `purpose`/`mapped` are immutable copies of the booked `Plan`/`Published`.
//! Answering the lookup from the book would put the slab `Mutex` on every
//! buffer lock (hot, multi-threaded) for no gain in ownership.

use std::alloc::{Layout, alloc_zeroed};
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence};

use enginehook_contract::plan::Purpose;
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::Key;

/// Two live resources with the same pointer: the map's invariant is broken.
pub const POINTER_REUSED: Refusal = Refusal::new("resource-pointer-reused");
/// The table could not grow: the host refused the larger table's memory or
/// it would pass [`MAX_BITS`].
pub const KEYS_FULL: Refusal = Refusal::new("resource-keys-full");

/// Slots of the first table (a power of two, 2 MiB). The table doubles
/// when its live entries reach half its slots, so probes stay short and the
/// count of live resources (data-driven: the streaming stores' pools; it
/// grows with the world played, no engine constant bounds it) never meets a
/// fixed bound.
const FIRST_BITS: u32 = 16;
/// The largest table: 2^30 slots (32 GiB of address space) is past any
/// resource count the process can hold; past it the map refuses by name.
const MAX_BITS: u32 = 30;
/// `ptr` of a slot never used since the last time its chain ended.
const EMPTY: usize = 0;
/// `ptr` of a removed entry whose chain continues behind it.
const TOMBSTONE: usize = 1;

/// What the lock needs, fixed at create.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: Key,
    /// `None` for a resource published without a buffer purpose (texture).
    pub purpose: Option<Purpose>,
    /// The persistent CPU pointer published at `+0x18`, 0 when none.
    pub mapped: usize,
}

const fn encode(purpose: Option<Purpose>) -> u32 {
    match purpose {
        None => 0,
        Some(Purpose::GpuOnly) => 1,
        Some(Purpose::Upload {
            persistent_map: true,
        }) => 2,
        Some(Purpose::Upload {
            persistent_map: false,
        }) => 3,
        Some(Purpose::Readback) => 4,
        Some(Purpose::CpuOnly) => 5,
    }
}

const fn decode(code: u32) -> Option<Purpose> {
    match code {
        1 => Some(Purpose::GpuOnly),
        2 => Some(Purpose::Upload {
            persistent_map: true,
        }),
        3 => Some(Purpose::Upload {
            persistent_map: false,
        }),
        4 => Some(Purpose::Readback),
        5 => Some(Purpose::CpuOnly),
        _ => None,
    }
}

/// One table slot. All zero is a valid empty slot. `seq` is odd while a
/// writer changes the slot; a reader accepts a read only if `seq` was even
/// and unchanged around it.
#[repr(C)]
struct Slot {
    seq: AtomicU32,
    purpose: AtomicU32,
    ptr: AtomicUsize,
    key: AtomicU64,
    mapped: AtomicUsize,
}

/// A consistent copy of one slot.
struct Seen {
    ptr: usize,
    entry: Entry,
}

impl Slot {
    fn read(&self) -> Seen {
        loop {
            let before = self.seq.load(Ordering::Acquire);
            if before & 1 == 0 {
                let ptr = self.ptr.load(Ordering::Relaxed);
                let purpose = self.purpose.load(Ordering::Relaxed);
                let key = self.key.load(Ordering::Relaxed);
                let mapped = self.mapped.load(Ordering::Relaxed);
                fence(Ordering::Acquire);
                if self.seq.load(Ordering::Relaxed) == before {
                    return Seen {
                        ptr,
                        entry: Entry {
                            key: Key {
                                index: (key >> 32) as u32,
                                generation: key as u32,
                            },
                            purpose: decode(purpose),
                            mapped,
                        },
                    };
                }
            }
            std::hint::spin_loop();
        }
    }

    /// Writer side; callers hold the table's writer mutex.
    fn write(&self, ptr: usize, entry: Option<Entry>) {
        let seq = self.seq.load(Ordering::Relaxed);
        self.seq.store(seq.wrapping_add(1), Ordering::Relaxed);
        fence(Ordering::Release);
        self.ptr.store(ptr, Ordering::Relaxed);
        if let Some(e) = entry {
            self.purpose.store(encode(e.purpose), Ordering::Relaxed);
            self.key.store(
                (u64::from(e.key.index) << 32) | u64::from(e.key.generation),
                Ordering::Relaxed,
            );
            self.mapped.store(e.mapped, Ordering::Relaxed);
        }
        self.seq.store(seq.wrapping_add(2), Ordering::Release);
    }
}

/// One open-addressing table of `1 << bits` slots.
struct Table {
    slots: Box<[Slot]>,
    bits: u32,
    mask: usize,
}

impl Table {
    /// A zeroed table, or `None` when the host refuses the memory. Zeroed
    /// pages are committed lazily by the OS.
    fn new(bits: u32) -> Option<Self> {
        let len = 1usize << bits;
        let layout = Layout::array::<Slot>(len).ok()?;
        // SAFETY: all-zero bytes are a valid `Slot` (atomics of integers); the
        // allocation has exactly the layout `Box<[Slot]>` of `len` elements frees.
        let slots = unsafe {
            let ptr = enginehook_telemetry::zeroed!(PAGES_TABLES, layout.size(), alloc_zeroed(layout)).cast::<Slot>();
            if ptr.is_null() {
                return None;
            }
            Box::from_raw(std::ptr::slice_from_raw_parts_mut(ptr, len))
        };
        Some(Self {
            slots,
            bits,
            mask: len - 1,
        })
    }

    /// Pointers are aligned heap addresses: one multiply spreads them.
    fn home(&self, pointer: usize) -> usize {
        ((pointer as u64 >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - self.bits)) as usize & self.mask
    }

    /// Live entries accepted before the table doubles: half the slots keeps
    /// probes short.
    fn max_live(&self) -> usize {
        self.slots.len() / 2
    }

    /// The entry of `pointer`. Lock-free.
    fn entry(&self, pointer: usize) -> Option<Entry> {
        let mut at = self.home(pointer);
        for _ in 0..self.slots.len() {
            let seen = self.slots[at].read();
            if seen.ptr == pointer {
                return Some(seen.entry);
            }
            if seen.ptr == EMPTY {
                return None;
            }
            at = (at + 1) & self.mask;
        }
        None
    }
}

/// Per resource create and release: the key map's writer.
static KEYS_WRITER: enginehook_telemetry::lock::LockStats = enginehook_telemetry::lock::LockStats::new("adapter/resource-keys");

enginehook_telemetry::counters! {
    // Times the table doubled (create path, under the writer mutex).
    pub KEYS_GROWN = "adapter/resource-keys-grown";
}

/// What the writer mutex guards: the tables a reader may still be probing.
#[derive(Default)]
struct Writer {
    /// Every table published so far, the current one last. A reader that
    /// loaded an older one may still probe it, so none is freed before the
    /// map (at most twice the current table's memory in all).
    tables: Vec<Box<Table>>,
}

/// The map. Reads are lock-free; insert and remove are exclusive and short.
///
/// Growth (create path only): when the live entries reach half the slots,
/// the writer builds a table twice the size, rehashes the live entries into
/// it and publishes it with one release store; readers load the table once
/// per lookup. The older table is kept, frozen, for readers still in it: an
/// entry inserted after the growth is published to the engine after the
/// store, so a lookup of it loads the new table; a stale reader can see an
/// entry removed after the growth, which is the same lookup-racing-release
/// the book's generation check answers.
pub struct ResourceKeys {
    current: AtomicPtr<Table>,
    writer: enginehook_telemetry::lock::NativeMutex<Writer>,
    live: AtomicUsize,
    /// [`MAX_BITS`] (smaller in tests).
    max_bits: u32,
}

impl Default for ResourceKeys {
    fn default() -> Self {
        Self::new()
    }
}

impl ResourceKeys {
    pub fn new() -> Self {
        Self::with_bits(FIRST_BITS, MAX_BITS)
    }

    fn with_bits(bits: u32, max_bits: u32) -> Self {
        let mut first = Box::new(Table::new(bits).expect("resource key table allocation"));
        let current = AtomicPtr::new(&mut *first as *mut Table);
        Self {
            current,
            writer: enginehook_telemetry::lock::NativeMutex::new(&KEYS_WRITER, Writer { tables: vec![first] }),
            live: AtomicUsize::new(0),
            max_bits,
        }
    }

    fn lock(&self) -> enginehook_telemetry::lock::NativeGuard<'_, Writer> {
        self.writer.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The published table.
    fn table(&self) -> &Table {
        // SAFETY: every published table is owned by `Writer::tables` until the
        // map drops; none is freed or moved (boxed) while `self` lives.
        unsafe { &*self.current.load(Ordering::Acquire) }
    }

    /// Records `pointer -> key` for a resource with no buffer purpose
    /// (texture). A pointer already present is refused and the entry kept.
    pub fn insert(&self, pointer: usize, key: Key) -> Result<(), Refusal> {
        self.put(
            pointer,
            Entry {
                key,
                purpose: None,
                mapped: 0,
            },
        )
    }

    /// Records a booked buffer: its key, purpose and persistent mapping.
    pub fn insert_buffer(
        &self,
        pointer: usize,
        key: Key,
        purpose: Purpose,
        mapped: usize,
    ) -> Result<(), Refusal> {
        self.put(
            pointer,
            Entry {
                key,
                purpose: Some(purpose),
                mapped,
            },
        )
    }

    fn put(&self, pointer: usize, entry: Entry) -> Result<(), Refusal> {
        let mut writer = self.lock();
        if self.live.load(Ordering::Relaxed) >= self.table().max_live() {
            self.grow(&mut writer)?;
        }
        let table = self.table();
        let mut reuse = None;
        let mut empty = None;
        let mut at = table.home(pointer);
        // One lap at most: a table of only live and removed slots has no
        // EMPTY to stop at.
        for _ in 0..table.slots.len() {
            let slot = &table.slots[at];
            match slot.ptr.load(Ordering::Relaxed) {
                EMPTY => {
                    empty = Some(at);
                    break;
                }
                TOMBSTONE => {
                    reuse.get_or_insert(at);
                }
                p if p == pointer => return Err(POINTER_REUSED),
                _ => {}
            }
            at = (at + 1) & table.mask;
        }
        let Some(at) = reuse.or(empty) else {
            return Err(KEYS_FULL);
        };
        table.slots[at].write(pointer, Some(entry));
        self.live.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Publishes a table twice the size holding every live entry. Writer
    /// mutex held: nothing changes the current table meanwhile.
    fn grow(&self, writer: &mut Writer) -> Result<(), Refusal> {
        let old = self.table();
        let bits = old.bits + 1;
        if bits > self.max_bits {
            return Err(KEYS_FULL);
        }
        let mut next = Box::new(Table::new(bits).ok_or(KEYS_FULL)?);
        for slot in old.slots.iter() {
            let seen = slot.read();
            if seen.ptr > TOMBSTONE {
                let mut at = next.home(seen.ptr);
                while next.slots[at].ptr.load(Ordering::Relaxed) != EMPTY {
                    at = (at + 1) & next.mask;
                }
                next.slots[at].write(seen.ptr, Some(seen.entry));
            }
        }
        self.current.store(&mut *next as *mut Table, Ordering::Release);
        writer.tables.push(next);
        enginehook_telemetry::count!(KEYS_GROWN);
        Ok(())
    }

    /// The entry of `pointer`, if it is one of ours. Lock-free.
    pub fn entry(&self, pointer: usize) -> Option<Entry> {
        if pointer <= TOMBSTONE {
            return None;
        }
        self.table().entry(pointer)
    }

    /// The key of `pointer`, if it is one of ours.
    pub fn get(&self, pointer: usize) -> Option<Key> {
        self.entry(pointer).map(|e| e.key)
    }

    /// Removes and returns the key of `pointer`.
    pub fn remove(&self, pointer: usize) -> Option<Key> {
        if pointer <= TOMBSTONE {
            return None;
        }
        let _writer = self.lock();
        let table = self.table();
        let mut at = table.home(pointer);
        for _ in 0..table.slots.len() {
            let seen = table.slots[at].read();
            if seen.ptr == EMPTY {
                return None;
            }
            if seen.ptr == pointer {
                table.slots[at].write(TOMBSTONE, None);
                self.live.fetch_sub(1, Ordering::Relaxed);
                Self::trim(table, at);
                return Some(seen.entry.key);
            }
            at = (at + 1) & table.mask;
        }
        None
    }

    /// A tombstone followed by an empty slot ends no chain: turn it, and the
    /// tombstones right behind it, back into empty slots.
    fn trim(table: &Table, removed: usize) {
        if table.slots[(removed + 1) & table.mask].ptr.load(Ordering::Relaxed) != EMPTY {
            return;
        }
        let mut at = removed;
        while table.slots[at].ptr.load(Ordering::Relaxed) == TOMBSTONE {
            table.slots[at].write(EMPTY, None);
            at = at.wrapping_sub(1) & table.mask;
        }
    }

    /// Live entries.
    pub fn len(&self) -> usize {
        self.live.load(Ordering::Relaxed)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
