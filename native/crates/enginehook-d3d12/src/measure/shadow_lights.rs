//! Measuring build: what the title's local-light shadow maps draw, by the
//! reason the title drew them.
//!
//! The adapter opens a [`light`] around the title's decision for one light and
//! a [`part`] around each of its draws, on the recording thread. Draws inside
//! are summed there; [`crate::measure::mesh_groups`] stores the thread's [`tag`] with
//! each mesh execute and gives the final group counts back by it.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

/// Why a light's static casters were drawn, or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// The cached static map was still valid.
    Reused,
    /// The title's record of the light changed, or the light is new.
    LightChanged,
    /// The title redrew for the light, but its record is the one of before.
    LightStill,
    /// The set of static casters changed.
    Casters,
    /// The swaying casters entered or left the cached map.
    Sway,
    /// No cache entry; the light moved or is new.
    Uncached,
    /// No cache entry; the light's record is the one of before.
    UncachedStill,
}

/// What one draw of a light puts in its map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Static casters into the cached map.
    Static,
    /// Dynamic casters only.
    Dynamic,
    /// Static casters, with the dynamic ones or alone, into the frame's map.
    All,
    /// The title's second pass over the light.
    Second,
}

impl Class {
    pub const ALL: [Self; 7] =
        [Self::Reused, Self::LightChanged, Self::LightStill, Self::Casters, Self::Sway, Self::Uncached, Self::UncachedStill];

    pub fn name(self) -> &'static str {
        ["reused", "light-changed", "light-still", "casters", "sway", "uncached", "uncached-still"][self as usize]
    }
}

impl Part {
    pub const ALL: [Self; 4] = [Self::Static, Self::Dynamic, Self::All, Self::Second];

    pub fn name(self) -> &'static str {
        ["static", "dynamic", "all", "second"][self as usize]
    }
}

const CELLS: usize = Class::ALL.len() * Part::ALL.len();
/// Values of [`tag`]: 0 outside every part, then one per class and part.
pub const TAGS: usize = CELLS + 1;
/// Presented frames after which an unseen light is a new one: lists of one
/// frame are recorded on both sides of a present.
const STILL_FRAMES: u64 = 3;
/// Remembered lights before the old ones are dropped (the title draws at most
/// 16 a frame).
const REMEMBERED: usize = 1024;

fn cell(class: Class, part: Part) -> usize {
    class as usize * Part::ALL.len() + part as usize
}

/// The draws of a part or a light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Draws {
    meshes: u32,
    bound: u64,
    others: u32,
}

thread_local! {
    static TAG: Cell<u8> = const { Cell::new(0) };
    static CLASS: Cell<Class> = const { Cell::new(Class::Reused) };
    static DRAWS: Cell<Draws> = const { Cell::new(Draws { meshes: 0, bound: 0, others: 0 }) };
}

/// The part this thread is recording (0: none).
#[inline]
pub fn tag() -> u8 {
    TAG.get()
}

/// One mesh execute of this thread; `bound` when only the CPU's bound of its
/// groups is known.
#[inline]
pub fn mesh(bound: Option<u32>) {
    if TAG.get() != 0 {
        let mut d = DRAWS.get();
        d.meshes += 1;
        d.bound += u64::from(bound.unwrap_or(0));
        DRAWS.set(d);
    }
}

/// One draw of this thread that is not a mesh execute.
#[inline]
pub fn draw() {
    if TAG.get() != 0 {
        let mut d = DRAWS.get();
        d.others += 1;
        DRAWS.set(d);
    }
}

/// One light's decision: runs `f`, the title's own function, as `class` until
/// [`part`] names another reason.
pub fn light<R>(class: Class, second: bool, f: impl FnOnce() -> R) -> R {
    CLASS.set(class);
    let before = DRAWS.get();
    let result = f();
    if !second {
        let after = DRAWS.get();
        let mut period = PERIOD.lock().unwrap_or_else(PoisonError::into_inner);
        let sums = &mut period.lights[CLASS.get() as usize];
        sums.0 += 1;
        sums.1 += u64::from(before == after);
    }
    result
}

