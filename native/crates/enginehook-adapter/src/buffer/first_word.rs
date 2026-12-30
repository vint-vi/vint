//! The first word of a meshlet buffer in a GPU chunk, for the CPU.
//!
//! The title reads the first meshlet's flags and page number whenever it sets up a
//! draw of the geometry, through the content pointer of the engine's buffer
//! record (`+0x18`). When the buffer is constructed over a chunk, [`Words::take`]
//! copies that word out of video memory into a [`Cell`] of one readback page and
//! leaves the cell's address in the record; [`Words::read`] answers it. The copy
//! runs on the copy queue with everything else a placed file needs, long before
//! the first draw: a read finds it there, and waits for its proof when not.
//!
//! The cell goes with its buffer ([`Words::release`]).

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use enginehook_contract::plan::{BufferFlags, BufferPlan, Plan, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::Key;
use enginehook_d3d12::resource::upload::DEVICE_LOST;
use enginehook_d3d12::resource::{HostResource, buffer_readback};
use enginehook_telemetry::{count, counters};

use super::record::off;
use super::{HOST_NOT_BUFFER, UNKNOWN_KEY};
use crate::device::DeviceOwner;
use crate::streamed_chunks::{gpu, gpu_range};

counters! {
    pub WORDS = "buffer/first-words";
    // Reads that came before the copy ran.
    pub WORD_WAITS = "buffer/first-word-waits";
}

/// Every cell is taken.
pub const FULL: Refusal = Refusal::new("buffer-first-word-cells");
/// The copy did not end in time: the GPU does not progress.
pub const WAIT: Refusal = Refusal::new("buffer-first-word-wait");

const WAIT_MS: u32 = 10_000;
/// Cells of a page: 128 KiB of readback memory.
const PAGE_CELLS: usize = 4096;
/// More pages than geometry fits the memory of any card for.
const PAGES: usize = 128;

/// One word and what is needed to answer it, in half a cache line.
#[repr(C, align(32))]
struct Cell {
    /// Written by the GPU.
    word: AtomicU32,
    /// The copy clock's value the word is there at.
    proof: AtomicU64,
    /// The token the record's content pointer was.
    content: AtomicUsize,
}

const _: () = assert!(size_of::<Cell>() == 32);

#[derive(Default)]
struct Taken {
    /// The pages' book keys.
    pages: Vec<Key>,
    free: Vec<u32>,
    /// The cell of a buffer.
    of: HashMap<Key, u32>,
}

/// The cells of a device owner.
pub struct Words {
    /// The mapped pages, in the order they were made (0: none yet).
    bases: [AtomicUsize; PAGES],
    taken: Mutex<Taken>,
}

impl Default for Words {
    fn default() -> Self {
        Self { bases: [const { AtomicUsize::new(0) }; PAGES], taken: Mutex::default() }
    }
}

impl Words {
    /// The cell at `address`, when it is one.
    fn cell(&self, address: usize) -> Option<&Cell> {
        for base in &self.bases {
            let base = base.load(Ordering::Acquire);
            if base == 0 {
                return None;
            }
            if address.wrapping_sub(base) < PAGE_CELLS * size_of::<Cell>() {
                // SAFETY: a page is mapped for the owner's life and holds only
                // cells, whose fields are atomics; only addresses handed out by
                // `take` are asked.
                return Some(unsafe { &*(address as *const Cell) });
            }
        }
        None
    }

    /// What the content pointer `address` of a record was before `take`.
    pub fn content(&self, address: usize) -> usize {
        self.cell(address).map_or(address, |cell| cell.content.load(Ordering::Relaxed))
    }

    /// Copies the first word of the buffer of `record` for the CPU, when its
    /// content lies in a GPU chunk.
    ///
    /// # Safety
    /// `record` is a buffer record the engine just constructed, writable
    /// through `+0x28`, which no other thread uses yet.
    pub unsafe fn take(&self, owner: &DeviceOwner, record: *mut u8) -> Result<(), Refusal> {
        // SAFETY: by this function's contract.
        let (backing, resource) = unsafe { (record.add(off::BACKING).cast::<u64>(), record.add(off::RESOURCE).cast::<u64>().read_unaligned()) };
        // SAFETY: as above.
        let content = unsafe { backing.read_unaligned() } as usize;
        let Some((chunk, offset)) = gpu_range(content, 4)? else { return Ok(()) };
        let buffer = owner.keys().get(resource as usize).ok_or(UNKNOWN_KEY)?;
        let (index, page) = self.claim(owner, buffer)?;
        let at = index as usize % PAGE_CELLS * size_of::<Cell>();
        let copied = owner.book().with_copied(chunk, page, |source, dest| {
            let (HostResource::Buffer(source), HostResource::Buffer(dest)) = (source, dest) else { return Err(HOST_NOT_BUFFER) };
            buffer_readback::record(owner.backend().uploader(), source, offset, dest, at as u64, 4).map(NonZeroU64::new)
        });
        let proof = match copied.and_then(|value| value) {
            Ok(value) => value.map_or(0, NonZeroU64::get),
            Err(refusal) => {
                self.release(buffer);
                return Err(refusal);
            }
        };
        let address = self.bases[index as usize / PAGE_CELLS].load(Ordering::Acquire) + at;
        let cell = self.cell(address).ok_or(FULL)?;
        cell.content.store(content, Ordering::Relaxed);
        cell.proof.store(proof, Ordering::Release);
        // SAFETY: as above.
        unsafe { backing.write_unaligned(address as u64) };
        count!(WORDS);
        Ok(())
    }

    /// The word at the content pointer `content` of a record: a cell's, or the
    /// content itself where it lies in RAM. `None`: a token without a cell.
    ///
    /// # Safety
    /// `content` is the pointer of a live record of the engine.
    pub unsafe fn read(&self, owner: &DeviceOwner, content: usize) -> Result<Option<u32>, Refusal> {
        let Some(cell) = self.cell(content) else {
            if gpu::is_token(content) {
                return Ok(None);
            }
            // SAFETY: content in RAM, as the engine reads it.
            return Ok(Some(unsafe { (content as *const u32).read_unaligned() }));
        };
        let proof = cell.proof.load(Ordering::Acquire);
        let uploader = owner.backend().uploader();
        // The clock stands below a copy held for somebody else's load: behind it
        // the copy itself is asked for.
        if uploader.completed_seen().copy < proof && !uploader.has_run(proof) {
            count!(WORD_WAITS);
            uploader.wait_executed(proof, WAIT_MS).map_err(|why| if why == DEVICE_LOST { why } else { WAIT })?;
        }
        Ok(Some(cell.word.load(Ordering::Acquire)))
    }

    /// Gives back the cell of `buffer`, if it has one.
    pub fn release(&self, buffer: Key) {
        // No page: no buffer ever took a cell.
        if self.bases[0].load(Ordering::Acquire) == 0 {
            return;
        }
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = taken.of.remove(&buffer) {
            taken.free.push(index);
        }
    }

    /// A free cell for `buffer` and its page's key.
    fn claim(&self, owner: &DeviceOwner, buffer: Key) -> Result<(u32, Key), Refusal> {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        if taken.free.is_empty() {
            let page = taken.pages.len();
            let base = self.bases.get(page).ok_or(FULL)?;
            let plan = BufferPlan {
                size: (PAGE_CELLS * size_of::<Cell>()) as u64,
                stride: 0,
                flags: BufferFlags::default(),
                purpose: Purpose::Readback,
            };
            let (key, published) = owner.book().create(Plan::Buffer(plan))?;
            taken.pages.push(key);
            base.store(published.mapped, Ordering::Release);
            let first = (page * PAGE_CELLS) as u32;
            taken.free.extend((first..first + PAGE_CELLS as u32).rev());
        }
        let index = taken.free.pop().ok_or(FULL)?;
        taken.of.insert(buffer, index);
        Ok((index, taken.pages[index as usize / PAGE_CELLS]))
    }
}
