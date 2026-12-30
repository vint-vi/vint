//! Diagnostics build only: whether work that traces a top-level structure is
//! ever submitted before the structure's first build.
//!
//! A structure nobody built holds undefined bytes: a ray query into it may
//! read anywhere. The title binds a scene by whether it has entities, not by
//! whether it was built, so its code alone does not give the order.
//!
//! A list notes, in the order it records them, its top-level builds and the
//! work of programs with ray queries ([`Step`]). They are judged when the
//! list is submitted: a list recorded first may be submitted last. What is
//! known of each structure ([`Watch`]) lies in the index of the structures
//! itself ([`Structures`]). Three lines come of it:
//! - the first build of each structure, with its frame;
//! - work submitted before it, once for each program ([`NAMED`] at most);
//! - [`FRAMES`] frames after the first build, how much work traced the
//!   structure before it and since. Then nothing more is noted for it.
//!
//! Not seen: whether a queue waited for the build another queue made (the
//! last line names the queues); an entry a program never reads (a program
//! that works its index out is taken to read every structure of its tables);
//! programs whose code is not to be had (counted in the last line).
//!
//! Nothing is changed or stopped. With no structure watched, work and submit
//! cost one load each.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::descriptor::identity;
use crate::descriptor::view_word::VIEW_RTAS;
use crate::measure::gpu_trail::{self, Programs};

/// Programs named for one structure.
pub const NAMED: usize = 8;
/// Presented frames after its first build that a structure is watched for.
pub const FRAMES: u64 = 120;
/// Most descriptors of one of the title's tables (`descriptor/fill.rs`).
const TABLE: u32 = 1024;
/// Views of structures a thread filled last.
const FILLS: usize = 256;

/// One submission: the queue's clock (0: the direct queue), its value there
/// and the frames presented before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sent {
    pub queue: usize,
    pub value: u64,
    pub frame: u64,
}

/// What was seen of one top-level structure; it lies beside its content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Watch {
    built: Option<Sent>,
    early: u32,
    named: [Option<Programs>; NAMED],
    after: u32,
    first_after: Option<Sent>,
    /// The queues that traced it after the build, one bit each.
    queues: u32,
    done: bool,
}

impl Watch {
    /// A build was submitted; whether it is the first.
    pub fn built(&mut self, at: Sent) -> bool {
        let first = self.built.is_none();
        self.built.get_or_insert(at);
        first
    }

    /// Work of `programs` that traces it was submitted; whether that came
    /// before the first build and is to be named.
    pub fn traced(&mut self, programs: Programs, at: Sent) -> bool {
        if self.built.is_some() {
            self.after = self.after.saturating_add(1);
            self.first_after.get_or_insert(at);
            self.queues |= 1 << at.queue.min(31);
            return false;
        }
        self.early = self.early.saturating_add(1);
        if self.named.contains(&Some(programs)) {
            return false;
        }
        let free = self.named.iter_mut().find(|named| named.is_none());
        free.map(|named| *named = Some(programs)).is_some()
    }

    /// The watch as it ends, once: [`FRAMES`] frames after the first build.
    pub fn ended(&mut self, frame: u64) -> Option<Self> {
        let due = !self.done && self.built.is_some_and(|at| frame >= at.frame + FRAMES);
        self.done |= due;
        due.then_some(*self)
    }

    pub fn is_built(&self) -> bool {
        self.built.is_some()
    }

    pub fn is_open(&self) -> bool {
        !self.done
    }
}

/// How far the first build of a structure is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirstBuild {
    NotRecorded,
    /// On a list that was not submitted yet.
    Recorded,
    Submitted,
}

/// The index of the top-level structures, which keeps a [`Watch`] of each.
pub trait Structures: Sync {
    /// The frames presented so far.
    fn frame(&self) -> u64;
    /// `None`: no top-level structure starts at `va`.
    fn first_build(&self, va: u64) -> Option<FirstBuild>;
    /// [`Watch::built`] of the structure at `va`.
    fn built(&self, va: u64, at: Sent) -> bool;
    /// [`Watch::traced`] of the structure at `va`.
    fn traced(&self, va: u64, programs: Programs, at: Sent) -> bool;
    /// The watches that end at `frame`, and whether one is still open.
    fn ended(&self, frame: u64) -> (Vec<(u64, Watch)>, bool);
}

