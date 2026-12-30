//! The people's texture sets: five textures for each part, asked at a lower
//! resolution when their bytes do not fit the room the title gives them. Each
//! new answer for a part goes to the reload trace.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use enginehook_telemetry::reload::{self, Event, Op};

/// The title's functions and the addresses of its two words, by `install`.
pub(super) static ROOM: AtomicUsize = AtomicUsize::new(0);
pub(super) static BYTES: AtomicUsize = AtomicUsize::new(0);
pub(super) static USED: AtomicUsize = AtomicUsize::new(0);
pub(super) static BUDGET: AtomicUsize = AtomicUsize::new(0);
/// The people's place in the title's two tables of nine categories.
pub(super) const CATEGORY: usize = 7;

/// The last answer written for a part, by its address: many asks repeat one.
static SEEN: [AtomicU32; 4096] = [const { AtomicU32::new(0) }; 4096];

thread_local! {
    /// The room the title read last on this thread; it compares the sets after.
    static LAST_ROOM: Cell<u64> = const { Cell::new(0) };
}

/// The bytes a new set may take.
pub(super) extern "system" fn room() -> u64 {
    // SAFETY: the verified function, set before the hook could run.
    let room = unsafe { std::mem::transmute::<usize, extern "system" fn() -> u64>(ROOM.load(Relaxed)) }();
    LAST_ROOM.set(room);
    room
}

/// The set's bytes at that resolution. The title takes the set when the room
/// is larger.
pub(super) extern "system" fn bytes(part: usize, resolution: u32) -> u32 {
    // SAFETY: as above.
    let original = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u32) -> u32>(BYTES.load(Relaxed)) };
    let bytes = original(part, resolution);
    if reload::on() {
        let room = LAST_ROOM.get();
        let fits = room > u64::from(bytes);
        if new_answer(&SEEN, part, resolution, fits) {
            // The set's own resolution is the smaller of the two: all of it.
            let whole = original(part, 0xFFFF);
            reload::record(Event {
                extra: u8::from(fits),
                who: part as u64,
                what: room,
                a: u64::from(bytes),
                b: u64::from(whole),
                d: u64::from(resolution),
                ..Event::new(Op::Set)
            });
        }
    }
    bytes
}

/// Whether the part's answer differs from the last one kept at its place.
pub(super) fn new_answer(seen: &[AtomicU32], part: usize, resolution: u32, fits: bool) -> bool {
    let mixed = (part as u64 >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    // 15 bits of the part beside the answer; a place starts at 0, which no answer is.
    let answer = (mixed >> 49) as u32 & 0x7FFF | (resolution & 0x7FFF) << 15 | u32::from(fits) << 30 | 1 << 31;
    seen[(mixed >> 32) as usize % seen.len()].swap(answer, Relaxed) != answer
}

/// The title's budget for these textures and what they use, in bytes.
pub fn budget() -> [u64; 2] {
    [&BUDGET, &USED].map(|at| match at.load(Relaxed) {
        0 => 0,
        // SAFETY: the title's aligned 64-bit words (verified rows), read only.
        at => unsafe { (at as *const u64).read_volatile() },
    })
}
