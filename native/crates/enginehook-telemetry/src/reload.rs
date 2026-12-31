//! VINT, 2026-12-30. The measuring build's record of content that leaves the card or the RAM and
//! comes back (`reload-trace.bin`): every drop, every request, every load and
//! when it was ready, with the frames beside them. One run then answers, offline,
//! what keeping dropped content for a while would
//! hold and save, for any keep time and limit. Nothing reads it in the process.
//!
//! # Cost
//! [`record`] takes a place in a fixed ring (one locked add), stores six words
//! and reads the TSC: no lock, no allocation, no call to the system. A thread of
//! ours empties the ring every [`DRAIN`], so a process that dies loses at most
//! that; every [`SYNC`] it also asks the disk to keep the bytes, so a PC that
//! freezes loses a few seconds. A full ring drops records and counts them (the
//! [`Op::Room`] record carries the count), it never waits.
//!
//! # File
//! [`HEADER`] bytes ([`header`]), then [`BYTES`] bytes a record, little endian,
//! in the order the places were taken. Times are TSC ticks; the header holds
//! the ticks of one second.

use std::sync::atomic::{AtomicU64, Ordering};

/// The file's first bytes: its name and version.
pub const MAGIC: [u8; 8] = *b"EHRELOD1";
pub const HEADER: usize = 24;
/// 64-bit words and bytes of one record.
pub const WORDS: usize = 6;
pub const BYTES: usize = WORDS * 8;
/// Records the ring holds, and the room kept for the threads between the check
/// and the take. Allow for bursts of original requests, issued reads and
/// decode completions. Only a measuring build instantiates this ring.
const RING: usize = 1 << 17;
const SLACK: u64 = 1024;
/// Between two reads of the ring, and between two requests to the disk.
pub const DRAIN: std::time::Duration = std::time::Duration::from_millis(100);
pub const SYNC: std::time::Duration = std::time::Duration::from_secs(3);

/// What happened. `who`, `what`, `a`, `b`, `d` and `extra` of [`Event`] are named
/// for each; a word not named is 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Op {
    /// The title asked a streamed texture for more levels and we issued it: slot,
    /// texture, its bytes on the card, loads issued, CPU ticks spent, `extra` 1
    /// when a new texture was made.
    Asked = 1,
    /// One read enqueued for the card: place loaded into, content, bytes on
    /// disk, bytes unpacked, proof value. Follows no order with `Asked`.
    Load = 2,
    /// The same read proven on the card: 0, content, bytes on disk, bytes
    /// unpacked, ticks when it was enqueued.
    Loaded = 3,
    /// The title's view of the slot names the new state: slot.
    Ready = 4,
    /// The title emptied the slot (state 0): slot, texture, its bytes.
    Dropped = 5,
    /// The title took levels from the slot: slot, new texture, bytes before,
    /// bytes after, the old texture.
    Shrunk = 6,
    /// A texture was released: 0, texture. Without a drop before it, it left
    /// with its file.
    Released = 7,
    /// A streamed chunk was made: 0, address, bytes, `extra` 1 on the card and 2
    /// for a large chunk of objects, the store's address in the title's image.
    ChunkMade = 8,
    /// A streamed chunk was given back: 0, address, bytes, `extra` as above.
    ChunkGone = 9,
    /// A read into RAM is about to be issued: destination address, content,
    /// bytes on disk, bytes unpacked, `extra` 0 when nothing is to unpack.
    Read = 10,
    /// The piece is unpacked: destination address, decode pool queue ticks,
    /// 0, bytes, CPU ticks spent. Neither interval includes the file read.
    Unpacked = 11,
    /// A frame was presented: number, 0, 0, 0, ticks since the one before.
    Frame = 12,
    /// The card's memory and the room the title is told: records lost so far,
    /// the title's limit MiB << 32 | used MiB, budget MiB, used MiB, the
    /// people's texture budget KiB << 32 | used KiB.
    Room = 13,
    /// The title weighed a person's texture set against the room it gives them:
    /// part, that room, the set's bytes at the resolution asked, its bytes at
    /// full size, that resolution, `extra` 1 when it fits. Written when the
    /// part's answer changes.
    Set = 14,
    /// The original archive request, independent of how Full serves it:
    /// archive identity, offset, packed and unpacked sizes, CPU destination
    /// (joins Read and Unpacked) or 0. `from` 1 processor piece, 2 geometry,
    /// 3 texture, 4 other CPU. `to` 1 for a VRAM hit, which needs no decode.
    /// `extra` is the original Codec::code(), including the BC format.
    /// Full's GPU loads report their proof latency in Loaded, not a measured
    /// decode time. Stored units can split or combine these requests.
    Demand = 15,
    /// Flight phase boundary: records lost so far, 0, 0, 0, elapsed
    /// microseconds on the flight clock. `extra` is the FlightMark.
    Flight = 16,
    /// VINT, 2026-12-30. Status pointer, enqueue ticks, submitting and
    /// polling thread ids, first unfinished poll ticks (zero if never seen).
    Poll = 17,
    /// Same status pointer/enqueue ticks, packed/raw bytes, CPU destination.
    /// The event's clock is when the worker began the submitted batch.
    BatchRead = 18,
    /// Duration of a title read wrapper, including any internal waits.
    /// Extra 1 device or 2 page list, original offset, bytes, elapsed ticks.
    ReadScope = 20,
    /// Main-thread TaskGraph blocking wait. Pool 0 and 1 snapshots in who
    /// and what (queued << 32 | workers << 24 | busy << 16 | asleep << 8 |
    /// idle and asleep, zero if unknown), wait result, probe ticks, wait
    /// ticks. VINT, 2026-12-31. The optional join-wake trial records its
    /// switch in extra and signals sent per pool in from and to.
    Join = 19,
}

