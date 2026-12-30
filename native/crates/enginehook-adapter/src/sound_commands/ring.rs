//! The four slots of the game update's client: made, handed over, taken by the
//! mixer and freed. Layout and rules as in the title's own functions.

use std::sync::atomic::{AtomicU8, AtomicU32, Ordering, fence};

use enginehook_contract::refusal::Refusal;

/// A buffer or a semaphore of the client could not be made.
const NO_BUFFER: Refusal = Refusal::new("sound-commands-buffer");
/// The client's current slot is none of the ring's.
pub const BAD_INDEX: Refusal = Refusal::new("sound-commands-index");

/// The client's slots by the title's index, in the order of the hand-over.
/// 2 to 5 would lie on the title's buffers and fields.
pub const RING: [i32; 4] = [0, 1, 6, 7];
/// The slots this seam adds and the buffer record of each.
const ADDED: [(i32, usize); 2] = [(RING[2], RECORDS), (RING[3], RECORDS + RECORD_BYTES)];
/// Where the added buffer records start: behind the last slot.
const RECORDS: usize = 8 * SLOT_BYTES;
/// The client's allocation: the title's 0xD8 bytes, the two slots, the two
/// records.
pub const BYTES: u32 = (RECORDS + 2 * RECORD_BYTES) as u32;

const SLOT_BYTES: usize = 0x28;
const RECORD_BYTES: usize = 0x38;

/// Fields of the client.
mod client {
    /// The current slot (i32).
    pub const INDEX: usize = 0xC8;
    /// The number of the next hand-over.
    pub const NEXT: usize = 0xCC;
    /// The number of the last buffer the mixer took.
    pub const TAKEN: usize = 0xD0;
}
/// Fields of a slot; the buffer record's address is its first.
mod slot {
    pub const COMMANDS: usize = 0x08;
}
/// Fields of a buffer record; the semaphore is its first.
mod record {
    /// 1 from the hand-over until the mixer is done with it.
    pub const FULL: usize = 0x28;
    /// The block count the update noted.
    pub const NOTED: usize = 0x2C;
    /// The number of its hand-over.
    pub const NUMBER: usize = 0x30;
}

/// The title's walk over a slot's commands (24 bytes on its stack).
#[repr(C)]
#[derive(Default)]
pub struct Walk {
    pub slot: usize,
    pub at: u32,
    pub seen: u32,
    pub kept: u32,
}

/// The title's functions and numbers, resolved from the site rows.
pub struct Calls {
    /// The address of the pointer to the list of clients.
    pub clients: usize,
    /// Where the mixer keeps its count of blocks.
    pub block_count: usize,
    /// How many blocks after the noted one a buffer is taken.
    pub delay: u32,
    pub create: extern "system" fn(u32, u32) -> u32,
    pub slot_init: extern "system" fn(usize) -> usize,
    /// Makes two buffer records in a row, each with its semaphore (free: 1).
    pub buffers_init: extern "system" fn(usize) -> usize,
    /// Allocates a slot's commands and binds its buffer record.
    pub slot_fill: extern "system" fn(usize, u32, usize, u32) -> usize,
    pub slot_free: extern "system" fn(usize) -> usize,
    pub close_handle: extern "system" fn(usize) -> i32,
    pub walk_begin: extern "system" fn(*mut Walk, usize) -> usize,
    pub walk_next: extern "system" fn(*mut Walk) -> usize,
    pub run: extern "system" fn(usize, usize) -> usize,
    pub walk_end: extern "system" fn(usize, u32),
    pub release: extern "system" fn(usize, i32) -> i32,
}

/// A client of the title made in an allocation of [`BYTES`].
#[derive(Clone, Copy)]
pub struct Client(pub usize);

/// # Safety
/// `at` is a live, aligned word that is only written as an atomic or before
/// it is shared.
unsafe fn word<'a>(at: usize) -> &'a AtomicU32 {
    // SAFETY: by this function's contract.
    unsafe { AtomicU32::from_ptr(at as *mut u32) }
}

/// # Safety
/// As [`word`], for the full mark of the record at `record`.
unsafe fn full<'a>(record: usize) -> &'a AtomicU8 {
    // SAFETY: by this function's contract.
    unsafe { AtomicU8::from_ptr((record + record::FULL) as *mut u8) }
}

impl Client {
    pub fn slot(self, index: i32) -> usize {
        self.0 + index as usize * SLOT_BYTES
    }

    /// # Safety
    /// A live client whose slot `index` is made.
    unsafe fn record(self, index: i32) -> usize {
        // SAFETY: the slot's first field, by this function's contract.
        unsafe { (self.slot(index) as *const usize).read() }
    }

