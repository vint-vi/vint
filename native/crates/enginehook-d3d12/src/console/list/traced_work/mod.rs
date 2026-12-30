//! Diagnostics build only: what a list notes for
//! [`crate::measure::first_trace`]: its top-level builds, and its work whose
//! programs hold a ray query, with the tables they read.

use super::recording::this_ref;
use super::This;
use crate::measure::first_trace::{self, Step, Table, Traced};
use crate::pipeline::Read;

/// Bytes of a table's word for one view (`descriptor/heaps.rs`).
const VIEW: u32 = 32;

/// The top-level structure at `va` gets content on `this`: a build, or a copy
/// of a built one.
pub fn structure_built(this: This, va: u64) {
    if first_trace::is_open() && let Some(list) = this_ref(this) {
        list.structures.push(Step::Built(va));
    }
}

/// Work is about to be recorded on `this`.
#[inline]
pub(super) fn check(this: This, compute: bool, work: &'static str) {
    if first_trace::is_open() {
        note(this, compute, work);
    }
}

/// [`check`] for an indirect execute, on the bind point of the pipeline.
#[inline]
pub(super) fn check_indirect(this: This) {
    if first_trace::is_open() && let Some(list) = this_ref(this) {
        note(this, list.draw.programs().is_compute(), "indirect");
    }
}

#[cold]
#[inline(never)]
fn note(this: This, compute: bool, work: &'static str) {
    let Some(list) = this_ref(this) else { return };
    let bound = list.carry.get();
    let (Some(reads), Some(signature)) = (list.draw.reads(), bound.signature(compute)) else { return };
    match reads.traces() {
        Some(true) => {}
        Some(false) => return,
        None => return first_trace::unread(),
    }
    let Some(reads) = reads.reads(signature.host()) else { return first_trace::unread() };
    let args = if compute { &bound.compute } else { &bound.graphics };
    let (mut tables, mut structures) = (Vec::new(), Vec::new());
    for read in reads {
        let (table, entry) = match *read {
            Read::View { table, entry } => (table, Some(entry)),
            Read::Indexed { table } => (table, None),
            Read::Root { param } => {
                structures.extend(args.srv(param));
                continue;
            }
        };
        if let Some(word) = args.first_word(table) {
            let table = Table { first: word / VIEW, entry };
            structures.extend(first_trace::filled_in(table));
            tables.push(table);
        }
    }
    let (marker, programs) = (list.trail.pass(), list.draw.programs());
    list.structures.push(Step::Traced(Traced { marker, programs, work, tables, structures }));
}

#[cfg(test)]
mod tests;
