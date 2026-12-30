//! What the panel's "ray tracing" figure is made of, for the minute's memory
//! line, every stop and the removal report: the heaps of the structures and of
//! the build outputs, what is used in them, and the structures the title freed
//! that still wait. Read once a second on the heap reserve thread and kept in
//! atomics: a stop takes no lock for it.

use std::fmt::Write as _;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::resource::alloc::{Allocator, HeapCategory};
use super::held;
use super::memory_detail::Waiting;

/// One kind of ray tracing memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Part {
    /// Bytes of its heaps: what the panel counts.
    held: u64,
    /// Bytes of its blocks with nothing in them.
    empty: u64,
    /// Bytes free in all its blocks, the empty ones too, and the build
    /// outputs' blocks no command allocator has.
    free: u64,
    /// The most `held` was since the last line.
    most: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Figures {
    structures: Part,
    outputs: Part,
    waiting: Waiting,
}

static KEPT: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

impl Figures {
    fn kept() -> Self {
        let [a, b, c, d, e, f, g, h, count, bytes, peak] = std::array::from_fn(|i| KEPT[i].load(Ordering::Relaxed));
        Self {
            structures: Part { held: a, empty: b, free: c, most: d },
            outputs: Part { held: e, empty: f, free: g, most: h },
            waiting: Waiting { count, bytes, peak },
        }
    }

    fn keep(&self) {
        let Self { structures: s, outputs: o, waiting: w } = self;
        let values = [s.held, s.empty, s.free, s.most, o.held, o.empty, o.free, o.most, w.count, w.bytes, w.peak];
        for (at, value) in KEPT.iter().zip(values) {
            at.store(value, Ordering::Relaxed);
        }
    }

    fn text(&self) -> String {
        let mib = |bytes: u64| bytes >> 20;
        let mut out = format!("ray tracing, MiB: {} held =", mib(self.structures.held + self.outputs.held));
        for (name, part) in [("structures", self.structures), ("+ build outputs", self.outputs)] {
            let _ = write!(
                out,
                " {name} {} ({} used, {} in empty blocks, at most {} held)",
                mib(part.held),
                mib(part.held.saturating_sub(part.free)),
                mib(part.empty),
                mib(part.most)
            );
        }
        let w = &self.waiting;
        let _ = write!(out, "; of the used, freed and waiting {} in {} structures, at most {}", mib(w.bytes), w.count, mib(w.peak));
        out
    }
}

static WAITING: OnceLock<fn() -> Waiting> = OnceLock::new();

/// Names who tells the freed structures that wait; the first caller stays.
pub fn name_waiting(waiting: fn() -> Waiting) {
    let _ = WAITING.set(waiting);
}

/// Reads the figures: four short pool locks, that of the shared build blocks
/// and the waiting structures'.
pub(crate) fn read(allocator: &Allocator) {
    let before = Figures::kept();
    let part = |category, most: u64| {
        let (mut free, empty) = allocator.free_and_empty_bytes(category);
        if category == HeapCategory::Build {
            free += allocator.idle_build_bytes();
        }
        let held = held::bytes(category);
        Part { held, empty, free, most: most.max(held) }
    };
    Figures {
        structures: part(HeapCategory::Accel, before.structures.most),
        outputs: part(HeapCategory::Build, before.outputs.most),
        waiting: WAITING.get().map_or_else(Waiting::default, |waiting| waiting()),
    }
    .keep();
}

/// The figures as last read, for a stop and a removal.
pub(crate) fn report() -> String {
    Figures::kept().text()
}

/// The minute's line; the next one's "at most" starts here.
pub(crate) fn line() -> String {
    let mut figures = Figures::kept();
    let text = figures.text();
    figures.structures.most = figures.structures.held;
    figures.outputs.most = figures.outputs.held;
    figures.keep();
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_parts_what_the_panel_adds() {
        const MIB: u64 = 1 << 20;
        let figures = Figures {
            structures: Part { held: 800 * MIB, empty: 128 * MIB, free: 300 * MIB, most: 960 * MIB },
            outputs: Part { held: 320 * MIB, empty: 96 * MIB, free: 180 * MIB, most: 512 * MIB },
            waiting: Waiting { count: 12, bytes: 9 * MIB, peak: 310 * MIB },
        };
        assert_eq!(
            figures.text(),
            "ray tracing, MiB: 1120 held = structures 800 (500 used, 128 in empty blocks, at most 960 held) \
             + build outputs 320 (140 used, 96 in empty blocks, at most 512 held); \
             of the used, freed and waiting 9 in 12 structures, at most 310"
        );
    }
}
