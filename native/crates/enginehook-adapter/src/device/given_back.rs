//! The memory given back in the last seconds before a device loss, and what
//! lies in its place now: part of the removal report.
//!
//! Read from the book's own record of its last destroys
//! ([`enginehook_core::resources::RecentFrees`]) and, once, from its live entries. A
//! failure path: nothing is kept for it here, and a busy book is not waited for.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use enginehook_core::resources::{Backend, EntryView, Freed, Measure, Origin, PlanSummary, RECENT_FREES, ResourceBook};

use super::memory_report::{bytes, creator};

/// Lines told whole: first those whose place something else took, then the
/// largest others.
const REUSED_TOLD: usize = 24;
const LARGEST_TOLD: usize = 24;
/// The other places, bare: how many on a line, and lines.
const PLACES_A_LINE: usize = 10;
const PLACE_LINES: usize = 40;

/// A live entry at a GPU address.
#[derive(Clone, Copy)]
struct Live {
    start: u64,
    end: u64,
    plan: PlanSummary,
    origin: Origin,
    created: u64,
}

/// The registered report (`enginehook_d3d12::removal::set_given_back`).
pub(super) fn report(window_ms: u64) -> Vec<String> {
    let Some(owner) = super::owner() else { return Vec::new() };
    lines(owner.book(), |view| view.host.measure(view.plan), enginehook_contract::progress::now_ms(), window_ms)
}

fn lines<B: Backend>(
    book: &ResourceBook<B>,
    measure: impl Fn(&EntryView<'_, B::Host>) -> Measure,
    now_ms: u64,
    window_ms: u64,
) -> Vec<String> {
    let since = now_ms.saturating_sub(window_ms);
    let (mut gone, mut views, mut oldest) = (Vec::new(), 0, now_ms);
    book.freed().read(|f| {
        oldest = oldest.min(f.at_ms);
        match f.created {
            _ if f.at_ms < since => {}
            // Its memory is its source's.
            0 => views += 1,
            _ => gone.push(*f),
        }
    });
    let mut head = format!(
        "memory given back in the last {window_ms} ms (from 2 s before the last frame): {} pieces, {}",
        gone.len(),
        bytes(gone.iter().map(|f| f.bytes).sum())
    );
    if views != 0 {
        let _ = write!(head, "; {views} views of other memory left out");
    }
    if book.freed().total() > RECENT_FREES as u64 && oldest > since {
        let _ = write!(head, "; older than {} ms ago the record is overwritten", now_ms - oldest);
    }
    if gone.is_empty() {
        return vec![head];
    }
    let now_there = taken(book, measure, &gone);
    let mut out = vec![head];
    if now_there.is_none() {
        out.push("memory given back: the book is in use, so what lies in those places now is not told".to_owned());
    }
    let now_there = now_there.unwrap_or_default();
    let reused = |f: &Freed| now_there.get(&f.number);
    // Newest first already.
    let (mut taken, mut free): (Vec<&Freed>, Vec<&Freed>) = gone.iter().partition(|f| reused(f).is_some());
    let more = taken.split_off(taken.len().min(REUSED_TOLD));
    free.extend(more);
    free.sort_by_key(|f| std::cmp::Reverse(f.bytes));
    let rest = free.split_off(free.len().min(LARGEST_TOLD));
    out.extend(taken.iter().chain(&free).map(|f| line(f, reused(f), now_ms)));
    places(&rest, &mut out);
    out
}

/// Per destroy's number the entry that lies in its place now, the first of
/// them when there are more, and how many; `None`: the book is in use.
fn taken<B: Backend>(
    book: &ResourceBook<B>,
    measure: impl Fn(&EntryView<'_, B::Host>) -> Measure,
    gone: &[Freed],
) -> Option<BTreeMap<u64, (Live, usize)>> {
    let mut live = Vec::new();
    let end = |start: u64, len: u64| start.saturating_add(len);
    let (low, high) = gone.iter().filter(|f| f.published.gpu_va != 0).fold((u64::MAX, 0), |(low, high), f| {
        (low.min(f.published.gpu_va), high.max(end(f.published.gpu_va, f.gpu_len)))
    });
    let walked = book.try_for_each(|view| {
        let start = view.published.gpu_va;
        if view.created == 0 || start == 0 || start >= high {
            return;
        }
        let end = end(start, measure(&view).gpu_len);
        if end > low {
            live.push(Live { start, end, plan: PlanSummary::of(view.plan), origin: view.origin, created: view.created });
        }
    });
    walked.ok()?;
    // Owners of memory do not overlap: sorted by start they are by end too.
    live.sort_unstable_by_key(|l| l.start);
    let mut found = BTreeMap::new();
    for f in gone.iter().filter(|f| f.published.gpu_va != 0) {
        let (start, end) = (f.published.gpu_va, end(f.published.gpu_va, f.gpu_len));
        let first = live.partition_point(|l| l.end <= start);
        let there = live[first..].iter().take_while(|l| l.start < end).count();
        if there != 0 {
            found.insert(f.number, (live[first], there));
        }
    }
    Some(found)
}

/// One give-back whole.
fn line(f: &Freed, now_there: Option<&(Live, usize)>, now_ms: u64) -> String {
    let p = f.published;
    let place = match p.gpu_va {
        0 => format!("object {:#x} (its GPU address is not known)", p.resource),
        va => format!("{va:#x}..{:#x}", va + f.gpu_len),
    };
    let mut out = format!(
        "given back {} ms ago: {place}, {}, {}, by {}; it waited for copy {} direct {}",
        now_ms.saturating_sub(f.at_ms),
        bytes(f.bytes),
        f.plan,
        creator(f.origin, f.created),
        f.released_copy,
        f.released_direct
    );
    for (slot, value) in f.released_compute.iter().enumerate().filter(|(_, value)| **value != 0) {
        let _ = write!(out, " compute{slot} {value}");
    }
    match now_there {
        Some((live, count)) => {
            let _ = write!(out, "; there now: {:#x}..{:#x} {} by {}", live.start, live.end, live.plan, creator(live.origin, live.created));
            if *count > 1 {
                let _ = write!(out, " and {} more", count - 1);
            }
        }
        None if p.gpu_va != 0 => out.push_str("; nothing of the book is there now"),
        None => {}
    }
    out
}

/// The places of `rest` by address, neighbours joined, a few on a line.
fn places(rest: &[&Freed], out: &mut Vec<String>) {
    let mut ranges: Vec<(u64, u64)> =
        rest.iter().filter(|f| f.published.gpu_va != 0).map(|f| (f.published.gpu_va, f.published.gpu_va + f.gpu_len)).collect();
    let nowhere = rest.len() - ranges.len();
    if nowhere != 0 {
        out.push(format!("given back too: {nowhere} smaller pieces with no GPU address known (textures, CPU memory)"));
    }
    ranges.sort_unstable();
    ranges.dedup_by(|next, kept| {
        let joins = next.0 <= kept.1;
        if joins {
            kept.1 = kept.1.max(next.1);
        }
        joins
    });
    for chunk in ranges.chunks(PLACES_A_LINE).take(PLACE_LINES) {
        let text: Vec<String> = chunk.iter().map(|(start, end)| format!("{start:#x}+{:#x}", end - start)).collect();
        out.push(format!("given back too, places by address: {}", text.join(" ")));
    }
    let left = ranges.len().saturating_sub(PLACES_A_LINE * PLACE_LINES);
    if left != 0 {
        out.push(format!("given back too: {left} more places, not listed"));
    }
}

#[cfg(test)]
#[path = "given_back_tests.rs"]
mod tests;
