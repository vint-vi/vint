//! Measuring build only: the first use of each driver pipeline, what the title
//! had said about it before, and what loading it shortly before use would have
//! done (`pipeline-first-use.tsv`, `pipeline-placements.tsv`).
//!
//! Three facts are noted, each with one push under a short lock:
//!
//! - [`created`]: a create slot answered an object, with the title's program of
//!   the pipeline ([`program`]) and its fixed states;
//! - [`placed`]: the title placed a streamed shader, which names its effect and so
//!   the programs of its passes (the adapter's `effect_placement`);
//! - [`bound`]: the first bind of an object, or of its masked variant. The bind
//!   path tests the object's own flag, as it did for the count of first binds.
//!
//! A thread of ours takes the notes, replays them ([`policy`]) and rewrites both
//! tables. Nothing reads them to decide anything.

mod policy;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use enginehook_telemetry::{count, counters, roles::Role};
use windows::core::Interface;

use super::super::{GraphicsPipelinePlan, PipelineObject, ShaderStage};
use policy::{Load, Outcome, Replay};

counters! {
    // First binds noted, of an object or of its masked variant.
    pub NOTED = "pipeline/first-use-noted";
    // Shaders of streamed objects the title placed.
    pub PLACEMENTS = "pipeline/effect-placements";
    // Placements of an effect no placement had named before; units: its programs.
    pub EFFECTS = "pipeline/effect-first-placements";
}

type Fast = foldhash::fast::RandomState;

/// How often the notes are taken.
const TAKE: Duration = Duration::from_secs(1);
/// Takes between two writes of the tables.
const WRITE_EVERY: u32 = 10;
/// The names of the pipelines any measured session used, 16 bytes each.
const SEEN_FILE: &str = "pipeline-first-use-seen.bin";

/// What a create asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) enum Shape {
    #[default]
    Compute,
    /// With a vertex stage.
    Vertex,
    Mesh,
}

/// The fixed states a row of the interface set differs by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct States {
    /// Colour formats, 0 past the last target.
    colors: [u8; 8],
    depth_format: u8,
    /// Target 0: enabled, source, destination, operation, the same three for
    /// alpha, write mask.
    blend: [u8; 8],
    /// Depth test, depth write, comparison, stencil.
    depth: [u8; 4],
}

impl States {
    fn of(plan: &GraphicsPipelinePlan<'_>) -> Self {
        let mut colors = [0; 8];
        for (to, from) in colors.iter_mut().zip(&plan.render_target_formats[..(plan.num_render_targets as usize).min(8)]) {
            *to = from.0 as u8;
        }
        let b = &plan.blend_state.RenderTarget[0];
        let d = &plan.depth_stencil_state;
        Self {
            colors,
            depth_format: plan.dsv_format.0 as u8,
            blend: [
                u8::from(b.BlendEnable.as_bool()),
                b.SrcBlend.0 as u8,
                b.DestBlend.0 as u8,
                b.BlendOp.0 as u8,
                b.SrcBlendAlpha.0 as u8,
                b.DestBlendAlpha.0 as u8,
                b.BlendOpAlpha.0 as u8,
                b.RenderTargetWriteMask,
            ],
            depth: [
                u8::from(d.DepthEnable.as_bool()),
                d.DepthWriteMask.0 as u8,
                d.DepthFunc.0 as u8,
                u8::from(d.StencilEnable.as_bool()),
            ],
        }
    }

    /// One colour target, RGBA8: the rows the interface keeps loaded.
    fn rgba8(&self) -> bool {
        const RGBA8_UNORM: u8 = 28;
        self.colors == [RGBA8_UNORM, 0, 0, 0, 0, 0, 0, 0]
    }
}

/// A driver pipeline the title was given.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::pipeline) struct Create {
    at: u64,
    host: usize,
    /// The title's program object; 0 for compute.
    program: usize,
    shape: Shape,
    states: States,
    /// The stages as the other tables name them.
    front: u64,
    pixel: u64,
    /// The hash of the create's inputs, the same in every session; 0: none.
    name: u128,
    /// Made while frames are shown: a draw waits for it.
    in_play: bool,
}

