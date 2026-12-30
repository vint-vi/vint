//! The device's placement answers, remembered per description.
//!
//! `GetResourceAllocationInfo` is a pure function of the description on one
//! device, and the engine creates the same shapes again and again: asking the
//! driver at every create (twice for a texture that is refused the 4 KiB
//! placement) buys nothing. The [`Allocator`](super::Allocator) owns one
//! [`InfoCache`] for its one device.
//!
//! - **Key.** The whole description and the castable format, packed without loss ([`key`]); one whose
//!   fields do not fit is not remembered. A hit compares every field. The
//!   caller may widen a buffer to its size class first ([`class_width`]).
//! - **Bounds.** [`SLOTS`] slots of one cache line, made with the allocator:
//!   no allocation later, two probes per lookup. A full pair replaces its
//!   first slot; the shape replaced is asked again.
//! - **Threads.** No lock and no wait. A slot carries a sequence number, odd
//!   while it is written: a reader that meets a writer, or a writer that
//!   meets another, gives up on the slot, and the caller has the driver's
//!   answer. Readers write nothing, so creating threads share the lines.

use std::sync::atomic::{AtomicU64, Ordering, fence};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// Slots of the cache (a power of two): 256 KiB.
const SLOTS: usize = 4096;
/// The widest buffer asked by size class; a wider one is asked exactly.
const CLASS_MAX: u64 = 64 << 20;

/// The device's answer for one description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Info {
    pub(crate) size: u64,
    pub(crate) alignment: u64,
    /// `Alignment` of the description to place with (0 or 4 KiB).
    pub(crate) placed: u64,
}

/// The width a buffer of `desc` is asked with: rounded up to `granule`, the
/// unit its range is rounded to in any case, so every width of one class takes
/// one answer and the range it takes is unchanged. Textures and buffers past
/// [`CLASS_MAX`] keep their width.
pub(crate) fn class_width(desc: &D3D12_RESOURCE_DESC, granule: u64) -> u64 {
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER && desc.Width <= CLASS_MAX {
        desc.Width.next_multiple_of(granule)
    } else {
        desc.Width
    }
}

type Key = [u64; 5];

/// Every field of `desc` and the castable format, `None` when one does not
/// fit its bits.
fn key(desc: &D3D12_RESOURCE_DESC, cast: Option<DXGI_FORMAT>) -> Option<Key> {
    let byte = |v: u32| u8::try_from(v).ok().map(u64::from);
    Some([
        desc.Width,
        u64::from(desc.Height) | u64::from(desc.DepthOrArraySize) << 32 | u64::from(desc.MipLevels) << 48,
        u64::from(desc.Format.0 as u32) | u64::from(desc.Flags.0 as u32) << 32,
        u64::from(u32::try_from(desc.Alignment).ok()?)
            | byte(desc.Dimension.0 as u32)? << 32
            | byte(desc.Layout.0 as u32)? << 40
            | byte(desc.SampleDesc.Count)? << 48
            | byte(desc.SampleDesc.Quality)? << 56,
        cast.map_or(0, |format| 1 << 32 | u64::from(format.0 as u32)),
    ])
}

fn slot_of(key: &Key) -> usize {
    let mut h = 0u64;
    for word in key {
        let wide = u128::from(h ^ word ^ 0x9E37_79B9_7F4A_7C15) * 0xD6E8_FEB8_6659_FD93;
        h = wide as u64 ^ (wide >> 64) as u64;
    }
    h as usize % SLOTS
}

/// One answer: a cache line.
#[derive(Default)]
#[repr(align(64))]
struct Slot {
    /// 0 = never written, odd = being written.
    seq: AtomicU64,
    key: [AtomicU64; 5],
    size: AtomicU64,
    /// `alignment | placed << 32`.
    aligns: AtomicU64,
}

impl Slot {
    fn read(&self, key: &Key) -> Option<Info> {
        let seq = self.seq.load(Ordering::Acquire);
        if seq == 0 || seq % 2 == 1 {
            return None;
        }
        let same = self.key.iter().zip(key).all(|(held, asked)| held.load(Ordering::Relaxed) == *asked);
        let (size, aligns) = (self.size.load(Ordering::Relaxed), self.aligns.load(Ordering::Relaxed));
        fence(Ordering::Acquire);
        (same && self.seq.load(Ordering::Relaxed) == seq)
            .then_some(Info { size, alignment: aligns & 0xffff_ffff, placed: aligns >> 32 })
    }

    fn write(&self, key: &Key, size: u64, aligns: u64) {
        let seq = self.seq.load(Ordering::Relaxed);
        if seq % 2 == 1 || self.seq.compare_exchange(seq, seq + 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
            return;
        }
        fence(Ordering::Release);
        for (held, word) in self.key.iter().zip(key) {
            held.store(*word, Ordering::Relaxed);
        }
        self.size.store(size, Ordering::Relaxed);
        self.aligns.store(aligns, Ordering::Relaxed);
        self.seq.store(seq + 2, Ordering::Release);
    }
}

pub(crate) struct InfoCache(Box<[Slot]>);

impl Default for InfoCache {
    fn default() -> Self {
        Self((0..SLOTS).map(|_| Slot::default()).collect())
    }
}

impl InfoCache {
    /// The remembered answer for `desc` made castable to `cast`, or `ask`'s, remembered when it is
    /// one the device can place (an invalid one is asked, and refused, every
    /// time).
    pub(crate) fn get(&self, desc: &D3D12_RESOURCE_DESC, cast: Option<DXGI_FORMAT>, ask: impl FnOnce() -> Info) -> Info {
        let Some(key) = key(desc, cast) else { return ask() };
        let at = slot_of(&key);
        let pair = [&self.0[at], &self.0[at ^ 1]];
        if let Some(info) = pair.iter().find_map(|slot| slot.read(&key)) {
            return info;
        }
        let info = ask();
        let valid = info.size != 0 && info.size != u64::MAX;
        if valid && let (Ok(alignment), Ok(placed)) = (u32::try_from(info.alignment), u32::try_from(info.placed)) {
            let slot = pair.iter().find(|slot| slot.seq.load(Ordering::Relaxed) == 0).unwrap_or(&pair[0]);
            slot.write(&key, info.size, u64::from(alignment) | u64::from(placed) << 32);
        }
        info
    }
}
