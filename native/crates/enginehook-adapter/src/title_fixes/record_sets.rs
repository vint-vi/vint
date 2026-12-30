//! Record sets: a set nobody empties stays below what its 16-bit sizes hold
//! (`fix_record_sets`).
//!
//! The title keeps what an animated object is asked to play as a set of small
//! records, newest first, in one block that grows. Capacity and size are 16
//! bits, but the new capacity is worked out in 32: a set that needs 0x10000
//! bytes is stored with a capacity of 0, and what is added next is written
//! before the block. Of every kind but one a new record takes the place of the
//! old one with its name. Kind 0x1a, a clip to play, is left out, so an object
//! that is asked for clips and not updated gathers them. Found by Shiraz
//! (GPL-3.0); checked and written here.
//!
//! The one call that adds a record of that kind first looks at the set. Past
//! [`NEAR`] the oldest of the kind go, by the title's own function that drops
//! a record, and its own that closes the gaps, which it runs at the same
//! point for a full set.

use std::sync::{Once, OnceLock};

use enginehook_contract::refusal::stop;
use enginehook_settings::fixes::Fix;

use super::{NOT_INSTALLED, SEAM, acted, read};

/// Title addresses.
#[derive(Clone, Copy, Debug)]
pub(super) struct At {
    /// `record(set, name, &two words, clip)`: adds one of kind 0x1a.
    pub add: usize,
    /// `void(record)`: gives back what it holds, its kind becomes 0.
    pub drop: usize,
    /// `void(set)`: takes the records of kind 0 out.
    pub close: usize,
}

pub(super) static AT: OnceLock<At> = OnceLock::new();

/// The most bytes a set may have before one more clip, and what it is brought
/// down to. An update puts up to three sets together in one: three of the
/// first are still below 0x10000.
pub(super) const NEAR: usize = 0x5000;
pub(super) const KEEP: usize = 0x2800;

/// In a set: its block, the records, their bytes (at the block's end), the
/// block's bytes.
pub(super) const BLOCK: usize = 0x08;
pub(super) const RECORDS: usize = 0x24;
pub(super) const USED: usize = 0x26;
pub(super) const CAPACITY: usize = 0x28;
/// In a record: its bytes and its kind.
pub(super) const SIZE: usize = 0xE;
pub(super) const KIND: usize = 0xF;
const HEAD: usize = 0x10;
pub(super) const CLIP: u8 = 0x1A;

/// In place of the title's call that adds a clip.
pub(super) extern "system" fn add(set: usize, name: u32, words: usize, clip: usize) -> usize {
    let Some(at) = AT.get() else { stop(SEAM, NOT_INSTALLED) };
    // SAFETY: the set the title is about to add to, on its own thread, and the
    // title's own functions, which it calls on that set there itself.
    unsafe {
        if relieve(at, set) {
            static FIRST: Once = Once::new();
            acted(&FIRST, Fix::RecordSets);
        }
        let add: extern "system" fn(usize, u32, usize, usize) -> usize = std::mem::transmute(at.add);
        add(set, name, words, clip)
    }
}

/// Drops the oldest clips of a set past [`NEAR`]; whether any went.
///
/// # Safety
/// `set` is a set only this thread uses now; the functions of `at` do what
/// their fields say.
pub(super) unsafe fn relieve(at: &At, set: usize) -> bool {
    // SAFETY: by this function's contract.
    let used = usize::from(unsafe { read::<u16>(set + USED) });
    if used < NEAR {
        return false;
    }
    // SAFETY: as above.
    let clips = unsafe { clips(set, used) };
    let mut over = used - KEEP;
    let mut any = false;
    for &(record, size) in clips.iter().rev() {
        if over == 0 {
            break;
        }
        // SAFETY: a record of the set; dropping one moves none.
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize)>(at.drop)(record) };
        over = over.saturating_sub(size);
        any = true;
    }
    if any {
        // SAFETY: the set, whose records are whole.
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize)>(at.close)(set) };
    }
    any
}

/// The clips of a set, newest first, with their bytes; none when its records
/// do not end where the set does.
///
/// # Safety
/// As [`relieve`]; `used` is the set's.
unsafe fn clips(set: usize, used: usize) -> Vec<(usize, usize)> {
    // SAFETY: by this function's contract; every record read starts and ends
    // inside the set's bytes.
    unsafe {
        let (records, capacity) = (read::<u16>(set + RECORDS), usize::from(read::<u16>(set + CAPACITY)));
        if capacity < used {
            return Vec::new();
        }
        let first = read::<usize>(set + BLOCK) + capacity - used;
        let (mut at, mut clips) = (0, Vec::new());
        for _ in 0..records {
            if at + HEAD > used {
                return Vec::new();
            }
            let record = first + at;
            let size = usize::from(read::<u8>(record + SIZE));
            if size < HEAD {
                return Vec::new();
            }
            if read::<u8>(record + KIND) == CLIP {
                clips.push((record, size));
            }
            at += size;
        }
        if at == used { clips } else { Vec::new() }
    }
}
