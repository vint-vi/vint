//! Measuring build only: when the title places a streamed shader, and so names
//! an effect and the programs of its passes.
//!
//! The hook sits on the title's call that places one shader of a streamed group. It
//! runs the title's function with its arguments, writes nothing the title reads, and
//! hands the effect to [`enginehook_d3d12::pipeline::measure::first_use::placed`],
//! which keeps the first placement of each.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicUsize, Ordering};

pub use install::{audit, install};

/// Seam of the placement note.
pub const SEAM: &str = "measure/effect-placement";

/// The effect: a word for each technique, a program for each pass, and the
/// number of techniques.
const TECHNIQUES: usize = 0xC68;
const PROGRAMS: usize = 0xC78;
const TECHNIQUE_COUNT: usize = 0xCF8;

/// The title's function (absolute), set by `install`.
static PLACE: AtomicUsize = AtomicUsize::new(0);

/// The passes of a technique's word: the first, and how many.
fn passes(word: u32) -> std::ops::Range<usize> {
    let first = (word >> 15 & 0x1FF) as usize;
    first..first + (word >> 24) as usize
}

/// The programs of the passes of the effect at `effect`, each once.
///
/// # Safety
/// `effect` is a live effect of the title.
unsafe fn programs(effect: usize) -> Vec<usize> {
    // SAFETY: by contract; the title reads the same fields for every pass.
    let (techniques, table, count) = unsafe {
        (
            ((effect + TECHNIQUES) as *const *const u32).read(),
            ((effect + PROGRAMS) as *const *const usize).read(),
            ((effect + TECHNIQUE_COUNT) as *const u16).read(),
        )
    };
    if techniques.is_null() || table.is_null() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for technique in 0..usize::from(count) {
        // SAFETY: one word for each technique.
        for pass in passes(unsafe { techniques.add(technique).read() }) {
            // SAFETY: a pass the technique names has its place in the table.
            found.push(unsafe { table.add(pass).read() });
        }
    }
    found.sort_unstable();
    found.dedup();
    found.retain(|program| *program != 0);
    found
}

type Place = extern "system" fn(*mut u64, usize) -> u64;

/// The hook at the call that places one shader of a group.
extern "system" fn place(shader: *mut u64, context: usize) -> u64 {
    // SAFETY: the shader the title is about to place; its first word still
    // holds the effect's name hash in its low half.
    let hash = unsafe { shader.read() } as u32;
    // SAFETY: `install` stored the verified call's target before it patched the
    // call; the function takes these two arguments.
    let run = unsafe { std::mem::transmute::<usize, Place>(PLACE.load(Ordering::Acquire)) };
    let result = run(shader, context);
    // SAFETY: the function stored the effect there and stops on none.
    let effect = unsafe { shader.read() } as usize;
    // SAFETY: effects live until the title's shutdown.
    enginehook_d3d12::pipeline::measure::first_use::placed(effect, hash, || unsafe { programs(effect) });
    result
}
