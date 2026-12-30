//! Driver PSO compiles in flight: how many, since when, and the slow ones.
//!
//! Every one is a [`Compile`]:
//!
//! - a create of the title's ([`super::super::make::create`], [`Compile::title`]) and a variant
//!   made from its record ([`super::super::variant::variants`], [`Compile::variant`]) hold a place
//!   of the scheduler's ([`super::scheduler`]);
//! - the preparation's walk ([`super::precreate`], [`Compile::walk`]) holds none: it
//!   sizes its own threads.
//!
//! The driver answers a description its own cache holds without compiling, in
//! well under a millisecond: 100,000 of them come in a boot. So a create counts
//! as compiling, for the notice and the frame's records, only once it ran
//! [`LONG`], read by the overlay at present from the slot table, never by the
//! creating thread.
//!
//! A [`Compile`] holds:
//!
//! - one slot of a fixed table with its start time, so the stall report can
//!   name the backlog (`pipeline-compile-backlog in_flight=N oldest_ms=T`,
//!   registered as a [`enginehook_contract::pending`] source);
//! - the watchdog's [`enginehook_contract::progress::Busy`] guard (a compile
//!   is work in progress, never a stall);
//! - `pipeline/driver-overlap`: compiles in flight when one starts.
//!
//! One that takes [`SLOW`] or longer is logged once, with its path, kind, form,
//! stages, key and shader sizes: the follow-up list of slow pipelines. Outside a
//! walk a few of those of [`LONG`] or more are logged too ([`worth_a_line`]): the
//! driver was to answer them from its cache, and the key says which it did not.
//!
//! A create the process already holds ([`super::super::make::book`]) takes none of these.

use enginehook_telemetry::hitch::work;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use enginehook_contract::pending::{Source, register};
use enginehook_contract::progress::{self, Busy};
use enginehook_telemetry::{count, counters};

use super::super::make::driver_key::DriverKey;
use super::precreate::StageKey;
use super::super::{PixelForm, ShaderBytecode, ShaderContainer};

counters! {
    // The driver's creates (timed), by kind: a warm one is a short call that
    // reads the driver's own cache.
    pub DRIVER_GRAPHICS = "pipeline/driver-graphics";
    pub DRIVER_COMPUTE = "pipeline/driver-compute";
    // The stream-described ones (depth bounds, mesh).
    pub DRIVER_STREAM = "pipeline/driver-stream";
    // Creates in flight when one starts.
    pub DRIVER_OVERLAP = "pipeline/driver-overlap";
    // The mesh plan's stage build (probe, link, pixel), timed: it runs on
    // every create of a mesh pipeline the book does not hold.
    pub MESH_STAGES = "pipeline/mesh-stages";
}

/// Compiles listed with their start time. More in flight are counted but not
/// aged (the title runs a handful of creating threads).
const SLOTS: usize = 64;
/// A compile at least this long is logged with its sizes.
pub(in crate::pipeline) const SLOW: Duration = Duration::from_millis(1000);

/// Compiles running now, across every thread.
static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
/// Start of each listed compile in [`progress::now_ms`] + 1, with [`APART`]
/// when the title does not wait for it; 0 = free.
static STARTED: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
const APART: u64 = 1 << 63;
/// What each listed compile builds: the first 16 digits of its name and its
/// shader bytes, for the line of a refused one. Written before the slot counts
/// as anything but busy, read on that line only: one that ends meanwhile may
/// show with the next one's name.
static BUILDS: [[AtomicU64; 2]; SLOTS] = [const { [const { AtomicU64::new(0) }; 2] }; SLOTS];

/// What a compile builds, for the slow-compile line.
#[derive(Clone, Copy, Debug)]
pub(in crate::pipeline) struct Shape<'a> {
    pub(in crate::pipeline) kind: &'static str,
    /// DXIL bytes of the vertex (or mesh), pixel and geometry slots.
    pub(in crate::pipeline) bytes: [usize; 3],
    pub(in crate::pipeline) stages: Stages<'a>,
    /// Which form of the pipeline; `None`: the list does not say.
    pub(in crate::pipeline) form: Option<Form>,
}