/// One record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub op: Op,
    /// The state left and the state reached of a slot; 0 elsewhere.
    pub from: u8,
    pub to: u8,
    pub extra: u8,
    pub who: u64,
    pub what: u64,
    pub a: u64,
    pub b: u64,
    pub d: u64,
}

impl Event {
    pub const fn new(op: Op) -> Self {
        Self { op, from: 0, to: 0, extra: 0, who: 0, what: 0, a: 0, b: 0, d: 0 }
    }

    /// The words of the record at `ticks`. The first is never 0. `a` and `b`
    /// past 32 bits are written as the largest value.
    pub fn encode(&self, ticks: u64) -> [u64; WORDS] {
        let small = |v: u64| v.min(u64::from(u32::MAX));
        let head = self.op as u64 | u64::from(self.from) << 8 | u64::from(self.to) << 16 | u64::from(self.extra) << 24;
        [head, ticks, self.who, self.what, small(self.a) | small(self.b) << 32, self.d]
    }
}

/// The name of a stored range: its file and offset (offsets stay under 2^48).
pub const fn content(file: u64, offset: u64) -> u64 {
    file << 48 | offset & ((1 << 48) - 1)
}

struct Ring<const N: usize> {
    taken: AtomicU64,
    read: AtomicU64,
    lost: AtomicU64,
    slots: [[AtomicU64; WORDS]; N],
}

impl<const N: usize> Ring<N> {
    const fn new() -> Self {
        Self {
            taken: AtomicU64::new(0),
            read: AtomicU64::new(0),
            lost: AtomicU64::new(0),
            slots: [const { [const { AtomicU64::new(0) }; WORDS] }; N],
        }
    }

    /// `slack`: records other threads may take between the check and the add.
    fn put(&self, words: [u64; WORDS], slack: u64) {
        let held = self.taken.load(Ordering::Relaxed).saturating_sub(self.read.load(Ordering::Acquire));
        if held + slack >= N as u64 {
            self.lost.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let slot = &self.slots[self.taken.fetch_add(1, Ordering::Relaxed) as usize % N];
        for (to, from) in slot.iter().zip(words).skip(1) {
            to.store(from, Ordering::Relaxed);
        }
        slot[0].store(words[0], Ordering::Release);
    }

    /// Moves the finished records to `out`, in order; stops at one still being
    /// written. One reader.
    fn drain(&self, out: &mut Vec<u8>) {
        let mut at = self.read.load(Ordering::Relaxed);
        let end = self.taken.load(Ordering::Acquire);
        while at < end {
            let slot = &self.slots[at as usize % N];
            let head = slot[0].load(Ordering::Acquire);
            if head == 0 {
                break;
            }
            out.extend_from_slice(&head.to_le_bytes());
            for word in &slot[1..] {
                out.extend_from_slice(&word.load(Ordering::Relaxed).to_le_bytes());
            }
            slot[0].store(0, Ordering::Relaxed);
            at += 1;
            self.read.store(at, Ordering::Release);
        }
    }
}

#[cfg(feature = "enabled")]
pub use on::{flush, frame, mark, on, record, start};

/// Boundaries in the title's own flight loop, on the load trace clock.
#[cfg(feature = "enabled")]
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum FlightMark {
    WarmStart = 1,
    WarmEnd = 2,
    MeasuredStart = 3,
    MeasuredEnd = 4,
}

#[cfg(feature = "enabled")]
impl FlightMark {
    fn event(self, now: std::time::Duration, lost: u64) -> Event {
        Event { extra: self as u8, who: lost, d: now.as_micros() as u64, ..Event::new(Op::Flight) }
    }
}

/// Records nothing without telemetry.
#[cfg(not(feature = "enabled"))]
#[inline(always)]
pub fn record(_event: Event) {}

/// Never on without telemetry.
#[cfg(not(feature = "enabled"))]
#[inline(always)]
pub const fn on() -> bool {
    false
}

#[cfg(feature = "enabled")]
mod on {
    use std::io::Write as _;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Instant;