    /// Makes the two added slots with the title's own functions, in the
    /// order of the title's client maker.
    ///
    /// # Safety
    /// A client the title just made in an allocation of [`BYTES`], nothing
    /// handed over yet.
    pub unsafe fn widen(self, id: u32, bytes: u32, calls: &Calls) -> Result<(), Refusal> {
        for (index, _) in ADDED {
            (calls.slot_init)(self.slot(index));
        }
        (calls.buffers_init)(self.0 + RECORDS);
        for (index, record) in ADDED {
            (calls.slot_fill)(self.slot(index), bytes, self.0 + record, id);
            // SAFETY: the slot and record just written, inside the client.
            let (commands, semaphore) = unsafe {
                (((self.slot(index) + slot::COMMANDS) as *const usize).read(), ((self.0 + record) as *const usize).read())
            };
            if commands == 0 || semaphore == 0 {
                return Err(NO_BUFFER);
            }
        }
        Ok(())
    }

    /// The title's hand-over with the ring's next slot in place of the other
    /// of two; `Err` names an index that is not of the ring.
    ///
    /// # Safety
    /// A live widened client, on the thread that filled the current slot.
    pub unsafe fn hand_over(self, noted: u32) -> Result<(), i32> {
        // SAFETY: the client's fields and the current slot's record.
        unsafe {
            let index = word(self.0 + client::INDEX);
            let current = index.load(Ordering::Relaxed) as i32;
            let at = RING.iter().position(|slot| *slot == current).ok_or(current)?;
            let record = self.record(current);
            word(record + record::NOTED).store(noted, Ordering::Relaxed);
            let next = word(self.0 + client::NEXT);
            let number = next.load(Ordering::Relaxed);
            next.store(number.wrapping_add(1), Ordering::Relaxed);
            word(record + record::NUMBER).store(number, Ordering::Relaxed);
            fence(Ordering::SeqCst);
            full(record).store(1, Ordering::Release);
            index.store(RING[(at + 1) % RING.len()] as u32, Ordering::Release);
        }
        Ok(())
    }

    /// The full slot that was handed over first.
    ///
    /// # Safety
    /// A live widened client.
    unsafe fn first_full(self) -> Option<i32> {
        let mut first: Option<(u32, i32)> = None;
        for index in RING {
            // SAFETY: by this function's contract; the number is read after
            // the full mark that publishes it.
            let number = unsafe {
                let record = self.record(index);
                if full(record).load(Ordering::Acquire) & 1 == 0 {
                    continue;
                }
                word(record + record::NUMBER).load(Ordering::Relaxed)
            };
            if first.is_none_or(|(least, _)| number < least) {
                first = Some((number, index));
            }
        }
        first.map(|(_, index)| index)
    }

    /// Takes the buffers that are old enough, first handed over first, runs
    /// their commands on `mixer` and frees them. `blocks` is the mixer's
    /// count.
    ///
    /// # Safety
    /// A live widened client and its mixer, on the mixer's thread.
    pub unsafe fn collect(self, mixer: usize, blocks: u32, calls: &Calls) {
        for _ in RING {
            // SAFETY: by this function's contract. The look is made twice:
            // the update may hand over two slots while the first look passes
            // between them and would see only the later one. Whatever was
            // handed over before a slot seen full is seen by the second look.
            let Some(index) = (unsafe { self.first_full().and_then(|_| self.first_full()) }) else { return };
            // SAFETY: a full slot is the mixer's until its mark is cleared.
            unsafe {
                let record = self.record(index);
                if blocks < word(record + record::NOTED).load(Ordering::Relaxed).wrapping_add(calls.delay) {
                    return;
                }
                let number = word(record + record::NUMBER).load(Ordering::Relaxed);
                word(self.0 + client::TAKEN).store(number, Ordering::Relaxed);
                let mut walk = Walk::default();
                (calls.walk_begin)(&mut walk, self.slot(index));
                loop {
                    let command = (calls.walk_next)(&mut walk);
                    if command == 0 {
                        break;
                    }
                    (calls.run)(mixer, command);
                }
                (calls.walk_end)(walk.slot, walk.kept);
                full(record).store(0, Ordering::Release);
                (calls.release)((record as *const usize).read(), 1);
            }
        }
    }

    /// Closes the added semaphores and frees the added slots' commands, full
    /// or not, as the title does with its own two.
    ///
    /// # Safety
    /// A widened client at the end of its life; nobody uses it any more.
    pub unsafe fn close(self, calls: &Calls) {
        for (index, record) in ADDED.into_iter().rev() {
            // SAFETY: the record's semaphore, made by `widen`.
            (calls.close_handle)(unsafe { ((self.0 + record) as *const usize).read() });
            (calls.slot_free)(self.slot(index));
        }
    }
}