/// A table bound for traced work: its first slot, and the entry the program
/// names (`None`: it works the entry out).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Table {
    pub first: u32,
    pub entry: Option<u32>,
}

/// Work of a program with ray queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Traced {
    /// The title's pass marker it was recorded under.
    pub marker: u32,
    pub programs: Programs,
    pub work: &'static str,
    pub tables: Vec<Table>,
    /// The structures known when it was recorded: root views, and views this
    /// thread filled into its tables.
    pub structures: Vec<u64>,
}

/// What a list recorded, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Built(u64),
    Traced(Traced),
}

/// The steps of one list's recording.
pub(crate) struct Notes(Mutex<Vec<Step>>);

impl Notes {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    pub(crate) fn push(&self, step: Step) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(step);
    }

    pub(crate) fn take(&self) -> Vec<Step> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Where the build is that work came before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Build {
    LaterInThisList,
    LaterInThisSubmission,
    OnAListNotSubmitted,
    NotRecorded,
}

#[derive(Debug, PartialEq, Eq)]
enum Found<'a> {
    First { va: u64, early: bool },
    Early { va: u64, traced: &'a Traced, build: Build },
}

static STRUCTURES: OnceLock<&'static dyn Structures> = OnceLock::new();
static OPEN: AtomicBool = AtomicBool::new(false);
/// Work whose programs could not be read while a structure was watched.
static UNREAD: AtomicU64 = AtomicU64::new(0);

/// A view of a structure in a table a thread filled.
#[derive(Clone, Copy)]
struct Fill {
    table: u32,
    slot: u32,
    va: u64,
    frame: u64,
}

thread_local! {
    static FILLED: RefCell<Vec<Fill>> = const { RefCell::new(Vec::new()) };
}

/// A structure was published in `structures`: it is watched from now on.
pub fn watch(structures: &'static dyn Structures) {
    let _ = STRUCTURES.set(structures);
    OPEN.store(true, Relaxed);
}

/// Whether a structure is watched.
#[inline]
pub(crate) fn is_open() -> bool {
    OPEN.load(Relaxed)
}

fn frame() -> u64 {
    STRUCTURES.get().map_or(0, |structures| structures.frame())
}

/// Work whose programs could not be read was recorded.
pub(crate) fn unread() {
    UNREAD.fetch_add(1, Relaxed);
}

/// This thread filled the table at slot `table` with the structures `views`
/// (slot, address). Such a table is in the visible heap only, which the CPU
/// does not read back.
pub(crate) fn filled(table: u32, views: &[(u32, u64)]) {
    if !is_open() {
        return;
    }
    FILLED.with_borrow_mut(|fills| {
        fills.retain(|fill| fill.table != table);
        if views.is_empty() {
            return;
        }
        let frame = frame();
        let over = (fills.len() + views.len()).saturating_sub(FILLS).min(fills.len());
        fills.drain(..over);
        fills.extend(views.iter().map(|&(slot, va)| Fill { table, slot, va, frame }));
    });
}

/// The structures this thread filled into `table` for this frame's lists: the
/// title uses a table's memory again some frames later.
pub(crate) fn filled_in(table: Table) -> Vec<u64> {
    let frame = frame();
    FILLED.with_borrow(|fills| {
        let of = |fill: &&Fill| {
            fill.table == table.first && fill.frame + 1 >= frame && table.entry.is_none_or(|entry| fill.slot == table.first + entry)
        };
        fills.iter().filter(of).map(|fill| fill.va).collect()
    })
}

/// The structures `table` holds in the CPU-only heap: views the title placed
/// itself and its shared tables.
fn placed(table: Table) -> Vec<u64> {
    let Some(words) = identity::get().map(|heap| heap.staging_words()) else { return Vec::new() };
    let slots = match table.entry {
        Some(entry) => table.first.saturating_add(entry)..table.first.saturating_add(entry + 1),
        None => table.first..table.first.saturating_add(TABLE),
    };
    let inside = slots.start.min(words.len())..slots.end.min(words.len());
    inside.filter(|&slot| words.get(slot) == VIEW_RTAS).map(|slot| words.address(slot)).collect()
}