/// One draw of the light this thread is in, for `reason` when it names one.
pub fn part<R>(part: Part, reason: Option<Class>, f: impl FnOnce() -> R) -> R {
    if let Some(class) = reason {
        CLASS.set(class);
    }
    let at = cell(CLASS.get(), part);
    let before = DRAWS.get();
    TAG.set(at as u8 + 1);
    let start = Instant::now();
    let result = f();
    let ns = start.elapsed().as_nanos() as u64;
    TAG.set(0);
    let after = DRAWS.get();
    let drawn = Draws {
        meshes: after.meshes.wrapping_sub(before.meshes),
        bound: after.bound.wrapping_sub(before.bound),
        others: after.others.wrapping_sub(before.others),
    };
    PERIOD.lock().unwrap_or_else(PoisonError::into_inner).parts[at].add(drawn, ns);
    result
}

/// The sums of one class and part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sums {
    parts: u64,
    meshes: u64,
    bound: u64,
    others: u64,
    most: u64,
    ns: u64,
}

impl Sums {
    fn add(&mut self, d: Draws, ns: u64) {
        self.parts += 1;
        self.meshes += u64::from(d.meshes);
        self.bound += d.bound;
        self.others += u64::from(d.others);
        self.most = self.most.max(u64::from(d.meshes) + u64::from(d.others));
        self.ns += ns;
    }
}

/// The lights since the last [`take`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Period {
    /// Lights by [`Class`], and those of them without any draw.
    lights: [(u64, u64); Class::ALL.len()],
    parts: [Sums; CELLS],
}

static PERIOD: Mutex<Period> = Mutex::new(Period {
    lights: [(0, 0); Class::ALL.len()],
    parts: [Sums { parts: 0, meshes: 0, bound: 0, others: 0, most: 0, ns: 0 }; CELLS],
});

/// The lights since the last call.
pub fn take() -> Period {
    std::mem::take(&mut *PERIOD.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The rows of `gpu-cull.tsv`; `groups` are the final group counts by [`tag`],
/// over `frames` presented frames.
pub fn rows(p: &Period, groups: &[u64; TAGS], frames: u64, period: u64) -> String {
    let mut out = String::new();
    for (class, (n, idle)) in Class::ALL.iter().zip(p.lights).filter(|(_, (n, _))| *n > 0) {
        let _ = writeln!(out, "{period}\tshadow-light\t{}\t{frames}\t{n}\t\t\t\t\t{idle}\t", class.name());
    }
    for class in Class::ALL {
        for part in Part::ALL {
            let at = cell(class, part);
            let (s, groups) = (&p.parts[at], groups[at + 1]);
            if s.parts > 0 || groups > 0 {
                let ms = s.ns as f64 / 1e6 / frames.max(1) as f64;
                let _ = writeln!(
                    out,
                    "{period}\tshadow-part\t{}/{}\t{frames}\t{}\t{}\t{}\t{groups}\t{}\t{}\t{ms:.4}",
                    class.name(),
                    part.name(),
                    s.parts,
                    s.meshes,
                    s.bound,
                    s.most,
                    s.others
                );
            }
        }
    }
    out
}

/// The lights drawn lately, by their record's fields.
#[derive(Debug, Default)]
pub struct Seen<K>(HashMap<K, u64>);

impl<K: std::hash::Hash + Eq> Seen<K> {
    pub fn new() -> Self {
        Self(HashMap::new())
    }

    /// Whether `light` was drawn at most [`STILL_FRAMES`] frames before
    /// `frame`; remembers it.
    pub fn still(&mut self, light: K, frame: u64) -> bool {
        if self.0.len() >= REMEMBERED {
            self.0.retain(|_, last| frame.saturating_sub(*last) <= STILL_FRAMES);
        }
        self.0.insert(light, frame).is_some_and(|last| frame.saturating_sub(last) <= STILL_FRAMES)
    }
}

#[cfg(test)]
#[path = "tests/shadow_lights.rs"]
mod tests;
