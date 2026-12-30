//! `RSSetShadingRate` (`+0x3f0`), the per-draw form of variable rate shading:
//! the title's rate goes to the native list as it is.
//!
//! The title's flush sends the rate before the pipeline of a draw, only when it
//! differs from the last one it sent on this list, and once at the start of
//! every list. So the native list needs the rate put back in the two cases the
//! title cannot see:
//!
//! - **A cut** ([`super::cut`]) records on into another native list, which
//!   starts at 1x1.
//! - **A partial quad mask** ([`super::quad_mask`]): the masked pixel program
//!   picks its pixels by their position in the 2x2 quad. A coarse invocation
//!   has one position for all of them and would keep or drop them together, so
//!   those draws are shaded at 1x1 and the title's rate comes back after them.
//!
//! State per list: the rate the title asked for and the one the native list
//! holds, a word each. A repeated or unchanged rate costs a compare; with the
//! title's `vrsEnabled` off the native call is never made. The rate is bind
//! state: it does not count as work of the list.
//!
//! Both counters are read in every measuring build: nothing here runs per draw.
//! The coarse draws are the list's own draw count (`ConsoleList::draws`) at the
//! two ends of each coarse stretch.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::{D3D12_SHADING_RATE, D3D12_SHADING_RATE_COMBINER};

use super::newer::shading_rate_plan;
use super::*;

/// The host device has no per-draw rate, or not this rate or these combiners.
pub(super) use crate::device::NO_SHADING_RATE as UNSUPPORTED;

static COARSE: Site = Site::new("console/list", "shading-rate");

enginehook_telemetry::counters! {
    // `RSSetShadingRate` calls made on native lists.
    pub RATE_SETS = "console/list-shading-rate-sets";
    // Stretches of a native list shaded coarser than 1x1, with a draw in them;
    // units: their draws (an indirect execute is one).
    pub RATE_DRAWS = "console/list-shading-rate-draws";
}

/// A rate and its two combiners in one word, 0 being 1x1 passed through: what
/// a list starts with.
const fn pack(rate: u32, [first, second]: [u32; 2]) -> u32 {
    rate | first << 8 | second << 16
}

/// The list's shading rate, both words as [`pack`] makes them.
#[derive(Debug, Default)]
pub(super) struct ShadingRate {
    /// What the title asked for last.
    title: AtomicU32,
    /// What the native list holds.
    host: AtomicU32,
    /// The list's draw count where the coarse stretch began, or where its
    /// draws were counted last.
    #[cfg(any(test, feature = "telemetry"))]
    from: AtomicU32,
}

impl ShadingRate {
    pub(super) const fn new() -> Self {
        Self {
            title: AtomicU32::new(0),
            host: AtomicU32::new(0),
            #[cfg(any(test, feature = "telemetry"))]
            from: AtomicU32::new(0),
        }
    }

    /// The native list was reset or cleared: D3D12 puts it back to 1x1, and the
    /// title sends its own rate again on every list it opens. The draws before
    /// it are counted by the caller ([`count_draws`]).
    pub(super) fn reset(&self) {
        self.title.store(0, Relaxed);
        self.host.store(0, Relaxed);
    }

    /// The rest is recorded into a new native list, which starts at 1x1. The
    /// draws before it are counted by the caller ([`count_draws`]).
    pub(super) fn new_native(&self) {
        self.host.store(0, Relaxed);
    }

    /// The draws recorded coarser than 1x1 since the last call or the last
    /// change of the native rate, `draws` being the list's count now.
    #[cfg(any(test, feature = "telemetry"))]
    pub(super) fn take_draws(&self, draws: u32) -> u32 {
        let from = self.from.swap(draws, Relaxed);
        if self.coarse() { draws.wrapping_sub(from) } else { 0 }
    }

    /// Whether the native list shades coarser than 1x1 now.
    #[cfg(any(test, feature = "telemetry"))]
    pub(super) fn coarse(&self) -> bool {
        self.host.load(Relaxed) != 0
    }

    #[cfg(test)]
    pub(super) fn words(&self) -> (u32, u32) {
        (self.title.load(Relaxed), self.host.load(Relaxed))
    }
}

/// Counts the coarse draws up to here. Called before the native rate changes
/// and before the list's draw count goes back to zero.
#[inline(always)]
pub(super) fn count_draws(_list: &ConsoleList) {
    #[cfg(feature = "telemetry")]
    {
        let draws = _list.rate.take_draws(_list.draws.load(Relaxed));
        if draws != 0 {
            enginehook_telemetry::count!(RATE_DRAWS, draws);
        }
    }
}

/// Puts the native list at the rate its next draw needs: the title's, or 1x1
/// under a partial quad mask.
#[inline]
pub(super) fn settle(list: &ConsoleList) {
    let want = if list.draw.partial() { 0 } else { list.rate.title.load(Relaxed) };
    if want != list.rate.host.load(Relaxed) {
        set(list, want);
    }
}

fn set(list: &ConsoleList, want: u32) {
    // A rate other than 1x1 passed the capability check ([`asked`]), and a
    // list without this interface has no capability.
    let Some(newer) = list.newer.as_ref() else { return };
    count_draws(list);
    let combiners = [want >> 8 & 0xFF, want >> 16 & 0xFF].map(|c| D3D12_SHADING_RATE_COMBINER(c as i32));
    let passed = (want >> 8 != 0).then_some(combiners.as_ptr());
    // SAFETY: a live, open host list; the two combiners live across the call.
    unsafe { newer.RSSetShadingRate(D3D12_SHADING_RATE((want & 0xFF) as i32), passed) };
    list.rate.host.store(want, Relaxed);
    enginehook_telemetry::count!(RATE_SETS);
}

/// The word [`pack`] makes of the title's call on a list whose device can do
/// `caps`, or the named refusal. Plain 1x1 is what every device does.
pub(super) fn asked(caps: u8, rate: u32, combiners: Option<[u32; 2]>) -> std::result::Result<u32, &'static str> {
    let (needs, combiners) = shading_rate_plan(rate, combiners)?;
    let word = pack(rate, combiners.unwrap_or_default());
    if word != 0 && caps & needs != needs { Err(UNSUPPORTED) } else { Ok(word) }
}

/// `RSSetShadingRate(rate, combiners)`: the native call 1:1, at once or when
/// the quad mask is full again. A rate outside the SDK's enum, or one the
/// device cannot do, is a named refusal.
pub(super) extern "system" fn rs_set_shading_rate(this: This, rate: u32, combiners: *const [u32; 2]) {
    // SAFETY: the SDK prototype names two combiners or null.
    let pair = unsafe { combiners.as_ref() }.copied();
    // A recording direct list; the other kinds are refused there.
    let (Ok(_), Some(list)) = (recording_state(this), this_ref(this)) else { return };
    match asked(list.caps, rate, pair) {
        Ok(title) => {
            if title != 0 {
                COARSE.observe(|| format!("rate={rate:#x} combiners={pair:?}"));
            }
            list.rate.title.store(title, Relaxed);
            settle(list);
        }
        Err(shape) => {
            refuse_shape(this, console_slot::RS_SET_SHADING_RATE, shape);
        }
    }
}
