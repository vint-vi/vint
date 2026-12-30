//! The card's windows onto system memory, as the graphics kernel counts them.
//!
//! A driver splits what the card can address into segments. Beside the card's
//! own memory there are aperture segments: windows of a fixed size through
//! which the card reads system memory. DXGI's shared figure
//! (`QueryVideoMemoryInfo`, NON_LOCAL) does not tell them apart, so it cannot
//! show that one is full. Other projects report that the driver of RDNA 2
//! cards keeps command memory in a window of 2 GiB, and that the device is
//! lost with `DXGI_ERROR_DEVICE_RESET` when it fills, with the GPU idle and no
//! page fault. That this happens here is not proven: these figures are what
//! can prove it or rule it out.
//!
//! The kernel also counts the times it found the adapter not responding
//! (TDR), whichever program's work it was.
//!
//! One call per segment, answered by the kernel (`D3DKMTQueryStatistics`): no
//! device, no lock of ours, nothing on a title thread.

use std::fmt::Write as _;

use windows::Wdk::Graphics::Direct3D::{
    D3DKMTQueryStatistics, D3DKMT_QUERYSTATISTICS, D3DKMT_QUERYSTATISTICS_0, D3DKMT_QUERYSTATISTICS_ADAPTER,
    D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT, D3DKMT_QUERYSTATISTICS_QUERY_SEGMENT, D3DKMT_QUERYSTATISTICS_RESULT,
    D3DKMT_QUERYSTATISTICS_SEGMENT, D3DKMT_QUERYSTATISTICS_TYPE,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::System::Threading::GetCurrentProcess;

use crate::machine::memory::memory_line::gib;

/// More segments than any adapter has: a larger answer is not read further.
const SEGMENTS_MOST: u32 = 64;
/// A segment said to be larger than this has no size of its own: the kernel's
/// entry for system memory the card reads without a window.
const NO_LIMIT: u64 = 1 << 50;

/// This process's allocations in one segment, by which of the segments the
/// driver listed for each it lies in (0: its first choice). The driver's own
/// blocks are told from our heaps by their choice and mean size: on an RX 7900
/// XTX 1,646 allocations of 1 MiB were third choice, in no window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Held {
    pub bytes: u64,
    /// Allocations and their bytes, by choice.
    pub choices: [(u32, u64); 5],
}

/// One aperture segment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Window {
    pub id: u32,
    /// The segment's size.
    pub limit: u64,
    /// What all programs hold in it.
    pub committed: u64,
    /// This process's part.
    pub own: u64,
    /// What the kernel ever moved out of it to make room, all programs.
    pub evicted: u64,
}

impl Window {
    /// Whether nine tenths or more are taken.
    pub fn nearly_full(&self) -> bool {
        self.limit != 0 && u128::from(self.committed) * 10 >= u128::from(self.limit) * 9
    }
}

/// What the kernel says of one adapter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Card {
    pub windows: Vec<Window>,
    /// This process's part of each window, in the same order.
    pub held: Vec<Held>,
    /// System memory the card reads through no window.
    pub outside: Held,
    /// How often the system found the adapter not responding.
    pub resets: u32,
    /// What the kernel ever moved out of the card's own memory.
    pub card_evicted: u64,
}

impl Card {
    /// The window with the largest share taken.
    pub fn fullest(&self) -> Option<Window> {
        let share = |w: &Window| u128::from(w.committed) * 10_000 / u128::from(w.limit.max(1));
        self.windows.iter().copied().max_by_key(share)
    }
}

fn ask(adapter: LUID, what: D3DKMT_QUERYSTATISTICS_TYPE, of: D3DKMT_QUERYSTATISTICS_0) -> Option<D3DKMT_QUERYSTATISTICS_RESULT> {
    let mut query = D3DKMT_QUERYSTATISTICS {
        Type: what,
        AdapterLuid: adapter,
        // SAFETY: the pseudo handle of this process.
        hProcess: unsafe { GetCurrentProcess() },
        Anonymous: of,
        ..Default::default()
    };
    // SAFETY: a whole query of ours; the kernel writes its answer into it,
    // though the declaration takes a const pointer.
    let status = unsafe { D3DKMTQueryStatistics(&raw mut query) };
    (status.0 >= 0).then_some(query.QueryResult)
}

/// Reads `adapter`; `None` when the kernel keeps no statistics for it.
pub fn read(adapter: LUID) -> Option<Card> {
    let all = ask(adapter, D3DKMT_QUERYSTATISTICS_ADAPTER, Default::default())?;
    // SAFETY: the kernel answered an adapter query: integers only.
    let all = unsafe { all.AdapterInformation };
    let of = |id| D3DKMT_QUERYSTATISTICS_0 { QuerySegment: D3DKMT_QUERYSTATISTICS_QUERY_SEGMENT { SegmentId: id } };
    let mut card = Card { resets: all.TdrDetectedCount, ..Card::default() };
    for id in 0..all.NbSegments.min(SEGMENTS_MOST) {
        // SAFETY: the kernel answered a segment query: integers only.
        let s = unsafe { ask(adapter, D3DKMT_QUERYSTATISTICS_SEGMENT, of(id))?.SegmentInformation };
        if s.Aperture == 0 {
            card.card_evicted += s.Memory.TotalBytesEvicted;
        }
        if s.Aperture == 0 || s.CommitLimit == 0 {
            continue;
        }
        // SAFETY: as above, for this process's part.
        let held = ask(adapter, D3DKMT_QUERYSTATISTICS_PROCESS_SEGMENT, of(id)).map_or_else(Held::default, |r| {
            let own = unsafe { r.ProcessSegmentInformation };
            Held { bytes: own.BytesCommitted, choices: own.VideoMemory.AllocsResidentInP.map(|c| (c.Count, c.Bytes)) }
        });
        if s.CommitLimit > NO_LIMIT {
            card.outside = held;
        } else {
            card.windows.push(Window { id, limit: s.CommitLimit, committed: s.BytesCommitted, own: held.bytes, evicted: s.Memory.TotalBytesEvicted });
            card.held.push(held);
        }
    }
    Some(card)
}

/// The allocations of one segment: `1646 of 1640 MiB as choice 3`.
fn choices(out: &mut String, held: &Held) {
    for (i, (count, bytes)) in held.choices.iter().enumerate().filter(|(_, c)| c.0 != 0) {
        let _ = write!(out, ", {count} of {} MiB as choice {}", bytes >> 20, i + 1);
    }
}

/// Where the game's allocations lie, for the shared-memory line.
pub fn places(card: &Card) -> String {
    let mut out = format!("allocations through no window {} MiB", card.outside.bytes >> 20);
    choices(&mut out, &card.outside);
    for (w, held) in card.windows.iter().zip(&card.held) {
        let _ = write!(out, "; in window #{} {} MiB", w.id, held.bytes >> 20);
        choices(&mut out, held);
    }
    out
}

/// `card` as a line words it: every window, and the resets when `before`
/// (the count at the start) is given.
pub fn text(card: &Card, before: Option<u32>) -> String {
    let mut out = String::from("card windows onto system memory:");
    if card.windows.is_empty() {
        out.push_str(" none");
    }
    for w in &card.windows {
        let _ = write!(out, " #{} {:.2} of {:.2} GiB (game {:.2});", w.id, gib(w.committed), gib(w.limit), gib(w.own));
    }
    if let Some(before) = before {
        let _ = write!(out, " card not responding (TDR) since the start: {}", card.resets.saturating_sub(before));
    }
    out
}

#[cfg(test)]
#[path = "tests/card_windows.rs"]
mod tests;
