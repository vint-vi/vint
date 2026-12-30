//! Which bytes of the R3..R5 arena the card can read, in a measuring build:
//! the views of two frames in a row, once in a while (`arena-census.tsv`).
//!
//! The reader (`enginehook-adapter`, `descriptors/arena_census.rs`) asks for a
//! sample ([`request`]); the next two presents ([`frame_end`]) open and close
//! its two frames. While one is open, every constant view, data list and node
//! UAV over the arena is noted: kind, offset and size, one word. Nothing is
//! read or hashed here, and no path reads a note to decide anything.
//!
//! # Cost
//! Outside a sampled frame a view costs one relaxed load and a branch not
//! taken. Inside one it costs a shared add and a store. Without telemetry
//! [`note`] is empty.

use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};

use super::arena;

/// Notes one frame can hold; those past it are only counted.
pub const CAPACITY: usize = 1 << 16;
/// The frames of a sample.
pub const FRAMES: usize = 2;

/// What a view is to the shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Constants = 1,
    List = 2,
    Output = 3,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Constants, Kind::List, Kind::Output];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Constants => "constants",
            Kind::List => "list",
            Kind::Output => "output",
        }
    }
}

/// One view: `[offset, offset + bytes)` from the R3 base.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Note {
    pub kind: Kind,
    pub offset: u32,
    pub bytes: u32,
}

/// Offsets and sizes stay under 2^28 (the engine's own limit for the arena).
const FIELD: u64 = (1 << 28) - 1;

impl Note {
    /// The note as a word that is never 0; `None` past the fields.
    pub fn pack(kind: Kind, offset: u64, bytes: u64) -> Option<u64> {
        (offset <= FIELD && bytes <= FIELD).then_some((kind as u64) << 56 | offset << 28 | bytes)
    }

    pub fn unpack(word: u64) -> Option<Self> {
        let kind = *Kind::ALL.get((word >> 56).checked_sub(1)? as usize)?;
        Some(Self { kind, offset: (word >> 28 & FIELD) as u32, bytes: (word & FIELD) as u32 })
    }
}

const IDLE: u8 = 0;
const FIRST: u8 = 1;
const SECOND: u8 = 2;
const ASKED: u8 = 3;
const DONE: u8 = 4;

/// The step of the sample. Only `FIRST` and `SECOND` make [`note`] write.
static STEP: AtomicU8 = AtomicU8::new(IDLE);

struct Frame {
    used: AtomicUsize,
    words: [AtomicU64; CAPACITY],
}

static NOTES: [Frame; FRAMES] =
    [const { Frame { used: AtomicUsize::new(0), words: [const { AtomicU64::new(0) }; CAPACITY] } }; FRAMES];

/// The open frame's index.
#[inline(always)]
fn open(step: u8) -> Option<usize> {
    matches!(step, FIRST | SECOND).then(|| usize::from(step - FIRST))
}

/// A view of `bytes` at `offset` from the R3 base.
#[inline(always)]
pub(super) fn note(kind: Kind, offset: u64, bytes: u64) {
    if enginehook_telemetry::enabled()
        && let Some(frame) = open(STEP.load(Ordering::Relaxed))
    {
        write(frame, kind, offset, bytes);
    }
}

/// [`note`] for a constant view, which the engine names by GPU address.
#[inline(always)]
pub(super) fn note_constants(location: u64, bytes: u64) {
    if enginehook_telemetry::enabled()
        && let Some(frame) = open(STEP.load(Ordering::Relaxed))
        && let Some(base) = arena::gpu_va()
        && location >= base
    {
        write(frame, Kind::Constants, location - base, bytes);
    }
}

#[cold]
#[inline(never)]
fn write(frame: usize, kind: Kind, offset: u64, bytes: u64) {
    let Some(word) = Note::pack(kind, offset, bytes) else { return };
    let frame = &NOTES[frame];
    let index = frame.used.fetch_add(1, Ordering::Relaxed);
    if let Some(slot) = frame.words.get(index) {
        slot.store(word, Ordering::Release);
    }
}

/// Asks for a sample. `false` while one is under way or not yet [`release`]d.
pub fn request() -> bool {
    STEP.compare_exchange(IDLE, ASKED, Ordering::AcqRel, Ordering::Relaxed).is_ok()
}

/// A presented frame ended (the present path, once a frame).
#[inline]
pub fn frame_end() {
    if !enginehook_telemetry::enabled() {
        return;
    }
    let next = match STEP.load(Ordering::Relaxed) {
        ASKED => FIRST,
        FIRST => SECOND,
        SECOND => DONE,
        _ => return,
    };
    STEP.store(next, Ordering::Release);
}

/// How many frames of the sample are closed.
pub fn closed() -> usize {
    match STEP.load(Ordering::Acquire) {
        SECOND => 1,
        DONE => 2,
        _ => 0,
    }
}

/// The notes of a closed frame and how many did not fit or were not finished.
pub fn notes(frame: usize) -> (Vec<Note>, usize) {
    let used = NOTES[frame].used.load(Ordering::Acquire);
    let kept = used.min(CAPACITY);
    let notes: Vec<Note> =
        NOTES[frame].words[..kept].iter().filter_map(|word| Note::unpack(word.load(Ordering::Acquire))).collect();
    let lost = used - notes.len();
    (notes, lost)
}

/// Ends a finished sample: its notes are emptied and the next may be asked for.
pub fn release() {
    if STEP.load(Ordering::Acquire) != DONE {
        return;
    }
    for frame in &NOTES {
        let kept = frame.used.load(Ordering::Acquire).min(CAPACITY);
        frame.words[..kept].iter().for_each(|word| word.store(0, Ordering::Relaxed));
        frame.used.store(0, Ordering::Release);
    }
    STEP.store(IDLE, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_survives_its_word_and_a_wide_one_is_refused() {
        for kind in Kind::ALL {
            let word = Note::pack(kind, 0xF5F_FF00, 0x10_0000).unwrap();
            assert_eq!(Note::unpack(word), Some(Note { kind, offset: 0xF5F_FF00, bytes: 0x10_0000 }));
        }
        assert_eq!(Note::pack(Kind::List, 1 << 28, 16), None);
        assert_eq!(Note::pack(Kind::List, 0, 1 << 28), None);
        assert_eq!(Note::unpack(0), None);
    }

    #[test]
    #[cfg(feature = "telemetry")]
    fn a_sample_is_the_two_frames_after_the_request() {
        note(Kind::List, 0, 16);
        assert!(request());
        assert!(!request());
        note(Kind::List, 16, 16);
        frame_end();
        note(Kind::List, 32, 16);
        assert_eq!(closed(), 0);
        frame_end();
        note(Kind::Output, 48, 64);
        note(Kind::List, 64, 16);
        assert_eq!(closed(), 1);
        frame_end();
        note(Kind::List, 80, 16);
        assert_eq!(closed(), 2);
        assert_eq!(notes(0), (vec![Note { kind: Kind::List, offset: 32, bytes: 16 }], 0));
        assert_eq!(notes(1).0.len(), 2);
        frame_end();
        release();
        assert_eq!((notes(0).0.len(), notes(1).0.len()), (0, 0));
        assert!(request());
    }
}