/// The stages a compile builds, as its line names them.
#[derive(Clone, Copy, Debug)]
pub(in crate::pipeline) enum Stages<'a> {
    /// A plan's stages: the line has their ids in the shader catalog, taken
    /// only when it is written.
    Plan(&'a [ShaderBytecode<'a>]),
    /// The keys the pre-create list has: vertex, mesh or compute, then pixel
    /// and geometry. Their first digits, as `slow stage emit` names a stage;
    /// the list does not hold the catalog's ids.
    Keys([Option<&'a StageKey>; 3]),
}

/// The masked and the limited variant's marks; none: the base.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct Form {
    pub(in crate::pipeline) masked: bool,
    pub(in crate::pipeline) limited: bool,
}

impl From<PixelForm> for Form {
    fn from(form: PixelForm) -> Self {
        Form { masked: form.quad_mask, limited: form.mesh_limit }
    }
}

fn form_name(form: Option<Form>) -> &'static str {
    match form {
        None => "not known",
        Some(Form { masked: false, limited: false }) => "base",
        Some(Form { masked: true, limited: false }) => "masked",
        Some(Form { masked: false, limited: true }) => "limited",
        Some(Form { masked: true, limited: true }) => "limited masked",
    }
}

#[cold]
fn stages_text(stages: Stages<'_>) -> String {
    match stages {
        Stages::Plan(stages) => stages
            .iter()
            .map(|s| match s.container {
                ShaderContainer::HostDxil => format!("{:?}:ours", s.stage),
                _ => format!("{:?}:{:016x}", s.stage, crate::measure::gpu_trail::stage_id(s.bytes)),
            })
            .collect::<Vec<_>>()
            .join("+"),
        Stages::Keys(keys) => keys
            .iter()
            .zip(["front", "pixel", "geometry"])
            .filter_map(|(key, slot)| {
                key.map(|key| format!("{slot}-key:{}", key[..8].iter().map(|b| format!("{b:02x}")).collect::<String>()))
            })
            .collect::<Vec<_>>()
            .join("+"),
    }
}

impl Shape<'_> {
    /// Marks this thread's driver call as one for a pipeline of this kind (memory build).
    pub(in crate::pipeline) fn doing(&self) -> enginehook_telemetry::doing::Guard {
        enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::pipeline(self.kind))
    }
}

/// Who asked for a driver compile: shown apart in the notice (the walk has
/// a known total, the title's creates do not).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Origin {
    /// A create the title waits on, on its own thread.
    Title,
    /// The pre-create walk.
    Walk,
    /// A variant a draw asked for, on the worker pool; nothing waits for it
    /// ([`super::super::variant::variants`]).
    Variant,
    /// A listed record asked for ahead of the title ([`super::used_first`]).
    Ahead,
}

impl Origin {
    /// The one whose number is `of`, as [`super::super::measure::first_used`] keeps it.
    pub(in crate::pipeline) const fn of(of: u8) -> Self {
        match of {
            0 => Origin::Title,
            1 => Origin::Walk,
            2 => Origin::Variant,
            _ => Origin::Ahead,
        }
    }

    pub(in crate::pipeline) const fn label(self) -> &'static str {
        match self {
            Origin::Title => "create",
            Origin::Walk => "walk",
            Origin::Variant => "variant",
            Origin::Ahead => "ahead",
        }
    }
}

/// One driver compile in flight (see the module text).
pub(in crate::pipeline) struct Compile<'a> {
    slot: Option<usize>,
    since: Instant,
    shape: Shape<'a>,
    name: DriverKey,
    origin: Origin,
    refused: std::cell::Cell<bool>,
    _kept: enginehook_telemetry::hitch::Scope,
    _busy: Busy,
    _place: Option<super::scheduler::Place>,
}

impl<'a> Compile<'a> {
    /// A title create's: waits for a place.
    pub(in crate::pipeline) fn title(name: &DriverKey, shape: Shape<'a>) -> Self {
        Self::start(name, shape, Origin::Title, Some(super::scheduler::shared().place()))
    }

    /// The pre-create walk's compile: no place (the walk's threads already run
    /// under the title's, [`super::precreate::WALK_PRIORITY`]).
    pub(in crate::pipeline) fn walk(name: &DriverKey, shape: Shape<'a>) -> Self {
        Self::start(name, shape, Origin::Walk, None)
    }

