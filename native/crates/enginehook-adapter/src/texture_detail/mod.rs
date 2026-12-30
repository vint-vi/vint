//! Seam `policy/texture-detail`: the detail of every streamed texture, lowered
//! by one factor of the title's own.
//!
//! The title multiplies the distance at which a texture gets each of its
//! levels by a factor it computes at the start of every texture request pass,
//! 1.0 as shipped. The one call that computes it is redirected: it runs, then a
//! lower factor the user chose takes its place, before the pass asks for any
//! texture. At 100 % nothing is written.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_settings::hub;

pub use install::{audit, install, install_table};

/// Seam of the texture detail.
pub const SEAM: &str = "policy/texture-detail";

/// The hook ran before its addresses were stored.
const NOT_INSTALLED: Refusal = Refusal::new("texture-detail-not-installed");

/// The title's own computation, which the redirected call named.
static SCALE_AT: AtomicUsize = AtomicUsize::new(0);
/// The title's factor and its square, two `f32` side by side.
static PAIR_AT: AtomicUsize = AtomicUsize::new(0);

/// The factor and its square to store in place of the title's `pair`; `None`:
/// the title's stay. The lower factor wins, so a title that lowers its own
/// further is never raised.
fn lowered(pair: u64, percent: u8) -> Option<u64> {
    let ours = f32::from(percent) / 100.0;
    let title = f32::from_bits(pair as u32);
    (percent < 100 && ours < title).then(|| u64::from((ours * ours).to_bits()) << 32 | u64::from(ours.to_bits()))
}

/// Stands at the one call of the title's computation (no argument; the caller
/// reads no result).
extern "system" fn scale() {
    let (run, pair) = (SCALE_AT.load(Ordering::Acquire), PAIR_AT.load(Ordering::Acquire));
    if run == 0 || pair == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    // SAFETY: the function the redirected call named (row `scale_call`).
    let run: extern "system" fn() = unsafe { std::mem::transmute(run) };
    run();
    // SAFETY: the title's own two `f32`, aligned to 8 (`install::plan`), which
    // the title too stores as one 8-byte value.
    let pair = unsafe { AtomicU64::from_ptr(pair as *mut u64) };
    if let Some(ours) = lowered(pair.load(Ordering::Relaxed), hub::texture_detail()) {
        pair.store(ours, Ordering::Relaxed);
    }
}
