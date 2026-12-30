//! Seam `policy/cache-write-back`: the title's cache write-back loop returns
//! before it writes anything back.
//!
//! The title calls an engine function on memory it has just filled for the
//! card (frame-heap blocks: instance lists, mesh tables, draw records): one
//! `clwb` per 64-byte line, so that the console's card, which does not see the
//! processor's caches, finds the bytes in memory. A PC card reads ordinary
//! memory through the processor's cache protocol, and the frame pools the card
//! reads sit in a mapped upload heap, whose lines are not in the cache at all.
//! The loop has no fence, and no caller has one: the order of those writes is
//! kept by a locked instruction at the job's end or by the submit. So the loop
//! does nothing here but spend processor time on the job workers.
//!
//! One instruction of the title becomes `ret`; no hook, nothing on the frame
//! path.

mod install;
#[cfg(test)]
mod tests;

pub use install::{audit, install, install_table};

/// Seam of the loop.
pub const SEAM: &str = "policy/cache-write-back";

/// `ret`.
const RET: u8 = 0xC3;
/// `int3`: the rest of the instruction the `ret` stands in, never executed.
const FILL: u8 = 0xCC;

/// The bytes written over the instruction of `len` bytes: `ret`, then fill.
pub fn early_return(len: usize) -> Vec<u8> {
    let mut new = vec![FILL; len];
    if let Some(first) = new.first_mut() {
        *first = RET;
    }
    new
}
