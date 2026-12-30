//! How often the title reads vertices of streamed geometry with the CPU: the seven calls of its vertex reader.
//! They decide what stays in RAM when the geometry's chunks move to video memory.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use enginehook_telemetry::{count, counters};

use crate::buffer::record::{Record, off};

counters! {
    // Vertex buffers opened by the CPU, one counter for each caller (units:
    // the buffer's bytes).
    pub BATCH = "geometry-reads/triangle-batch";
    pub BATCH_WALK = "geometry-reads/triangle-batch-walk";
    pub ENTITY = "geometry-reads/entity-pass";
    pub ENTITY_WALK = "geometry-reads/entity-pass-walk";
    pub OTHER_WALK = "geometry-reads/other-walk";
    pub BONES = "geometry-reads/bone-scan";
    pub BOUNDS = "geometry-reads/bounds";
    // Of all, the buffers not opened in the last `RECENT_MS` (units: bytes):
    // what a reader would have to fetch.
    pub FRESH = "geometry-reads/fresh";
}

/// A buffer opened again within this time would still be at hand.
const RECENT_MS: u64 = 10_000;

/// The title's vertex reader, by `install`.
pub(super) static OPEN: AtomicUsize = AtomicUsize::new(0);

/// When a buffer was opened last (ms since the first open, plus 1), by its content's address.
static SEEN: [AtomicU64; 8192] = [const { AtomicU64::new(0) }; 8192];

/// The seven calls: name, address and hook.
pub(super) const CALLS: [(&str, usize, extern "system" fn(usize, *const u8) -> usize); 7] = [
    ("read_batch", 0xF8_3443, open::<0>),
    ("read_batch_walk", 0xF8_4014, open::<1>),
    ("read_entity", 0x142_0A45, open::<2>),
    ("read_entity_walk", 0x142_12E4, open::<3>),
    ("read_other_walk", 0x336_47F4, open::<4>),
    ("read_bones", 0xE4_6901, open::<5>),
    ("read_bounds", 0x552_3A9F, open::<6>),
];

extern "system" fn open<const CALL: usize>(reader: usize, buffer: *const u8) -> usize {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    if !buffer.is_null() {
        // SAFETY: the engine buffer record the title's reader is about to read, through `+0x20`.
        let (record, content) = unsafe { (Record::read(buffer), buffer.add(off::BACKING).cast::<u64>().read_unaligned()) };
        let bytes = u64::from(record.elem_size) * u64::from(record.count());
        let calls = [&BATCH, &BATCH_WALK, &ENTITY, &ENTITY_WALK, &OTHER_WALK, &BONES, &BOUNDS];
        calls[CALL].add(bytes);
        let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
        if fresh(&SEEN, content, now) {
            count!(FRESH, bytes);
        }
    }
    // SAFETY: the verified function every one of the seven sites called.
    let original = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, *const u8) -> usize>(OPEN.load(Relaxed)) };
    original(reader, buffer)
}

/// Whether `content` was not opened in the `RECENT_MS` before `now`. Two
/// contents on one place share its time: the answer is a lower bound.
pub(super) fn fresh(seen: &[AtomicU64], content: u64, now: u64) -> bool {
    let at = (content >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32;
    let before = seen[at as usize % seen.len()].swap(now + 1, Relaxed);
    before == 0 || now + 1 - before.min(now + 1) > RECENT_MS
}
