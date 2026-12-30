//! The measuring build's log of the large resources the card writes: one row
//! when one is first seen and one when it is gone, in `mem-targets.tsv`.
//!
//! `mem-detail.tsv` sums them and lists the ten largest. To find targets no
//! pass uses, or two that are never used at the same time, each one is needed
//! by name: its native object (the name `gpu-barrier-list.tsv` gives it in a
//! frame), its shape and the title code that asked for it.
//!
//! The rows come from the book's walk of the breakdown ([`super::memory_detail`]),
//! every ten seconds on its own thread: a resource that lived less may be
//! missing. The callers are taken at the create ([`note`]), a few hundred
//! large creates a session. Nothing runs without the `telemetry` feature.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use enginehook_core::resources::PlanSummary;

use crate::resource::alloc::HeapCategory;
use super::memory_detail::{Key, Placement};

/// The smallest resource logged.
pub const LARGE: u64 = 1 << 20;
/// The title frames kept of a create.
pub const CALLERS: usize = 7;

const HEADER: &str = "t_ms\tevent\tcreate\tresource\tbytes\tkind\tplan\tcallers\tphases\n";

/// One live resource as the book's walk saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// Its create's number: never used twice, unlike the object's address.
    pub create: u64,
    pub resource: usize,
    pub bytes: u64,
    pub key: Key,
    pub plan: PlanSummary,
}

/// Whether the log follows a resource placed so.
pub fn follows(p: &Placement) -> bool {
    let written = matches!(p.key.category, Some(HeapCategory::Written | HeapCategory::RtDs | HeapCategory::Msaa));
    p.gpu_bytes >= LARGE && (written || p.key.dedicated)
}

/// What is known at a create and nowhere later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    /// The title code that asked, as return addresses.
    pub callers: String,
    /// The phases of the frame the title declares for it, as it passes them:
    /// first in the low half, last in the high one, 0 for a permanent one.
    /// `None`: not made through a create that takes them.
    pub phases: Option<u32>,
}

static FILE: OnceLock<PathBuf> = OnceLock::new();
/// What the title said at the creates not logged yet, by native object.
static ASKED: Mutex<Option<HashMap<usize, Asked>>> = Mutex::new(None);
static LIVE: Mutex<Option<Live>> = Mutex::new(None);

/// Names the file; once. It is truncated, so it holds this run only.
pub fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, HEADER);
    }
}

/// What the title said when it asked for `resource`; `asked` runs only while
/// the log is written.
#[inline]
pub fn note(resource: usize, asked: impl FnOnce() -> Asked) {
    if enginehook_telemetry::enabled() && FILE.get().is_some() {
        let asked = asked();
        ASKED.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().insert(resource, asked);
    }
}

/// The resources already logged and not gone: create number to object and bytes.
#[derive(Default)]
struct Live(HashMap<u64, (usize, u64)>);

impl Live {
    /// The rows of what came and went since the last walk.
    fn step(&mut self, t: u64, now: &[Target], mut asked: impl FnMut(usize) -> Option<Asked>) -> String {
        let mut out = String::new();
        let mut before = std::mem::take(&mut self.0);
        for target in now {
            if before.remove(&target.create).is_none() && !self.0.contains_key(&target.create) {
                let (callers, phases) = asked(target.resource).map_or(("-".to_owned(), None), |a| (a.callers, a.phases));
                let phases = phases.map_or("-".to_owned(), |p| format!("{p:#010x}"));
                let Target { create, resource, bytes, key, plan } = target;
                let _ = writeln!(out, "{t}\tmade\t{create}\t{resource:#x}\t{bytes}\t{}\t{plan}\t{callers}\t{phases}", key.label());
            }
            self.0.insert(target.create, (target.resource, target.bytes));
        }
        let mut gone: Vec<_> = before.into_iter().collect();
        gone.sort_unstable();
        for (create, (resource, bytes)) in gone {
            let _ = writeln!(out, "{t}\tgone\t{create}\t{resource:#x}\t{bytes}\t\t\t\t");
        }
        out
    }
}

/// Writes the rows of one walk.
pub(crate) fn emit(t: u64, now: &[Target]) {
    let Some(path) = FILE.get() else { return };
    let take = |resource: usize| ASKED.lock().unwrap_or_else(PoisonError::into_inner).as_mut()?.remove(&resource);
    let rows = LIVE.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().step(t, now, take);
    if !rows.is_empty() {
        super::memory_detail::append(path, &rows);
    }
}

#[cfg(test)]
mod tests {
    use crate::resource::alloc::HeapKind;
    use super::*;

    fn placement(category: HeapCategory, dedicated: bool, gpu_bytes: u64) -> Placement {
        Placement { key: Key { kind: "tex", class: Some(HeapKind::Default), category: Some(category), dedicated }, gpu_bytes, cpu_bytes: 0 }
    }

    fn target(create: u64, resource: usize) -> Target {
        let plan = enginehook_contract::plan::Plan::Acceleration(enginehook_contract::plan::AccelPlan {
            kind: enginehook_contract::plan::AccelKind::BottomLevel,
            size: LARGE,
        });
        Target { create, resource, bytes: LARGE, key: placement(HeapCategory::Written, false, LARGE).key, plan: PlanSummary::of(&plan) }
    }

    #[test]
    fn written_and_dedicated_resources_are_followed_from_one_mib() {
        assert!(follows(&placement(HeapCategory::Written, false, LARGE)));
        assert!(follows(&placement(HeapCategory::Textures, true, LARGE)));
        assert!(!follows(&placement(HeapCategory::Textures, false, LARGE)));
        assert!(!follows(&placement(HeapCategory::Written, true, LARGE - 1)));
    }

    #[test]
    fn a_resource_is_logged_once_and_again_when_it_is_gone() {
        let mut live = Live::default();
        let asked = |r: usize| (r == 0x10).then(|| Asked { callers: "0x1>0x2".to_owned(), phases: Some(0x0027_0025) });
        let first = live.step(5, &[target(1, 0x10), target(2, 0x20)], asked);
        assert_eq!(first.lines().count(), 2);
        assert!(first.starts_with("5\tmade\t1\t0x10\t1048576\ttex.def.written\t") && first.lines().next().is_some_and(|l| l.ends_with("\t0x1>0x2\t0x00270025")), "{first}");
        assert_eq!(live.step(6, &[target(1, 0x10), target(2, 0x20)], asked), "");
        // The object's address is used again by another create.
        let next = live.step(7, &[target(3, 0x10), target(2, 0x20)], |_| None);
        assert!(next.starts_with("7\tmade\t3\t0x10\t") && next.contains("\n7\tgone\t1\t0x10\t1048576\t"), "{next}");
        assert_eq!(next.lines().count(), 2, "{next}");
    }
}
