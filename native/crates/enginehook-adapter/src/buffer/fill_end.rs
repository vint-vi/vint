//! Triangle batches: the engine
//! creates the vertex buffer through the compact create with the batch's CPU array as request `+0x10`, and the three fillers that write
//! that array. On the console the buffer *is* the array; on PC the create
//! books a GPU-only buffer without content ([`Entry::FilledContent`]) and the
//! array is copied once when its filler returns:
//!
//! - `object`: the array was filled before the create; the copy follows the create's success.
//! - `container`: the filler creates the pending batch, fills it and makes it the current one (`[c+current] = pending`); on failure it
//!   clears every batch. The copy runs when the batch the call found pending is current after it: the engine's own publish.
//!
//! The site rows carry the offsets; the wrapped function is the row's own
//! call target. The wrappers forward the four argument registers and the
//! return value unchanged.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, hex, stop_with};
use enginehook_telemetry::count;

use super::decode::Entry;
use super::holder::{CompactArgs, compact_create};
use super::{DEVICE_MISSING, NOT_INSTALLED, SEAM_CREATE};
use crate::device;

/// The wrapped fillers, by the row field `fill`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    Create,
    Rebuild,
    Refill,
}

impl Fill {
    pub const ALL: [Fill; 3] = [Fill::Create, Fill::Rebuild, Fill::Refill];