    use super::{BYTES, DRAIN, Event, HEADER, MAGIC, Op, RING, Ring, SLACK, SYNC};
    use crate::clock;

    static RECORDS: Ring<RING> = Ring::new();
    static ON: AtomicBool = AtomicBool::new(false);
    static WRITTEN: AtomicU64 = AtomicU64::new(0);

    pub fn mark(boundary: super::FlightMark, now: std::time::Duration) {
        record(boundary.event(now, RECORDS.lost.load(Ordering::Relaxed)));
    }

    /// Only after the benchmark. The host may exit without running destructors.
    /// Wait for the writer to copy the last marker, bounded even on a bad disk.
    pub fn flush() -> bool {
        let target = RECORDS.taken.load(Ordering::Acquire);
        let start = Instant::now();
        while WRITTEN.load(Ordering::Acquire) < target {
            if !on() || start.elapsed() >= std::time::Duration::from_secs(1) {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        on()
    }

    /// Whether a file is open: a caller that has to look something up for its
    /// record asks first.
    #[inline(always)]
    pub fn on() -> bool {
        ON.load(Ordering::Relaxed)
    }

    /// Records one event at this moment.
    #[inline]
    pub fn record(event: Event) {
        if on() {
            RECORDS.put(event.encode(clock::ticks()), SLACK);
        }
    }

    /// The presented frame's record (`crate::frame_end`).
    #[inline]
    pub fn frame(number: u64, wall: Option<u64>) {
        record(Event { who: number, d: wall.unwrap_or(0), ..Event::new(Op::Frame) });
    }

    /// The file's first [`HEADER`] bytes.
    pub(super) fn header(ticks_a_second: u64) -> [u8; HEADER] {
        let mut out = [0; HEADER];
        out[..8].copy_from_slice(&MAGIC);
        out[8..16].copy_from_slice(&ticks_a_second.to_le_bytes());
        out[16..24].copy_from_slice(&(BYTES as u64).to_le_bytes());
        out
    }

    /// Starts the trace into `path`. `room` answers, in bytes, the card's
    /// budget and use, the limit and use the title is told, and those of the
    /// people's textures; `None` before the device exists.
    pub fn start(path: &Path, room: impl Fn() -> Option<[u64; 6]> + Send + 'static) -> std::io::Result<()> {
        let from = (Instant::now(), clock::ticks());
        let mut file = std::fs::File::create(path)?;
        // Capture the first requests too, while the writer calibrates its clock.
        ON.store(true, Ordering::Release);
        std::thread::Builder::new().name("reload-trace".into()).spawn(move || {
            std::thread::sleep(DRAIN);
            let rate = clock::rate(from, (Instant::now(), clock::ticks()));
            if file.write_all(&header((rate * 1e9) as u64)).is_err() {
                ON.store(false, Ordering::Release);
                return;
            }
            let (mut out, mut synced) = (Vec::with_capacity(4096 * BYTES), Instant::now());
            loop {
                if let Some([budget, used, limit, told, people, worn]) = room() {
                    record(Event {
                        who: RECORDS.lost.load(Ordering::Relaxed),
                        what: (limit >> 20) << 32 | told >> 20,
                        a: budget >> 20,
                        b: used >> 20,
                        d: (people >> 10) << 32 | worn >> 10,
                        ..Event::new(Op::Room)
                    });
                }
                out.clear();
                RECORDS.drain(&mut out);
                if file.write_all(&out).is_err() {
                    // A full disk ends the trace, never the run.
                    ON.store(false, Ordering::Release);
                    return;
                }
                WRITTEN.store(RECORDS.read.load(Ordering::Relaxed), Ordering::Release);
                if synced.elapsed() >= SYNC {
                    let _ = file.sync_data();
                    synced = Instant::now();
                }
                std::thread::sleep(DRAIN);
            }
        }).inspect_err(|_| ON.store(false, Ordering::Release))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(out: &[u8]) -> Vec<u64> {
        out.chunks_exact(8).map(|w| u64::from_le_bytes(w.try_into().unwrap())).collect()
    }

    #[test]
    #[cfg(feature = "enabled")]
    fn the_flight_bounds_include_the_clock_and_any_missing_records() {
        use FlightMark::*;
        let ring = Ring::<8>::new();
        for (at, mark) in [WarmStart, WarmEnd, MeasuredStart, MeasuredEnd].into_iter().enumerate() {
            let now = std::time::Duration::from_micros(100 + at as u64);
            ring.put(mark.event(now, 7).encode(900 + at as u64), 1);
        }
        let mut out = Vec::new();
        ring.drain(&mut out);
        assert_eq!(out.len(), 4 * BYTES);
        for (at, event) in words(&out).chunks_exact(WORDS).enumerate() {
            let i = at as u64;
            assert_eq!(event, [16 | ((i + 1) << 24), 900 + i, 7, 0, 0, 100 + i]);
        }
    }

    #[test]
    fn a_record_keeps_its_fields() {
        let event = Event { op: Op::Shrunk, from: 4, to: 1, extra: 1, who: 7, what: 8, a: 9, b: 1 << 40, d: 10 };
        assert_eq!(event.encode(5), [0x0101_0406, 5, 7, 8, 0xFFFF_FFFF_0000_0009, 10]);
        assert_eq!(content(3, 0x1234), 0x0003_0000_0000_1234);
    }

    #[test]
    fn the_ring_answers_in_order_and_goes_round() {
        let ring: Ring<8> = Ring::new();
        let mut next = 1;
        for _ in 0..5 {
            for _ in 0..6 {
                ring.put(Event { who: next, ..Event::new(Op::Ready) }.encode(1), 1);
                next += 1;
            }
            let mut out = Vec::new();
            ring.drain(&mut out);
            let who: Vec<u64> = words(&out).chunks_exact(WORDS).map(|r| r[2]).collect();
            assert_eq!(who, (next - 6..next).collect::<Vec<_>>());
        }
        assert_eq!(ring.lost.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_full_ring_loses_and_counts() {
        let ring: Ring<8> = Ring::new();
        for who in 0..10 {
            ring.put(Event { who, ..Event::new(Op::Ready) }.encode(1), 1);
        }
        let mut out = Vec::new();
        ring.drain(&mut out);
        assert_eq!((out.len(), ring.lost.load(Ordering::Relaxed)), (7 * BYTES, 3));
    }

    #[test]
    fn a_record_not_finished_stops_the_reader() {
        let ring: Ring<8> = Ring::new();
        ring.put(Event::new(Op::Ready).encode(1), 1);
        ring.taken.fetch_add(1, Ordering::Relaxed);
        let mut out = Vec::new();
        ring.drain(&mut out);
        assert_eq!(out.len(), BYTES);
        ring.slots[1][0].store(Op::Ready as u64, Ordering::Release);
        ring.drain(&mut out);
        assert_eq!(out.len(), 2 * BYTES);
    }

    #[test]
    fn many_threads_lose_nothing_that_fits() {
        static RING: Ring<4096> = Ring::new();
        std::thread::scope(|scope| {
            for thread in 0..8u64 {
                scope.spawn(move || {
                    for i in 0..400 {
                        RING.put(Event { who: thread << 32 | i, what: thread << 32 | i, ..Event::new(Op::Ready) }.encode(1), 8);
                    }
                });
            }
        });
        let mut out = Vec::new();
        RING.drain(&mut out);
        let mut seen: Vec<u64> = words(&out).chunks_exact(WORDS).map(|r| { assert_eq!(r[2], r[3]); r[2] }).collect();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 3200);
    }

    #[test]
    #[cfg(feature = "enabled")]
    fn the_header_is_what_the_reader_expects() {
        let head = on::header(4_500_000_000);
        assert_eq!(&head[..8], b"EHRELOD1");
        assert_eq!(words(&head[8..]), [4_500_000_000, 48]);
    }
}