/// The first placement of an effect.
#[derive(Clone, Debug, Default)]
pub(in crate::pipeline) struct Placement {
    at: u64,
    /// The hash the placed file names the effect by.
    effect: u32,
    programs: Vec<usize>,
    in_play: bool,
}

/// What a first bind bound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Form {
    #[default]
    Plain,
    /// The plain one under a partial quad mask: the draw may take the masked
    /// one instead.
    UnderMask,
    Masked,
}

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::pipeline) struct Use {
    at: u64,
    frame: u64,
    /// The object's plain pipeline, and the one bound.
    base: usize,
    host: usize,
    form: Form,
    role: Option<Role>,
    tid: u32,
    in_play: bool,
}

enum Note {
    Create(Create),
    Placement(Placement),
    Use(Use),
}

static NOTES: Mutex<Vec<Note>> = Mutex::new(Vec::new());
static OUT: OnceLock<Out> = OnceLock::new();

struct Out {
    dir: PathBuf,
    book: Mutex<Book>,
}

thread_local! {
    /// The program of the create decision this thread is in.
    static PROGRAM: Cell<usize> = const { Cell::new(0) };
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Microseconds since the first note.
fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

fn note(note: Note) {
    // Without a folder nobody takes the notes.
    if OUT.get().is_some() {
        lock(&NOTES).push(note);
    }
}

/// Runs `f`, the title's decision to create a pipeline of its program object
/// `program`: the creates inside are filed under it.
pub fn program<R>(program: usize, f: impl FnOnce() -> R) -> R {
    let before = PROGRAM.replace(program);
    let result = f();
    PROGRAM.set(before);
    result
}

/// A create slot made `object`, from `plan` (`None`: a compute pipeline);
/// `inputs` names it.
pub(crate) fn created(object: &PipelineObject, plan: Option<&GraphicsPipelinePlan<'_>>, inputs: Option<u128>) {
    let mesh = plan.is_some_and(|plan| plan.stages.iter().any(|stage| stage.stage == ShaderStage::Mesh));
    note(Note::Create(Create {
        at: now(),
        host: object.host().as_raw() as usize,
        program: if plan.is_some() { PROGRAM.get() } else { 0 },
        shape: match plan {
            None => Shape::Compute,
            Some(_) if mesh => Shape::Mesh,
            Some(_) => Shape::Vertex,
        },
        states: plan.map(States::of).unwrap_or_default(),
        front: object.programs.front,
        pixel: object.programs.pixel,
        name: inputs.unwrap_or(0),
        in_play: super::super::in_play(),
    }));
}

/// The title placed a shader of the effect at `effect`, named `hash` in the
/// file. `programs` reads the programs of its passes; it runs at the first
/// placement of each effect only.
pub fn placed(effect: usize, hash: u32, programs: impl FnOnce() -> Vec<usize>) {
    static KNOWN: Mutex<Option<HashSet<usize, Fast>>> = Mutex::new(None);
    count!(PLACEMENTS);
    if !lock(&KNOWN).get_or_insert_default().insert(effect) {
        return;
    }
    let programs = programs();
    count!(EFFECTS, programs.len());
    note(Note::Placement(Placement { at: now(), effect: hash, programs, in_play: super::super::in_play() }));
}

/// The first bind of `object` in `form`; `host` is the pipeline bound.
#[cold]
#[inline(never)]
pub(crate) fn bound(object: &PipelineObject, host: usize, form: Form) {
    count!(NOTED);
    // SAFETY: no arguments, no memory of ours.
    let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
    note(Note::Use(Use {
        at: now(),
        frame: enginehook_telemetry::frame_times::frame_index(),
        base: object.host().as_raw() as usize,
        host,
        form,
        role: Some(enginehook_telemetry::roles::current()),
        tid,
        in_play: super::super::in_play(),
    }));
}

/// Every note so far, each driver pipeline once.
#[derive(Default)]
pub(in crate::pipeline) struct Book {
    creates: Vec<Create>,
    by_host: HashMap<usize, u32, Fast>,
    /// The pipelines of each program of the title.
    by_program: HashMap<usize, Vec<u32>, Fast>,
    placements: Vec<Placement>,
    uses: Vec<Use>,
    used: HashSet<usize, Fast>,
    /// The names earlier sessions used.
    seen: HashSet<u128, Fast>,
}

impl Book {
    fn add(&mut self, note: Note) {
        match note {
            Note::Create(create) => {
                let next = self.creates.len() as u32;
                let at = *self.by_host.entry(create.host).or_insert(next);
                if at == next {
                    self.creates.push(create);
                }
                if create.program != 0 {
                    let of = self.by_program.entry(create.program).or_default();
                    // An answered repeat may name its pipeline for another program.
                    if at == next || !of.contains(&at) {
                        of.push(at);
                    }
                }
            }
            Note::Placement(placement) => self.placements.push(placement),
            Note::Use(used) => {
                if self.used.insert(used.host) {
                    self.uses.push(used);
                }
            }
        }
    }

    /// The name of what `used` bound, the same in every session.
    fn name(&self, used: &Use) -> Option<u128> {
        let create = &self.creates[*self.by_host.get(&used.base)? as usize];
        // The masked variant has no name of its own here.
        (create.name != 0).then_some(if used.form == Form::Masked { !create.name } else { create.name })
    }
}

/// Reads the names in the file at `path`; a missing one is a first session.
fn read_seen(path: &Path) -> HashSet<u128, Fast> {
    let bytes = std::fs::read(path).unwrap_or_default();
    bytes.as_chunks::<16>().0.iter().map(|name| u128::from_le_bytes(*name)).collect()
}

/// Starts the notes; both tables go to `dir`.
pub fn start(dir: &Path) {
    let book = Book { seen: read_seen(&dir.join(SEEN_FILE)), ..Book::default() };
    if OUT.set(Out { dir: dir.to_path_buf(), book: Mutex::new(book) }).is_err() {
        return;
    }
    now();
    let writer = std::thread::Builder::new().name("telemetry-first-use".into()).spawn(|| {
        let mut changed = false;
        for turn in 1u32.. {
            std::thread::sleep(TAKE);
            let Some(out) = OUT.get() else { return };
            let mut book = lock(&out.book);
            changed |= take(&mut book);
            if changed && turn.is_multiple_of(WRITE_EVERY) {
                write(&out.dir, &book);
                changed = false;
            }
        }
    });
    if let Err(error) = writer {
        enginehook_contract::elog!(perf, warn, "pipeline-first-use.tsv not started: {error}");
    }
}

/// At the title's end. Skipped while the writer holds them, which then writes
/// them itself.
pub fn flush() {
    if let Some(out) = OUT.get()
        && let Ok(mut book) = out.book.try_lock()
    {
        take(&mut book);
        write(&out.dir, &book);
    }
}

/// Moves the notes into `book`; whether there were any.
fn take(book: &mut Book) -> bool {
    let room = Vec::with_capacity(4096);
    let notes = std::mem::replace(&mut *lock(&NOTES), room);
    let any = !notes.is_empty();
    notes.into_iter().for_each(|note| book.add(note));
    any
}

fn write(dir: &Path, book: &Book) {
    let typical = policy::replay(book, &Load::TYPICAL);
    let slow = policy::replay(book, &Load::SLOW);
    let mut names: Vec<u8> = book.seen.iter().flat_map(|name| name.to_le_bytes()).collect();
    let new: HashSet<u128, Fast> = book.uses.iter().filter_map(|u| book.name(u)).filter(|name| !book.seen.contains(name)).collect();
    names.extend(new.iter().flat_map(|name| name.to_le_bytes()));
    let files = [
        ("pipeline-first-use.tsv", uses_table(book, &typical, &slow).into_bytes()),
        ("pipeline-placements.tsv", placements_table(book, &typical, &slow).into_bytes()),
        (SEEN_FILE, names),
    ];
    for (name, bytes) in files {
        // Beside and renamed over: a kill leaves the last whole file.
        let part = dir.join(format!("{name}.part"));
        if std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, dir.join(name))).is_err() {
            enginehook_telemetry::once! {
                enginehook_contract::elog!(perf, warn, "a pipeline first-use table was not written");
            }
        }
    }
}