    /// The compile of a record asked for ahead of the title, on the worker pool
    /// ([`super::used_first`]): waits for a place.
    pub(in crate::pipeline) fn ahead(name: &DriverKey, shape: Shape<'a>) -> Self {
        Self::start(name, shape, Origin::Ahead, Some(super::scheduler::shared().place()))
    }

    /// The compile of a variant made from its record: waits for a place.
    pub(in crate::pipeline) fn variant(name: &DriverKey, shape: Shape<'a>) -> Self {
        Self::start(name, shape, Origin::Variant, Some(super::scheduler::shared().place()))
    }

    fn start(name: &DriverKey, shape: Shape<'a>, origin: Origin, place: Option<super::scheduler::Place>) -> Self {
        let now = IN_FLIGHT.fetch_add(1, Relaxed) + 1;
        super::compile_progress::compile_started(origin);
        count!(DRIVER_OVERLAP, now);
        let _ = now;
        let stamp = (progress::now_ms() + 1) | if origin == Origin::Title { 0 } else { APART };
        let slot = STARTED.iter().position(|s| s.compare_exchange(0, stamp, Relaxed, Relaxed).is_ok());
        if let Some(slot) = slot {
            let [build, bytes] = &BUILDS[slot];
            build.store(short(name), Relaxed);
            bytes.store(shape.bytes.iter().sum::<usize>() as u64, Relaxed);
        }
        Self { slot, since: Instant::now(), shape, name: *name, origin, refused: std::cell::Cell::new(false), _kept: work("pipeline/compile", name.0 as u64), _busy: Busy::enter(), _place: place }
    }

    /// Asks the driver for the pipeline this compile is of, on the compile
    /// stack ([`super::compile_stack`]). A refusal is written out.
    pub(in crate::pipeline) fn create<T>(&self, call: impl FnOnce() -> windows::core::Result<T>) -> windows::core::Result<T> {
        let _doing = self.shape.doing();
        super::compile_stack::measured(call).map_err(|(error, stack)| {
            self.refused.set(true);
            refused(self, &error, stack);
            error
        })
    }
}

impl Drop for Compile<'_> {
    fn drop(&mut self) {
        if let Some(slot) = self.slot {
            STARTED[slot].store(0, Relaxed);
        }
        IN_FLIGHT.fetch_sub(1, Relaxed);
        let took = self.since.elapsed();
        super::compile_progress::compile_finished(self.origin, took);
        // The refusal's own line said it all: it is no compile that went through.
        if self.refused.get() {
            return;
        }
        note_done(took);
        if took >= LONG && self.origin != Origin::Walk {
            super::sessions::compiled(&self.name);
        }
        if took >= LONG {
            let bytes = self.shape.bytes.iter().sum::<usize>() as u64;
            super::super::measure::first_used::compiled(short(&self.name), bytes, took.as_millis() as u64, self.origin);
        }
        // The measuring build names each compile on a creating thread; the
        // walk's only past `SLOW`.
        if self.origin == Origin::Title && cfg!(feature = "telemetry") {
            // Most of the load burst's creates are answered by the driver's own
            // cache in under 1 ms.
            let quick = took < LONG;
            let nth = if quick { QUICK.fetch_add(1, Relaxed) + 1 } else { 0 };
            if !quick || worth_a_line(nth) {
                title_line(self.origin.label(), &self.shape, &self.name, took, nth);
            }
        } else if took >= SLOW || (took >= LONG && self.origin != Origin::Walk && worth_a_line(NAMED_LONG.fetch_add(1, Relaxed) + 1)) {
            slow(self.origin.label(), &self.shape, &self.name, took);
        }
    }
}

/// Compiles of [`LONG`] or more outside a walk so far: the title's creates and
/// the variants a draw asked for. A few of them are named ([`worth_a_line`]).
static NAMED_LONG: AtomicU64 = AtomicU64::new(0);

/// A create that ran this long compiled in the driver; a shorter one the driver
/// answered from its own cache (well under a millisecond) or as good as. It
/// counts in the notice while it runs past this and as done when it ends.
pub(in crate::pipeline) const LONG: Duration = Duration::from_millis(25);
const LONG_MS: u64 = LONG.as_millis() as u64;

/// Creates that ran [`LONG`] or longer in the driver.
static DONE: AtomicU64 = AtomicU64::new(0);
/// The longest of them since [`take_longest_compile_ms`].
static LONGEST_MS: AtomicU64 = AtomicU64::new(0);

