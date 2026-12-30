//! Measuring build, trial `rt-buffer-readers`: which programs of which of the
//! title's lists read chosen buffers. The seam that knows the buffers names
//! them ([`watch`]) and says which list a thread records ([`list_begins`],
//! [`list_ends`]); every draw and dispatch in between asks what its programs
//! read ([`crate::pipeline::Reads::reads`]) and what the descriptors they
//! read name ([`crate::descriptor::seen_buffers`]).
//!
//! `rt-buffer-readers.tsv`, written over once a second:
//!
//! - `list <kind> <first place> <last place> <lists> <works> <unknown>`:
//!   the works asked, and those whose programs' bindings are not to be had
//!   (those prove nothing);
//! - `unknown <kind> <front> <pixel> <works>`: the programs of the latter;
//! - `read <kind> <buffer> <how> <front> <pixel> <works> <offset>`: `register`:
//!   the program names the descriptor; `index`: it works an index out in a
//!   table that holds the view, so it may read it; `root`: a root view;
//! - `stands <shared|own> <buffer> <entry> <fills>`: the entries of the title's
//!   tables that got a view of the buffer. A program that names no such entry
//!   does not read it, whether or not this run drew with it;
//! - `heap <buffer> <slot>`: a view of the buffer the title itself keeps in the
//!   heap, by its slot. A program that takes a slot's number from its
//!   arguments can reach the buffer only by one of these.
//!
//! No `read` line of a kind with works and none unknown: no program of that
//! kind read the buffers in this run.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, PoisonError, RwLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::gpu_trail::Programs;
use crate::descriptor::seen_buffers::{self, Span};

/// How a program reaches a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum How {
    Register,
    Index,
    Root,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Watched {
    span: Span,
    name: u32,
}

#[derive(Clone, Copy, Default)]
struct List {
    first: u32,
    last: u32,
    lists: u64,
    works: u64,
    unknown: u64,
}

#[derive(Default)]
struct Found {
    lists: BTreeMap<u32, List>,
    /// By kind, buffer, how, front and pixel program: works, last offset.
    reads: BTreeMap<(u32, u32, How, u64, u64), (u64, u64)>,
    /// By kind, front and pixel program: works that prove nothing.
    unknown: BTreeMap<(u32, u64, u64), u64>,
    /// By shared, buffer and entry: fills.
    stands: BTreeMap<(bool, u32, u32), u64>,
}

static WATCHED: RwLock<Vec<Watched>> = RwLock::new(Vec::new());
static KNOWN: AtomicUsize = AtomicUsize::new(0);
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

thread_local! {
    /// The list this thread records: kind, place, works, unknown.
    static LIST: Cell<Option<(u32, u32, u64, u64)>> = const { Cell::new(None) };
}

pub fn on() -> bool {
    seen_buffers::on()
}

fn found() -> MutexGuard<'static, Option<Found>> {
    FOUND.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The buffers to look for: each `ID3D12Resource`, live now, and its name's
/// number. A set equal to the last one, told by `key`, is not looked at.
///
/// # Safety
/// Each pointer is a live `ID3D12Resource`.
pub unsafe fn watch(key: usize, buffers: &[(usize, u32)]) {
    if KNOWN.swap(key, Relaxed) == key {
        return;
    }
    let spans = buffers.iter().filter_map(|&(raw, name)| {
        let raw = raw as *mut std::ffi::c_void;
        // SAFETY: by this function's contract.
        let (from, desc) = unsafe {
            let resource = windows::core::Interface::from_raw_borrowed(&raw).map(|resource: &ID3D12Resource| (resource.GetGPUVirtualAddress(), resource.GetDesc()))?;
            resource
        };
        Some(Watched { span: (from, from + desc.Width), name })
    });
    let spans: Vec<_> = spans.collect();
    *WATCHED.write().unwrap_or_else(PoisonError::into_inner) = spans;
}

/// This thread records a list of `kind`, the `place`th of its batch.
pub fn list_begins(kind: u32, place: u32) {
    if on() {
        LIST.set(Some((kind, place, 0, 0)));
    }
}

/// It is done with it.
pub fn list_ends() {
    let Some((kind, place, works, unknown)) = LIST.take() else { return };
    let mut found = found();
    let list = found.get_or_insert_default().lists.entry(kind).or_insert(List { first: place, last: place, ..List::default() });
    list.first = list.first.min(place);
    list.last = list.last.max(place);
    list.lists += 1;
    list.works += works;
    list.unknown += unknown;
}

/// Whether this thread's work is to be asked.
#[inline]
pub(crate) fn asks() -> bool {
    on() && LIST.get().is_some()
}

/// A draw or dispatch of `programs`, whose bindings are `known`.
pub(crate) fn work(programs: Programs, known: bool) {
    if let Some((kind, place, works, unknown)) = LIST.get() {
        LIST.set(Some((kind, place, works + 1, unknown + u64::from(!known))));
        if !known {
            *found().get_or_insert_default().unknown.entry((kind, programs.front, programs.pixel)).or_default() += 1;
        }
    }
}