/// Goes through the lists of one submission in the order they execute.
fn judge<'a>(lists: &'a [Vec<Step>], at: Sent, book: &dyn Structures, placed: &dyn Fn(Table) -> Vec<u64>) -> Vec<Found<'a>> {
    let mut found = Vec::new();
    let mut early = Vec::new();
    for (l, list) in lists.iter().enumerate() {
        for (s, step) in list.iter().enumerate() {
            let traced = match step {
                Step::Built(va) => {
                    if book.built(*va, at) {
                        found.push(Found::First { va: *va, early: early.contains(va) });
                    }
                    continue;
                }
                Step::Traced(traced) => traced,
            };
            let mut structures = traced.structures.clone();
            structures.extend(traced.tables.iter().flat_map(|table| placed(*table)));
            structures.sort_unstable();
            structures.dedup();
            for va in structures {
                let Some(build) = book.first_build(va) else { continue };
                if !book.traced(va, traced.programs, at) {
                    continue;
                }
                let builds = |steps: &[Step]| steps.contains(&Step::Built(va));
                let build = if builds(&list[s + 1..]) {
                    Build::LaterInThisList
                } else if lists[l + 1..].iter().any(|later| builds(later)) {
                    Build::LaterInThisSubmission
                } else if build == FirstBuild::NotRecorded {
                    Build::NotRecorded
                } else {
                    Build::OnAListNotSubmitted
                };
                early.push(va);
                found.push(Found::Early { va, traced, build });
            }
        }
    }
    found
}

fn queue_name(clock: usize) -> String {
    if clock == 0 { "direct".to_owned() } else { format!("compute-{clock}") }
}

/// The lists whose steps `steps` takes were submitted together, in this
/// order, with `value` on the queue clock `clock`.
pub(crate) fn submitted(clock: usize, value: u64, steps: impl FnOnce() -> Vec<Vec<Step>>) {
    if !is_open() {
        return;
    }
    let Some(&book) = STRUCTURES.get() else { return };
    let at = Sent { queue: clock, value, frame: book.frame() };
    let queue = queue_name(clock);
    for found in judge(&steps(), at, book, &placed) {
        match found {
            Found::First { va, early } => tracing::info!(
                structure = format_args!("{va:#x}"),
                queue,
                value,
                frame = at.frame,
                traced_before_in_this_submission = early,
                "first build of a top-level structure submitted"
            ),
            Found::Early { va, traced, build } => {
                let (mut pass, mut programs) = (String::new(), String::new());
                gpu_trail::write_pass(&mut pass, traced.marker);
                traced.programs.write(&mut programs);
                tracing::error!(
                    structure = format_args!("{va:#x}"),
                    pass,
                    work = traced.work,
                    programs,
                    queue,
                    value,
                    frame = at.frame,
                    build = ?build,
                    "work that traces a top-level structure submitted before its first build"
                );
            }
        }
    }
    let (ended, open) = book.ended(at.frame);
    for (va, watch) in ended {
        report(va, &watch);
    }
    if !open {
        OPEN.store(false, Relaxed);
        // A structure published since the answer opened the watch before the
        // store above, or will after it.
        if book.ended(at.frame).1 {
            OPEN.store(true, Relaxed);
        }
    }
}

fn report(va: u64, watch: &Watch) {
    let queues = (0..32).filter(|queue| watch.queues & 1 << queue != 0).map(queue_name).collect::<Vec<_>>().join(",");
    tracing::info!(
        structure = format_args!("{va:#x}"),
        built_frame = watch.built.map_or(0, |at| at.frame),
        built_queue = watch.built.map_or_else(String::new, |at| queue_name(at.queue)),
        work_before = watch.early,
        work_after = watch.after,
        first_after_frame = watch.first_after.map_or(0, |at| at.frame),
        queues_after = queues,
        programs_not_read = UNREAD.load(Relaxed),
        "work that traced a top-level structure, before and in the {FRAMES} frames after its first build"
    );
}

#[cfg(test)]
mod tests;
