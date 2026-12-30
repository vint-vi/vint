//! The measuring build's balance of the objects that are not in the book:
//! one row per kind with what was made and what was freed, read with the
//! memory breakdown (`mem-detail.tsv`, section `cache`, name `live.<kind>`).
//! A kind whose live count only rises has a path that never frees.
//!
//! Used where an object is created and freed (boxed console objects, storage
//! queues and files), never per command: one short lock per event. Without
//! telemetry both calls compile to nothing.

use std::sync::{Mutex, Once, PoisonError};

use super::memory_detail::{CacheReading, register_cache};

#[derive(Clone, Copy, Debug)]
struct Kind {
    /// The kind as its owner names it: a type name or a plain word.
    name: &'static str,
    row: &'static str,
    made: u64,
    freed: u64,
}

static KINDS: Mutex<Vec<Kind>> = Mutex::new(Vec::new());

/// One object of `name` was created.
#[inline]
pub fn made(name: &'static str) {
    if enginehook_telemetry::enabled() {
        static REGISTERED: Once = Once::new();
        REGISTERED.call_once(|| register_cache(rows));
        change(&KINDS, name, |kind| kind.made += 1);
    }
}

/// One object of `name` was freed: the real free, not a dropped reference.
#[inline]
pub fn freed(name: &'static str) {
    if enginehook_telemetry::enabled() {
        change(&KINDS, name, |kind| kind.freed += 1);
    }
}

fn change(kinds: &Mutex<Vec<Kind>>, name: &'static str, apply: impl FnOnce(&mut Kind)) {
    let mut kinds = kinds.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(kind) = kinds.iter_mut().find(|k| k.name == name) {
        return apply(kind);
    }
    // Once per kind for the process: the row name is kept for its life.
    let short = name.rsplit("::").next().unwrap_or(name);
    let mut kind = Kind { name, row: Box::leak(format!("live.{short}").into_boxed_str()), made: 0, freed: 0 };
    apply(&mut kind);
    kinds.push(kind);
}

fn rows() -> Vec<CacheReading> {
    read(&KINDS)
}

fn read(kinds: &Mutex<Vec<Kind>>) -> Vec<CacheReading> {
    let kinds = kinds.lock().unwrap_or_else(PoisonError::into_inner);
    kinds
        .iter()
        .map(|k| CacheReading {
            name: k.row,
            count: k.made.saturating_sub(k.freed),
            bytes: 0,
            note: format!("made={} freed={}", k.made, k.freed),
        })
        .collect()
}

#[cfg(test)]
#[path = "tests/live_objects.rs"]
mod tests;