fn ms(us: u64) -> f64 {
    us as f64 / 1e3
}

/// Milliseconds, or an empty cell.
fn cell(us: Option<u64>) -> String {
    us.map_or(String::new(), |us| format!("{:.3}", ms(us)))
}

/// Per frame its first uses; per frame and thread the time its waits add up to.
fn frames(book: &Book, outcomes: &[Outcome]) -> (HashMap<u64, u32, Fast>, HashMap<(u64, u32), u64, Fast>) {
    let (mut uses, mut waits) = (HashMap::<_, _, Fast>::default(), HashMap::<_, _, Fast>::default());
    for (used, outcome) in book.uses.iter().zip(outcomes) {
        *uses.entry(used.frame).or_default() += 1;
        *waits.entry((used.frame, used.tid)).or_default() += outcome.wait;
    }
    (uses, waits)
}

fn uses_table(book: &Book, typical: &Replay, slow: &Replay) -> String {
    let mut out = String::from(
        "at_ms\tframe\tin_play\tkind\tform\trole\tthread\tfront\tpixel\teffect\tcreated_before_ms\tplaced_before_ms\tseen_before\tuses_in_frame\tpolicy\tlead_ms\twait_ms\tthread_frame_wait_ms\tpolicy_slow\twait_slow_ms\tthread_frame_wait_slow_ms\tcolors\tdepth_format\tblend\tdepth\n",
    );
    let (count, waits) = frames(book, &typical.uses);
    let (_, slow_waits) = frames(book, &slow.uses);
    for ((used, t), s) in book.uses.iter().zip(&typical.uses).zip(&slow.uses) {
        let create = book.by_host.get(&used.base).map(|at| book.creates[*at as usize]).unwrap_or_default();
        let seen = book.name(used).map_or("unknown", |name| if book.seen.contains(&name) { "1" } else { "0" });
        let thread = (used.frame, used.tid);
        let list = |values: &[u8]| values.iter().map(u8::to_string).collect::<Vec<_>>().join(":");
        let _ = writeln!(
            out,
            "{:.3}\t{}\t{}\t{}\t{}\t{}\t{}\t{:016x}\t{:016x}\t{}\t{}\t{}\t{seen}\t{}\t{}\t{}\t{:.3}\t{:.3}\t{}\t{:.3}\t{:.3}\t{}\t{}\t{}\t{}",
            ms(used.at),
            used.frame,
            u8::from(used.in_play),
            t.kind.name(),
            ["plain", "plain-under-mask", "masked"][used.form as usize],
            used.role.map_or("other", Role::name),
            used.tid,
            create.front,
            create.pixel,
            t.effect.map_or(String::new(), |effect| format!("{effect:08x}")),
            cell((create.host != 0).then(|| used.at.saturating_sub(create.at))),
            cell(t.placed.map(|at| used.at.saturating_sub(at))),
            count[&used.frame],
            t.policy.name(),
            cell(t.lead),
            ms(t.wait),
            ms(waits[&thread]),
            s.policy.name(),
            ms(s.wait),
            ms(slow_waits[&thread]),
            list(&create.states.colors),
            create.states.depth_format,
            list(&create.states.blend),
            list(&create.states.depth),
        );
    }
    out
}

/// One row per effect, then the counts of the whole session.
fn placements_table(book: &Book, typical: &Replay, slow: &Replay) -> String {
    let mut out = String::from("at_ms\tin_play\teffect\tprograms\tloads\tqueued_before\thold_ms\thold_slow_ms\n");
    for ((placement, t), s) in book.placements.iter().zip(&typical.placements).zip(&slow.placements) {
        let _ = writeln!(
            out,
            "{:.3}\t{}\t{:08x}\t{}\t{}\t{}\t{:.3}\t{:.3}",
            ms(placement.at),
            u8::from(placement.in_play),
            placement.effect,
            placement.programs.len(),
            t.loads,
            t.queued,
            ms(t.hold),
            ms(s.hold),
        );
    }
    for (name, count) in &typical.held {
        let _ = writeln!(out, "# {name}\t{count}");
    }
    out
}