    pub fn parse(name: &str) -> Option<Fill> {
        match name {
            "batch-create" => Some(Fill::Create),
            "batch-rebuild" => Some(Fill::Rebuild),
            "batch-refill" => Some(Fill::Refill),
            _ => None,
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// The offsets a fill-end row states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FillFacts {
    /// The wrapped function (image address of the row's call target).
    pub original: usize,
    /// Batch: its vertex buffer record (`[batch+0x20]`).
    pub record_offset: usize,
    /// Container: the pending batch the filler builds, or `None` when the
    /// argument is the batch itself.
    pub pending_offset: Option<usize>,
    /// Container: the current batch after the filler's publish.
    pub current_offset: usize,
}

/// Per fill: original, record, pending (+1, 0 = none), current.
static FACTS: [[AtomicUsize; 4]; 3] = [const { [const { AtomicUsize::new(0) }; 4] }; 3];

/// Publishes a row's facts before the row is patched.
pub fn set_facts(fill: Fill, facts: FillFacts) {
    let slot = &FACTS[fill.index()];
    slot[1].store(facts.record_offset, Ordering::Relaxed);
    slot[2].store(facts.pending_offset.map_or(0, |o| o + 1), Ordering::Relaxed);
    slot[3].store(facts.current_offset, Ordering::Relaxed);
    slot[0].store(facts.original, Ordering::Release);
}

fn facts(fill: Fill) -> FillFacts {
    let slot = &FACTS[fill.index()];
    let original = slot[0].load(Ordering::Acquire);
    if original == 0 {
        stop_with(SEAM_CREATE, NOT_INSTALLED, &[]);
    }
    FillFacts {
        original,
        record_offset: slot[1].load(Ordering::Relaxed),
        pending_offset: slot[2].load(Ordering::Relaxed).checked_sub(1),
        current_offset: slot[3].load(Ordering::Relaxed),
    }
}

/// Which batch the filler completed, from the container's words before and
/// after the call: the pending one, when it became the current one.
pub fn completed(pending_before: usize, current_after: usize) -> Option<usize> {
    (pending_before != 0 && current_after == pending_before).then_some(pending_before)
}

#[cold]
#[inline(never)]
fn stop_fill(refusal: Refusal, fill: Fill, batch: usize, rec: usize) -> ! {
    stop_with(
        SEAM_CREATE,
        refusal,
        &[
            ("fill", hex(fill.index() as u64)),
            ("batch", hex(batch as u64)),
            ("rec", hex(rec as u64)),
        ],
    )
}

/// Copies the completed batch's array into its buffer, or stops by name.
fn complete(fill: Fill, facts: &FillFacts, batch: usize) {
    // SAFETY: a live engine batch: its record word is at `record_offset`.
    let rec = unsafe { ((batch + facts.record_offset) as *const usize).read_unaligned() };
    let outcome = (|| -> Result<(), Refusal> {
        let owner = device::owner().ok_or(DEVICE_MISSING)?;
        // SAFETY: the batch's record, created by the filled-content entry.
        unsafe { super::native::fill_complete(owner, rec as *const u8) }
    })();
    match outcome {
        Ok(()) => count!(super::FILL_END_UPLOADS),
        Err(refusal) => stop_fill(refusal, fill, batch, rec),
    }
}

fn read_word(at: usize) -> usize {
    // SAFETY: a word of the engine object the filler was called with.
    unsafe { (at as *const usize).read_unaligned() }
}

fn wrap(fill: Fill, a1: usize, a2: usize, a3: usize, a4: usize) -> usize {
    let facts = facts(fill);
    // SAFETY: the row's own call target, called with the registers the
    // engine's call site set up.
    let original: extern "system" fn(usize, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(facts.original) };
    let Some(pending_offset) = facts.pending_offset else {
        let result = original(a1, a2, a3, a4);
        // The engine answers `[batch+0x20] != 0` in `al`.
        if result as u8 != 0 {
            complete(fill, &facts, a1);
        } else {
            count!(super::FILL_END_SKIPPED);
        }
        return result;
    };
    let pending = read_word(a1 + pending_offset);
    let result = original(a1, a2, a3, a4);
    match completed(pending, read_word(a1 + facts.current_offset)) {
        Some(batch) => complete(fill, &facts, batch),
        None => count!(super::FILL_END_SKIPPED),
    }
    result
}

pub extern "system" fn fill_end_create(a1: usize, a2: usize, a3: usize, a4: usize) -> usize {
    wrap(Fill::Create, a1, a2, a3, a4)
}

pub extern "system" fn fill_end_rebuild(a1: usize, a2: usize, a3: usize, a4: usize) -> usize {
    wrap(Fill::Rebuild, a1, a2, a3, a4)
}

pub extern "system" fn fill_end_refill(a1: usize, a2: usize, a3: usize, a4: usize) -> usize {
    wrap(Fill::Refill, a1, a2, a3, a4)
}

/// The hook of a fill.
pub fn hook(fill: Fill) -> usize {
    match fill {
        Fill::Create => fill_end_create as *const () as usize,
        Fill::Rebuild => fill_end_rebuild as *const () as usize,
        Fill::Refill => fill_end_refill as *const () as usize,
    }
}

/// The engine's compact steps with the native create at `entry`.
#[allow(clippy::too_many_arguments)]
fn compact_call(
    obj: *mut u8,
    a2: u32,
    a3: u32,
    a4: u32,
    req: *const u8,
    bind: u32,
    a7: u32,
    entry: Entry,
) -> u8 {
    let args = CompactArgs { a1: a2, a2: a3, a3: a4, req, flags: bind, s6: a7 };
    // SAFETY: the engine's call, same arguments; `obj` is its record.
    u8::from(unsafe { compact_create(&super::hooks::ImageEngine, obj, &args, entry) })
}

#[allow(clippy::too_many_arguments)]
pub extern "system" fn compact_filled(
    obj: *mut u8,
    a2: u32,
    a3: u32,
    a4: u32,
    req: *const u8,
    bind: u32,
    a7: u32,
) -> u8 {
    compact_call(obj, a2, a3, a4, req, bind, a7, Entry::FilledContent)
}

#[allow(clippy::too_many_arguments)]
pub extern "system" fn compact_caller_content(
    obj: *mut u8,
    a2: u32,
    a3: u32,
    a4: u32,
    req: *const u8,
    bind: u32,
    a7: u32,
) -> u8 {
    compact_call(obj, a2, a3, a4, req, bind, a7, Entry::CallerContent)
}

/// The hook of a compact-call row's entry.
pub fn compact_hook(entry: Entry) -> Option<usize> {
    match entry {
        Entry::FilledContent => Some(compact_filled as *const () as usize),
        Entry::CallerContent => Some(compact_caller_content as *const () as usize),
        _ => None,
    }
}