fn note_done(took: Duration) {
    if took >= LONG {
        LONGEST_MS.fetch_max(took.as_millis() as u64, Relaxed);
        DONE.fetch_add(1, Relaxed);
    }
}

/// How many compiles ended so far ([`DONE`]).
#[inline]
pub(crate) fn compiles_done() -> u64 {
    DONE.load(Relaxed)
}

/// The longest compile that ended since the last call, in ms (0: none).
pub(crate) fn take_longest_compile_ms() -> u64 {
    LONGEST_MS.swap(0, Relaxed)
}

/// Whether the driver compiles now ([`LONG`]).
#[inline]
pub(crate) fn compiling_now() -> bool {
    let (title, apart, _) = running_long();
    title + apart != 0
}

/// Whether a create the title waits for compiles in the driver now ([`LONG`]).
#[inline]
pub(in crate::pipeline) fn title_compiling() -> bool {
    running_long().0 != 0
}

/// Title creates shorter than [`LONG`] so far (measuring build).
static QUICK: AtomicU64 = AtomicU64::new(0);

/// Whether the `nth` of an event that can come 100,000 times in a boot is
/// written out: the first 8, then each time the total doubles.
pub(in crate::pipeline) const fn worth_a_line(nth: u64) -> bool {
    nth <= 8 || nth.is_power_of_two()
}

/// One title create the driver was asked for: its path, kind, key, time,
/// thread and run time; `quick`: which of the quick ones it is
/// ([`worth_a_line`]), 0 for a real compile. Measuring build only.
#[cold]
fn title_line(via: &'static str, shape: &Shape<'_>, name: &DriverKey, took: Duration, quick: u64) {
    let [vs, ps, gs] = shape.bytes;
    // SAFETY: no arguments; reads the calling thread's id.
    let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    tracing::info!(
        via,
        kind = shape.kind,
        key = %name,
        ms = took.as_millis() as u64,
        quick,
        tid,
        t_ms = progress::now_ms(),
        vs_or_ms_bytes = vs,
        ps_bytes = ps,
        gs_bytes = gs,
        form = form_name(shape.form),
        stages = %stages_text(shape.stages),
        "pipeline: title driver compile"
    );
}

#[cold]
fn slow(via: &'static str, shape: &Shape<'_>, name: &DriverKey, took: Duration) {
    let [vs, ps, gs] = shape.bytes;
    tracing::info!(
        via,
        kind = shape.kind,
        key = %name,
        ms = took.as_millis() as u64,
        vs_or_ms_bytes = vs,
        ps_bytes = ps,
        gs_bytes = gs,
        form = form_name(shape.form),
        stages = %stages_text(shape.stages),
        "pipeline: slow driver compile"
    );
}

/// Refused compiles of the walk and the variants written out per run; the rest
/// only count. A title create's is always written: the stop follows it.
const REFUSED_LINES: u64 = 32;
static REFUSED: AtomicU64 = AtomicU64::new(0);
/// The most other compiles named on the line of a refused one, oldest first.
const OTHERS: usize = 16;

/// A driver compile the driver refused. The walk skips the entry and a title
/// create stops by name, so this line is what tells the causes apart:
///
/// - `nth` 1, after a while of compiling (`ms`), with little of the stack used:
///   the compiler does not take this program;
/// - `stack_used_kib` near `stack_kib`: it ran out of stack;
/// - a later `nth`, or one refused at once: the compiler may be broken since
///   the first, which is the one to look at;
/// - `others`, the compiles running beside it: `name:bytes:ms`.
#[cold]
fn refused(compile: &Compile<'_>, error: &windows::core::Error, stack: super::compile_stack::Stack) {
    let nth = REFUSED.fetch_add(1, Relaxed) + 1;
    if nth > REFUSED_LINES && compile.origin != Origin::Title {
        return;
    }
    let [vs, ps, gs] = compile.shape.bytes;
    let (in_flight, oldest) = backlog();
    tracing::warn!(
        via = compile.origin.label(),
        kind = compile.shape.kind,
        key = %compile.name,
        hr = format_args!("{:#010x}", error.code().0 as u32),
        nth,
        ms = compile.since.elapsed().as_millis() as u64,
        stack_used_kib = stack.used >> 10,
        stack_kib = stack.reserved >> 10,
        vs_or_ms_bytes = vs,
        ps_bytes = ps,
        gs_bytes = gs,
        in_flight,
        oldest_ms = oldest,
        others = %others(compile.slot),
        "pipeline: the driver refused a pipeline"
    );
}

