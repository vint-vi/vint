// VINT, 2026-12-30. Support the shared pacing clocks in the native renderer.
//! What is known of one present, by the title's own frame number: when the
//! frame read its input, how long the cap held it, how long the `Present` call
//! took and, while a frame log runs, what DXGI says was shown.
//!
//! Written by the thread that knows each fact and taken once a frame by
//! [`super::late::presented`], which keeps it with the frame's other marks for
//! the frame log. Smooth+ also reads the matching simulation start before
//! the log consumes it. A frame costs a few clock reads and
//! relaxed stores; DXGI is asked only while a recording runs ([`watch`]).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS, IDXGISwapChain3};

/// Frames between a frame's input and its present, at most: the title's own
/// ring of them.
const FRAMES: usize = 16;
/// No frame: the title's own mark for it.
const NONE: u64 = u64::MAX;

/// The start of one frame.
struct Begun {
    id: AtomicU64,
    input_us: AtomicU64,
    held_us: AtomicU64,
}

/// The facts on their way from the threads that know them to the present.
struct Record {
    begun: [Begun; FRAMES],
    /// The cap's holds since the last frame that read its input.
    held_us: AtomicU64,
    /// The frame `PresentX` is called for.
    presenting: AtomicU64,
    /// The last `Present` call; 0: not made yet.
    call_us: AtomicU64,
    shown: AtomicU64,
}

/// One present, as far as it is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Known {
    /// From the input the frame read to its present; 0: not known (a frame the
    /// render thread made alone).
    pub input_to_present_us: u32,
    /// The frame cap's hold before the frame, or Anti-Lag 2's delay.
    pub held_us: u32,
    /// The `Present` call; 0: not made yet when the frame was noted.
    pub call_us: u32,
    pub shown: Option<Shown>,
}

/// What DXGI answered right after a present.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    /// The number of this present, in the low 24 bits.
    pub present: u32,
    /// The number of the last present that was shown, in the low 24 bits.
    pub shown: u32,
    /// The refresh of the monitor it was shown in.
    pub refresh: u32,
}

const LOW24: u64 = 0xFF_FFFF;
const KNOWN: u64 = 1 << 63;

impl Shown {
    /// In one word: the refresh, the shown number, and how far the present is
    /// ahead of it (at most 127; 0 as a whole word is no answer).
    pub(super) fn word(self) -> u64 {
        let ahead = u64::from(self.present.wrapping_sub(self.shown)) & LOW24;
        u64::from(self.refresh) | (u64::from(self.shown) & LOW24) << 32 | ahead.min(127) << 56 | KNOWN
    }

    pub(super) fn of_word(word: u64) -> Option<Shown> {
        let shown = (word >> 32 & LOW24) as u32;
        let present = (shown + (word >> 56 & 127) as u32) & LOW24 as u32;
        (word & KNOWN != 0).then_some(Shown { present, shown, refresh: word as u32 })
    }
}

impl Known {
    const HALF_MOST: u64 = 0xF_FFFF;

    /// The three times in one word, 20 bits each (a second at most).
    pub(super) fn word(&self) -> u64 {
        let part = |us: u32| u64::from(us).min(Self::HALF_MOST);
        part(self.input_to_present_us) | part(self.held_us) << 20 | part(self.call_us) << 40
    }

    pub(super) fn of_words(times: u64, shown: u64) -> Known {
        let part = |shift: u32| (times >> shift & Self::HALF_MOST) as u32;
        Known { input_to_present_us: part(0), held_us: part(20), call_us: part(40), shown: Shown::of_word(shown) }
    }
}

impl Record {
    const fn new() -> Record {
        Record {
            begun: [const { Begun { id: AtomicU64::new(NONE), input_us: AtomicU64::new(0), held_us: AtomicU64::new(0) } }; FRAMES],
            held_us: AtomicU64::new(0),
            presenting: AtomicU64::new(NONE),
            call_us: AtomicU64::new(0),
            shown: AtomicU64::new(0),
        }
    }

    fn input(&self, id: u64, now_us: u64) {
        if id == NONE {
            return;
        }
        let at = &self.begun[id as usize % FRAMES];
        // Invalidate the old tag before reusing a slot. A reader seeing a
        // newer input time must not accept it for the previous frame.
        at.id.store(NONE, Ordering::Release);
        at.input_us.store(now_us, Ordering::Release);
        at.held_us.store(self.held_us.swap(0, Ordering::Relaxed), Ordering::Relaxed);
        at.id.store(id, Ordering::Release);
    }

    fn started_us(&self) -> Option<u64> {
        let id = self.presenting.load(Ordering::Relaxed);
        let at = &self.begun[id as usize % FRAMES];
        if id == NONE || at.id.load(Ordering::Acquire) != id {
            return None;
        }
        let us = at.input_us.load(Ordering::Acquire);
        (at.id.load(Ordering::Acquire) == id).then_some(us)
    }

    fn take(&self, now_us: u64) -> Known {
        let id = self.presenting.swap(NONE, Ordering::Relaxed);
        let at = &self.begun[id as usize % FRAMES];
        let known = id != NONE && at.id.load(Ordering::Acquire) == id;
        let of = |us: u64| if known { us.min(u64::from(u32::MAX)) as u32 } else { 0 };
        Known {
            input_to_present_us: of(now_us.saturating_sub(at.input_us.load(Ordering::Relaxed)).max(1)),
            held_us: of(at.held_us.load(Ordering::Relaxed)),
            call_us: self.call_us.load(Ordering::Relaxed).min(u64::from(u32::MAX)) as u32,
            shown: Shown::of_word(self.shown.load(Ordering::Relaxed)),
        }
    }
}