/// `programs` read the view `span` in the way `how`: noted when it is one of
/// the watched buffers.
pub(crate) fn reads(programs: Programs, how: How, span: Span) {
    let Some(kind) = LIST.get().map(|list| list.0) else { return };
    let hit = hit(&WATCHED.read().unwrap_or_else(PoisonError::into_inner), span);
    let Some((name, offset)) = hit else { return };
    let mut found = found();
    let read = found.get_or_insert_default().reads.entry((kind, name, how, programs.front, programs.pixel)).or_default();
    *read = (read.0 + 1, offset);
}

/// Entry `entry` of a table got the view `span`.
pub(crate) fn stands(shared: bool, entry: u32, span: Span) {
    let hit = hit(&WATCHED.read().unwrap_or_else(PoisonError::into_inner), span);
    if let Some((name, _)) = hit {
        *found().get_or_insert_default().stands.entry((shared, name, entry)).or_default() += 1;
    }
}

fn hit(watched: &[Watched], span: Span) -> Option<(u32, u64)> {
    let one = watched.iter().find(|one| span.0 < one.span.1 && one.span.0 < span.1)?;
    Some((one.name, span.0.saturating_sub(one.span.0)))
}

fn rows(found: &Found, watched: &[Watched], heap: impl Iterator<Item = (u32, Span)>) -> String {
    let mut out = String::from("what\tkind\ta\tb\tc\td\te\tf\n");
    for one in watched {
        let _ = writeln!(out, "buffer\t-\t{}\t{:#x}\t{}", one.name, one.span.0, one.span.1 - one.span.0);
    }
    for (kind, list) in &found.lists {
        let _ = writeln!(out, "list\t{kind}\t{}\t{}\t{}\t{}\t{}", list.first, list.last, list.lists, list.works, list.unknown);
    }
    for ((kind, front, pixel), works) in &found.unknown {
        let _ = writeln!(out, "unknown\t{kind}\t{front:016x}\t{pixel:016x}\t{works}");
    }
    for (slot, span) in heap {
        if let Some((buffer, _)) = hit(watched, span) {
            let _ = writeln!(out, "heap\t{buffer}\t{slot}");
        }
    }
    for ((shared, buffer, entry), fills) in &found.stands {
        let _ = writeln!(out, "stands\t{}\t{buffer}\t{entry}\t{fills}", if *shared { "shared" } else { "own" });
    }
    for ((kind, buffer, how, front, pixel), (works, offset)) in &found.reads {
        let how = match how {
            How::Register => "register",
            How::Index => "index",
            How::Root => "root",
        };
        let _ = writeln!(out, "read\t{kind}\t{buffer}\t{how}\t{front:016x}\t{pixel:016x}\t{works}\t{offset}");
    }
    out
}

/// Starts the writer of `path`. Without the trial there is no file.
pub fn start(path: PathBuf) {
    if !on() {
        return;
    }
    let spawned = std::thread::Builder::new().name("rt-buffer-readers".into()).spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let text = found().as_ref().map(|found| rows(found, &WATCHED.read().unwrap_or_else(PoisonError::into_inner), seen_buffers::kept()));
            if let Some(text) = text
                && std::fs::write(&path, text).is_err()
            {
                return;
            }
        }
    });
    if let Err(error) = spawned {
        enginehook_contract::elog!(perf, warn, "readers of the ray tracing buffers not written: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_that_touches_a_watched_buffer_is_a_read_of_it() {
        let watched = [Watched { span: (0x1000, 0x2000), name: 3 }, Watched { span: (0x4000, 0x4100), name: 5 }];
        assert_eq!(hit(&watched, (0x1010, 0x1020)), Some((3, 0x10)));
        assert_eq!(hit(&watched, (0x0800, 0x1001)), Some((3, 0)));
        assert_eq!(hit(&watched, (0x2000, 0x4000)), None);
        assert_eq!(hit(&watched, (0x40FF, 0x9000)), Some((5, 0xFF)));
    }

    #[test]
    fn the_file_names_each_list_and_each_read() {
        let mut found = Found::default();
        found.lists.insert(36, List { first: 4, last: 6, lists: 2, works: 40, unknown: 1 });
        found.reads.insert((36, 3, How::Register, 0xab, 0xcd), (7, 16));
        found.stands.insert((true, 3, 17), 9);
        found.unknown.insert((36, 1, 2), 1);
        let watched = [Watched { span: (0x1000, 0x2000), name: 3 }];
        let text = rows(&found, &watched, [(70, (0x1000, 0x1100)), (71, (0x3000, 0x3100))].into_iter());
        let lines: Vec<_> = text.lines().skip(2).collect();
        assert_eq!(lines, ["list\t36\t4\t6\t2\t40\t1", "unknown\t36\t0000000000000001\t0000000000000002\t1", "heap\t3\t70", "stands\tshared\t3\t17\t9", "read\t36\t3\tregister\t00000000000000ab\t00000000000000cd\t7\t16"]);
    }
}
