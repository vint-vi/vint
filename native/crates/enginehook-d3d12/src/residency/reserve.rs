//! Tells Windows the part of the card's memory the frame cannot go without.

use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Dxgi::DXGI_MEMORY_SEGMENT_GROUP_LOCAL;

use super::{Budget, MemorySegment};
use crate::error::{Step, hr};
use crate::machine::memory::held;
use crate::resource::alloc::HeapCategory;

counters! {
    // Reservations told to Windows (units: bytes).
    pub MEMORY_RESERVED = "budget/reservations";
}

/// The reservation follows the fixed part in steps of this: the targets come
/// and go in groups at a change of the output size, not in a frame.
const STEP: u64 = 256 << 20;

/// The heaps of the frame's own targets: what a frame reset empties.
const FIXED: [HeapCategory; 3] = [HeapCategory::Written, HeapCategory::RtDs, HeapCategory::Msaa];

/// What to reserve for `fixed` bytes, when that is another figure than now by
/// a [`STEP`]. Never above what Windows says it has for us.
fn wanted(fixed: u64, local: &MemorySegment) -> Option<u64> {
    let most = local.available_for_reservation.max(local.reservation);
    let wanted = fixed.min(most);
    (wanted.abs_diff(local.reservation) >= STEP).then_some(wanted)
}

/// Reserves the fixed part anew when it changed; `local` was read just now.
/// Windows' refusal is named once and ends it: the call is a hint, nothing
/// here depends on it.
pub(crate) fn follow(budget: &Budget, local: &MemorySegment) {
    static REFUSED: AtomicBool = AtomicBool::new(false);
    if REFUSED.load(Ordering::Relaxed) {
        return;
    }
    let Some(bytes) = wanted(FIXED.map(held::bytes).iter().sum(), local) else { return };
    // SAFETY: a live adapter; one node.
    match hr(Step::MemoryBudget, unsafe { budget.adapter.SetVideoMemoryReservation(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, bytes) }) {
        Ok(()) => {
            count!(MEMORY_RESERVED, bytes);
            tracing::info!(mib = bytes >> 20, before_mib = local.reservation >> 20, "video memory reserved for the targets");
        }
        Err(why) => {
            REFUSED.store(true, Ordering::Relaxed);
            tracing::warn!(why = why.name(), mib = bytes >> 20, "Windows refused to reserve video memory for the targets");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn local(reservation: u64, available: u64) -> MemorySegment {
        MemorySegment { budget: 8 * GIB, usage: 4 * GIB, available_for_reservation: available, reservation }
    }

    #[test]
    fn the_reservation_follows_the_targets_in_steps() {
        assert_eq!(wanted(0, &local(0, 4 * GIB)), None, "no targets yet");
        assert_eq!(wanted(2 * GIB, &local(0, 4 * GIB)), Some(2 * GIB));
        assert_eq!(wanted(2 * GIB + STEP - 1, &local(2 * GIB, 4 * GIB)), None);
        assert_eq!(wanted(GIB, &local(2 * GIB, 4 * GIB)), Some(GIB), "a smaller output");
    }

    #[test]
    fn it_never_asks_for_more_than_windows_has() {
        assert_eq!(wanted(3 * GIB, &local(0, GIB)), Some(GIB));
        assert_eq!(wanted(3 * GIB, &local(GIB, GIB)), None);
        assert_eq!(wanted(3 * GIB, &local(2 * GIB, 0)), None, "nothing more to be had");
        assert_eq!(wanted(3 * GIB, &local(0, 0)), None);
    }
}
