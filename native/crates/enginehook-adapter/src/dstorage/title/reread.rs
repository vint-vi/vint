//! VINT, 2026-12-30. Record archive demand before the Full store changes its
//! identity, size or codec. Separately count CPU-read work repeating a read already
//! decoded (same archive, offset, sizes and codec), and how much of it within
//! [`SOON_MS`] of the last time: content the title dropped and asked for
//! again. It caches nothing and decides nothing. The table is lossy
//! ([`Repeats`]), so the counts are lower bounds. Without telemetry [`note`]
//! is empty and the table is never touched.

use enginehook_telemetry::reload::{self, Event, Op};
use enginehook_telemetry::repeats::Repeats;
use enginehook_telemetry::{count, counters};

use super::request::{Codec, Read};

counters! {
    // Coded reads seen (units = destination bytes).
    pub DECODE_SEEN = "dstorage/reread-seen";
    // Of those, a repeat of a read still in the table (units = destination
    // bytes decoded again).
    pub DECODE_REPEAT = "dstorage/reread-repeat";
    // Of the repeats, those within `SOON_MS` of the last read.
    pub DECODE_REPEAT_SOON = "dstorage/reread-repeat-soon";
}

/// A repeat this soon after the last read is an evict-and-reload.
pub const SOON_MS: u64 = 10_000;

static TABLE: Repeats = Repeats::new();

/// The read's identity (pure).
pub fn identity(archive: u64, read: &Read) -> [u64; 4] {
    let codec = match read.codec {
        Codec::Plain => 0u64,
        Codec::Zlib => 1,
        Codec::Bcpack { bc } => 2 | u64::from(bc) << 8,
        Codec::ZlibBcpack { bc } => 3 | u64::from(bc) << 8,
        Codec::Lz4 => 4,
    };
    [archive, read.offset, u64::from(read.source_size) | u64::from(read.destination_size) << 32, codec]
}

/// Original archive demand, one event per request even on a VRAM hit.
/// CPU requests retain their destination to join the subsequent issued read.
/// A GPU token or unbacked texture staging address is never a CPU destination.
#[cfg(feature = "telemetry")]
#[derive(Clone, Copy)]
#[repr(u8)]
pub(in crate::dstorage) enum Class {
    Processor = 1,
    Geometry = 2,
    Texture = 3,
    OtherCpu = 4,
}

#[cfg(feature = "telemetry")]
impl Class {
    fn demand(self, archive: u64, read: &Read, held: bool) -> Event {
        Event {
            op: Op::Demand,
            from: self as u8,
            to: u8::from(held),
            extra: read.codec.code(),
            who: archive,
            what: read.offset,
            a: u64::from(read.source_size),
            b: u64::from(read.destination_size),
            d: match self {
                Self::Processor | Self::OtherCpu => read.destination as u64,
                Self::Geometry | Self::Texture => 0,
            },
        }
    }

    pub(in crate::dstorage) fn record(self, archive: u64, read: &Read, held: bool) {
        reload::record(self.demand(archive, read, held));
    }
}

/// The reload trace's record of one read of `archive` about to be issued.
#[inline]
pub fn trace(archive: u64, read: &Read) {
    if !reload::on() {
        return;
    }
    let [archive, offset, sizes, codec] = identity(archive, read);
    reload::record(Event {
        extra: codec as u8,
        who: read.destination as u64,
        // The archive's own number is wide: folded, with the rest of the name.
        what: (archive ^ codec).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(17) ^ offset ^ sizes.rotate_left(40),
        a: u64::from(read.source_size),
        b: u64::from(read.destination_size),
        ..Event::new(Op::Read)
    });
}

/// Counts one coded read of `archive` about to be decoded. Compiled to
/// nothing without telemetry.
#[inline]
pub fn note(archive: u64, read: &Read) {
    if !enginehook_telemetry::enabled() || read.codec == Codec::Plain {
        return;
    }
    let _bytes = read.destination_size;
    count!(DECODE_SEEN, _bytes);
    if let Some(age) = TABLE.seen(&identity(archive, read), enginehook_contract::progress::now_ms()) {
        count!(DECODE_REPEAT, _bytes);
        if age <= SOON_MS {
            count!(DECODE_REPEAT_SOON, _bytes);
        }
    }
}

#[cfg(test)]
#[path = "tests_reread.rs"]
mod tests;