static RECORD: Record = Record::new();
static WATCHED: AtomicBool = AtomicBool::new(false);

static START: OnceLock<Instant> = OnceLock::new();

/// Non-consuming lookup by the title's own frame ID. Render-only frames
/// have no simulation mark and cannot drive Smooth+.
pub(super) fn started() -> Option<Instant> {
    let us = RECORD.started_us()?;
    START.get()?.checked_add(std::time::Duration::from_micros(us))
}

fn now_us() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// The title's frame `id` reads its input now.
pub fn input(id: u64) {
    RECORD.input(id, now_us());
}

/// The title calls `PresentX` for frame `id` next, on this thread.
pub fn presenting(id: u64) {
    RECORD.presenting.store(id, Ordering::Relaxed);
}

/// The cap held a frame for this long.
pub(crate) fn held(us: u64) {
    RECORD.held_us.fetch_add(us, Ordering::Relaxed);
}

/// The lane hands a `Present` to the queue's order: what the one before left
/// behind is not this one's.
pub(super) fn handed() {
    RECORD.call_us.store(0, Ordering::Relaxed);
    RECORD.shown.store(0, Ordering::Relaxed);
}

/// The `Present` call on `chain` came back, `us` long.
pub(super) fn made(chain: &IDXGISwapChain3, us: u64) {
    RECORD.call_us.store(us.max(1), Ordering::Relaxed);
    if !WATCHED.load(Ordering::Relaxed) {
        return;
    }
    let mut shown = DXGI_FRAME_STATISTICS::default();
    // SAFETY: a live chain and a live out value.
    let answers = unsafe { chain.GetFrameStatistics(&mut shown).and_then(|()| chain.GetLastPresentCount()) };
    // Refused (a mode change, a chain nothing was shown of): no answer.
    if let Ok(present) = answers {
        let answer = Shown { present, shown: shown.PresentCount, refresh: shown.PresentRefreshCount };
        RECORD.shown.store(answer.word(), Ordering::Relaxed);
    }
}

/// What is known of the present just made.
pub(super) fn take() -> Known {
    RECORD.take(now_us())
}

/// A recording begins or ends: DXGI is asked meanwhile.
pub(super) fn watch(on: bool) {
    WATCHED.store(on, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_plus_peeks_only_the_exact_input_and_preserves_the_frame_log() {
        let record = Record::new();
        assert_eq!(record.started_us(), None);
        record.input(7, 100);
        record.input(8, 150);
        record.presenting.store(7, Ordering::Relaxed);
        assert_eq!(record.started_us(), Some(100));
        assert_eq!(record.take(500).input_to_present_us, 400);
        assert_eq!(record.started_us(), None);
        record.presenting.store(8, Ordering::Relaxed);
        record.input(8 + FRAMES as u64, 600);
        assert_eq!(record.started_us(), None);
    }

    #[test]
    fn a_present_is_told_with_the_input_of_its_own_frame() {
        let record = Record::new();
        assert_eq!(record.take(5), Known::default(), "nothing known yet");
        record.held_us.store(4_000, Ordering::Relaxed);
        record.input(100, 10_000);
        record.input(101, 26_000);
        // The present is of the frame before the one that just began.
        record.presenting.store(100, Ordering::Relaxed);
        record.call_us.store(300, Ordering::Relaxed);
        assert_eq!(
            record.take(31_000),
            Known { input_to_present_us: 21_000, held_us: 4_000, call_us: 300, shown: None }
        );
        assert_eq!(record.take(32_000).input_to_present_us, 0, "a present the title did not name");
        record.presenting.store(101, Ordering::Relaxed);
        assert_eq!((record.take(40_000).input_to_present_us, record.take(41_000).held_us), (14_000, 0));
    }

    #[test]
    fn a_frame_without_input_and_an_old_one_are_not_known() {
        let record = Record::new();
        record.input(7, 1_000);
        // The render thread's own frame with the number after it.
        record.presenting.store(8, Ordering::Relaxed);
        assert_eq!(record.take(9_000).input_to_present_us, 0);
        // The place was taken by a frame sixteen later.
        record.input(23, 5_000);
        record.presenting.store(7, Ordering::Relaxed);
        assert_eq!(record.take(9_000).input_to_present_us, 0);
        record.input(NONE, 6_000);
        record.presenting.store(NONE, Ordering::Relaxed);
        assert_eq!(record.take(9_000).input_to_present_us, 0);
    }

    #[test]
    fn the_words_give_back_what_they_were_made_of() {
        let shown = Shown { present: 0x12_3456, shown: 0x12_3454, refresh: u32::MAX };
        let known = Known { input_to_present_us: 21_000, held_us: 8_333, call_us: 412, shown: Some(shown) };
        assert_eq!(Known::of_words(known.word(), shown.word()), known);
        assert_eq!(Known::of_words(0, 0), Known::default());
        let long = Known { input_to_present_us: 5_000_000, ..Known::default() };
        assert_eq!(Known::of_words(long.word(), 0).input_to_present_us, 0xF_FFFF, "a second at most");
        // The counts are 32 bits and go round in the 24 kept.
        let round = Shown { present: 0x0500_0001, shown: 0x04FF_FFFF, refresh: 9 };
        assert_eq!(Shown::of_word(round.word()), Some(Shown { present: 1, shown: 0xFF_FFFF, refresh: 9 }));
    }
}