/// The first 16 digits of a key, as its lines show it.
fn short(name: &DriverKey) -> u64 {
    (name.0 >> 64) as u64
}

/// The listed compiles running now, for the removal report.
pub(in crate::pipeline) fn running() -> String {
    others(None)
}

/// The listed compiles but `own`, oldest first, as `name:bytes:ms`.
fn others(own: Option<usize>) -> String {
    let now = progress::now_ms() + 1;
    let mut running: Vec<(u64, usize)> =
        STARTED.iter().enumerate().map(|(slot, s)| (s.load(Relaxed) & !APART, slot)).filter(|&(t, slot)| t != 0 && Some(slot) != own).collect();
    running.sort_unstable();
    let named = running.iter().take(OTHERS).map(|&(t, slot)| {
        let [build, bytes] = &BUILDS[slot];
        format!("{:016x}:{}:{}", build.load(Relaxed), bytes.load(Relaxed), now.saturating_sub(t))
    });
    named.collect::<Vec<_>>().join(",")
}

/// Creates running past [`LONG`] now, `(title, apart)`, and the age of the
/// oldest in ms. Free while none runs (one relaxed load).
pub(in crate::pipeline) fn running_long() -> (u64, u64, u64) {
    if IN_FLIGHT.load(Relaxed) == 0 {
        return (0, 0, 0);
    }
    running_long_at(progress::now_ms() + 1)
}

fn running_long_at(now: u64) -> (u64, u64, u64) {
    let (mut title, mut apart, mut oldest) = (0, 0, 0);
    for stamp in STARTED.iter().map(|s| s.load(Relaxed)).filter(|&t| t != 0) {
        let age = now.saturating_sub(stamp & !APART);
        if age < LONG_MS {
            continue;
        }
        if stamp & APART != 0 { apart += 1 } else { title += 1 }
        oldest = oldest.max(age);
    }
    (title, apart, oldest)
}

/// Compiles in flight and the age of the oldest listed one, in ms.
pub(in crate::pipeline) fn backlog() -> (u64, u64) {
    let now = progress::now_ms() + 1;
    let oldest = STARTED
        .iter()
        .map(|s| s.load(Relaxed))
        .filter(|&t| t != 0)
        .map(|t| now.saturating_sub(t & !APART))
        .max()
        .unwrap_or(0);
    (IN_FLIGHT.load(Relaxed), oldest)
}

/// A compile is work in progress, not work the title waits on to land: the
/// source adds nothing to the pending total (it never makes a stall), it only
/// names the backlog in the report.
fn pending_count() -> u64 {
    0
}

fn render(lead: &str, out: &mut String) {
    use std::fmt::Write;
    let (in_flight, oldest) = backlog();
    let (title, apart, _) = running_long();
    let _ = writeln!(
        out,
        "{lead}pipeline-compile-backlog in_flight={in_flight} oldest_ms={oldest} \
         title_long={title} other_long={apart}"
    );
}

/// Registers the backlog with the stall report. Called once at the disk
/// tier's install; a second call changes nothing.
pub(in crate::pipeline) fn register_backlog() {
    register(Source { name: "pso-compile", count: pending_count, render });
    #[cfg(all(feature = "telemetry", windows))]
    enginehook_telemetry::stall::set_note(stall_note);
}

/// The backlog in a stall sample's `note` column (`stalls.tsv`): compiles in
/// flight, the oldest one's age, and those past [`LONG`] (the title's, the
/// others). Atomics only: the stall watchdog calls it while
/// the title's threads may hold any lock.
#[cfg_attr(not(all(feature = "telemetry", windows)), allow(dead_code))]
pub(in crate::pipeline) fn stall_note(out: &mut String) {
    use std::fmt::Write;
    let (in_flight, oldest) = backlog();
    let (title, apart, _) = running_long();
    let _ = write!(
        out,
        "pso in_flight={in_flight} oldest_ms={oldest} title_long={title} other_long={apart}"
    );
}

#[cfg(test)]
#[path = "tests/compiling.rs"]
mod tests;
