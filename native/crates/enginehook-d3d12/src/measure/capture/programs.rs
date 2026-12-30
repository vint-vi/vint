//! The listed programs: which pipelines run them, the instrumented form of
//! each, and which of the title's calls is to be taken.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDIRECT_ARGUMENT_DESC, ID3D12CommandSignature, ID3D12Device, ID3D12PipelineState, ID3D12RootSignature,
};
use windows::core::Interface;

use super::bound::{Call, State};
use super::file::{Fixed, Stage, Work};
use super::instrument::{Legend, extension, instrument};
use super::registry::lock;
use super::roots::{Reduced, reduce};
use crate::pipeline::{ShaderBytecode, measure::captured};

/// The program list names no program.
pub const LIST_EMPTY: &str = "capture-list-empty";
/// The root signature of a listed pipeline was never noted.
const ROOT_UNKNOWN: &str = "capture-root-signature-unknown";

/// What to capture and where to put it.
#[derive(Clone, Debug)]
pub struct Config {
    /// A table with one program per line: the first field that is one stage
    /// id, or several joined by `+` (16 hex digits each).
    pub list: PathBuf,
    /// The captures go to `<dir>/<program>/<n>`.
    pub dir: PathBuf,
    /// Nothing is taken before this much time after [`configure`].
    pub after: Duration,
    /// Captures per program.
    pub count: u32,
    /// Calls of a program that pass before its first capture is tried.
    pub skip: u32,
}

/// One listed program.
pub struct Program {
    pub ids: Vec<u64>,
    pub name: String,
    pub state: Mutex<Progress>,
    /// A call of it sits in a recorded list, not yet submitted.
    recorded: AtomicBool,
}

/// How far a program's captures are.
#[derive(Debug, Default)]
pub struct Progress {
    pub skip: u32,
    pub left: u32,
    pub taken: u32,
    pub tries: u32,
    /// Writable view slots earlier calls went through.
    pub learned: std::collections::BTreeSet<Learned>,
    pub refused: Option<String>,
}

/// A writable view slot: where it was, or where it lay in a bound table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Learned {
    Slot(u32),
    Table { param: u32, offset: u32 },
}

impl Program {
    /// One call was not taken, for a reason of its own: a later one is tried,
    /// up to `tries` for one capture.
    pub fn retry(&self, why: &str, tries: u32) {
        let made = lock(&self.state).tries;
        tracing::warn!(target: "enginehook::capture", program = %self.name, call = made, of = tries, reason = why, "[capture] call not taken");
        if made >= tries {
            self.refuse(why);
        }
    }

    pub fn new(ids: Vec<u64>, count: u32, skip: u32) -> Self {
        let name = ids.iter().map(|id| format!("{id:016x}")).collect::<Vec<_>>().join("+");
        let state = Progress { skip, left: count.max(1), ..Progress::default() };
        Self { ids, name, state: Mutex::new(state), recorded: AtomicBool::new(false) }
    }

    /// Stops this program's captures, with the reason in the log once.
    pub fn refuse(&self, why: &str) {
        let mut state = lock(&self.state);
        if state.refused.is_none() {
            tracing::error!(target: "enginehook::capture", program = %self.name, reason = why, "[capture] refused");
            state.refused = Some(why.to_owned());
        }
    }
}

struct Active {
    config: Config,
    since: Instant,
    programs: Vec<Arc<Program>>,
}

static ACTIVE: OnceLock<Active> = OnceLock::new();

/// One pipeline that runs a listed program.
pub struct Pso {
    pub object: ID3D12PipelineState,
    pub program: Arc<Program>,
    pub root: Vec<u8>,
    pub stages: Vec<Stage>,
    pub fixed: Option<Fixed>,
    form: Mutex<Form>,
}

enum Form {
    Unasked,
    Working,
    Ready(Arc<Instrumented>),
    Refused,
}

/// The instrumented pipeline of a program.
pub struct Instrumented {
    pub pso: ID3D12PipelineState,
    pub root: ID3D12RootSignature,
    pub legend: Legend,
    pub reduced: Reduced,
}

static ROOTS: LazyLock<Mutex<HashMap<usize, Arc<[u8]>>>> = LazyLock::new(Mutex::default);
static PSOS: LazyLock<Mutex<HashMap<usize, Arc<Pso>>>> = LazyLock::new(Mutex::default);
static SIGNATURES: LazyLock<Mutex<HashMap<usize, (Option<Work>, u32)>>> = LazyLock::new(Mutex::default);

/// One recorded call in a native list part of its own.
#[derive(Clone)]
pub struct Pending {
    pub pso: Arc<Pso>,
    pub form: Arc<Instrumented>,
    pub state: State,
    pub call: Call,
}

static PENDING: LazyLock<Mutex<HashMap<usize, Pending>>> = LazyLock::new(Mutex::default);

/// The ids a table names, one program per line that has one.
pub fn read_list(text: &str) -> Vec<Vec<u64>> {
    let id = |s: &str| (s.len() == 16).then(|| u64::from_str_radix(s, 16).ok()).flatten();
    let field = |f: &str| -> Option<Vec<u64>> {
        f.split('+').map(|part| id(part.rsplit(':').next().unwrap_or(part).trim())).collect()
    };
    let mut out: Vec<Vec<u64>> = Vec::new();
    for ids in text.lines().filter(|l| !l.starts_with('#')).filter_map(|line| line.split('\t').find_map(field)) {
        if !out.contains(&ids) {
            out.push(ids);
        }
    }
    out
}

/// Turns the capture on. Before the device and any pipeline exist: only what
/// is created afterwards is known.
pub fn configure(config: Config) -> Result<usize, String> {
    let text = std::fs::read_to_string(&config.list).map_err(|e| format!("{LIST_EMPTY}: {e}"))?;
    let programs: Vec<_> = read_list(&text)
        .into_iter()
        .map(|ids| Arc::new(Program::new(ids, config.count, config.skip)))
        .collect();
    if programs.is_empty() {
        return Err(LIST_EMPTY.to_owned());
    }
    let count = programs.len();
    tracing::info!(target: "enginehook::capture", programs = count, "[capture] on");
    let _ = ACTIVE.set(Active { config, since: Instant::now(), programs });
    Ok(count)
}

/// The capture folder.
pub fn dir() -> Option<PathBuf> {
    ACTIVE.get().map(|a| a.config.dir.clone())
}

/// FNV-1a 64 of a title container: the stage id every list uses.
pub fn stage_id(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

fn program_of(stages: &[ShaderBytecode<'_>]) -> Option<(Arc<Program>, Vec<u64>)> {
    let active = ACTIVE.get()?;
    let ids: Vec<u64> = stages.iter().map(|s| if s.needs_translation() { stage_id(s.bytes) } else { 0 }).collect();
    let found = active.programs.iter().find(|p| p.ids.iter().all(|id| ids.contains(id)))?;
    Some((found.clone(), ids))
}

/// Whether a pipeline with these stages runs a listed program.
pub fn wanted(stages: &[ShaderBytecode<'_>]) -> bool {
    program_of(stages).is_some()
}

/// A host root signature just made from `blob`.
pub fn note_root(root: &ID3D12RootSignature, blob: &[u8]) {
    if ACTIVE.get().is_some() {
        lock(&ROOTS).insert(root.as_raw() as usize, blob.into());
    }
}

/// A pipeline just made (or found) from `plan` stages, with the bytes each
/// host stage was given.
pub fn note_pipeline(
    pso: &ID3D12PipelineState,
    root: &ID3D12RootSignature,
    plan: &[ShaderBytecode<'_>],
    stages: Vec<(&str, &[u8])>,
    fixed: Option<Fixed>,
) {
    let Some((program, ids)) = program_of(plan) else { return };
    let Some(blob) = lock(&ROOTS).get(&(root.as_raw() as usize)).cloned() else {
        return program.refuse(ROOT_UNKNOWN);
    };
    let stages = stages
        .into_iter()
        .map(|(kind, dxil)| {
            let source = plan.iter().zip(&ids).find(|(s, id)| **id != 0 && captured::kind(s.stage) == kind);
            Stage {
                kind: kind.to_owned(),
                id: source.map_or(0, |(_, id)| *id),
                console: source.map_or_else(Vec::new, |(s, _)| s.bytes.to_vec()),
                dxil: dxil.to_vec(),
            }
        })
        .collect();
    tracing::info!(target: "enginehook::capture", program = %program.name, "[capture] pipeline seen");
    let entry = Pso::new(pso.clone(), program, blob.to_vec(), stages, fixed);
    lock(&PSOS).entry(pso.as_raw() as usize).or_insert_with(|| Arc::new(entry));
}

/// A command signature just made: its one argument, when that is all it has.
pub fn note_signature(signature: usize, args: &[D3D12_INDIRECT_ARGUMENT_DESC], stride: u32) {
    let work = match args {
        [one] => Work::of(one.Type.0),
        _ => None,
    };
    lock(&SIGNATURES).insert(signature, (work, stride));
}

/// The work and stride of a command signature with one argument.
pub fn signature(signature: &ID3D12CommandSignature) -> Option<(Work, u32)> {
    let (work, stride) = lock(&SIGNATURES).get(&(signature.as_raw() as usize)).copied()?;
    work.map(|work| (work, stride))
}

/// Builds the instrumented pipeline of `stages` for heaps of these sizes.
pub fn build(device: &ID3D12Device, root: &[u8], fixed: Option<&Fixed>, stages: &[(&str, &[u8])], heaps: (u32, u32)) -> Result<Instrumented, String> {
    let dxc = super::dxc::Dxc::load()?;
    let mut legend = Legend::new(heaps.0, heaps.1);
    let mut unrecorded = Vec::new();
    let mut edited = Vec::new();
    for (kind, dxil) in stages {
        let text = dxc.disassemble(dxil)?;
        unrecorded.extend(extension(&text));
        let known = legend.sites.len();
        let text = instrument(&text, &mut legend).map_err(|why| format!("{why} ({kind})"))?;
        legend.sites[known..].iter_mut().for_each(|site| site.text.insert_str(0, &format!("{kind} ")));
        edited.push((*kind, dxc.assemble(&text)?));
    }
    let reduced = reduce(root, &legend.bindings, &unrecorded)?;
    // SAFETY: a live device and a blob the serializer just made.
    let host: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &reduced.blob) }.map_err(|e| format!("{}: {e}", super::roots::ROOT_BUILD))?;
    let edited: Vec<(&str, &[u8])> = edited.iter().map(|(kind, bytes)| (*kind, bytes.as_slice())).collect();
    let pso = captured::create(device, &host, fixed, &edited)?;
    Ok(Instrumented { pso, root: host, legend, reduced })
}

impl Pso {
    pub fn new(object: ID3D12PipelineState, program: Arc<Program>, root: Vec<u8>, stages: Vec<Stage>, fixed: Option<Fixed>) -> Self {
        Self { object, program, root, stages, fixed, form: Mutex::new(Form::Unasked) }
    }

    /// The instrumented form, asked for on first use and built aside.
    fn form(self: &Arc<Self>) -> Option<Arc<Instrumented>> {
        let mut form = lock(&self.form);
        match &*form {
            Form::Ready(ready) => return Some(ready.clone()),
            Form::Working | Form::Refused => return None,
            Form::Unasked => {}
        }
        *form = Form::Working;
        let this = self.clone();
        std::thread::spawn(move || {
            let mut device: Option<ID3D12Device> = None;
            // SAFETY: a live pipeline answers its device.
            let _ = unsafe { this.object.GetDevice(&mut device) };
            let stages: Vec<(&str, &[u8])> = this.stages.iter().map(|s| (s.kind.as_str(), s.dxil.as_slice())).collect();
            let built = device.ok_or_else(|| ROOT_UNKNOWN.to_owned()).and_then(|device| {
                let heaps = super::run::Heaps::product().ok_or(super::run::NOT_READY)?;
                build(&device, &this.root, this.fixed.as_ref(), &stages, (heaps.view_count, heaps.sampler_count))
            });
            let next = match built {
                Ok(ready) => Form::Ready(Arc::new(ready)),
                Err(why) => {
                    this.program.refuse(&why);
                    Form::Refused
                }
            };
            *lock(&this.form) = next;
        });
        None
    }
}

/// Whether the call about to be recorded under pipeline `raw` is to be taken.
/// `true` holds the program's one place until [`end_call`].
pub fn begin_call(raw: usize) -> bool {
    let Some(active) = ACTIVE.get().filter(|a| a.since.elapsed() >= a.config.after) else { return false };
    let Some(pso) = lock(&PSOS).get(&raw).cloned() else { return false };
    let _ = active;
    {
        let state = lock(&pso.program.state);
        if state.refused.is_some() || state.left == 0 {
            return false;
        }
    }
    if pso.form().is_none() {
        return false;
    }
    let mut state = lock(&pso.program.state);
    if state.skip > 0 {
        state.skip -= 1;
        return false;
    }
    drop(state);
    !pso.program.recorded.swap(true, Ordering::AcqRel)
}

/// The call [`begin_call`] accepted is recorded alone in native list `list`
/// (`None`: it could not be described, and runs as the title recorded it).
pub fn end_call(raw: usize, taken: Option<(usize, State, Call)>) {
    let Some(pso) = lock(&PSOS).get(&raw).cloned() else { return };
    // The pipeline can change inside a draw (the masked variant).
    let taken = taken.filter(|(_, state, _)| state.pipeline == raw);
    match (taken, pso.form()) {
        (Some((list, state, call)), Some(form)) => {
            lock(&PENDING).insert(list, Pending { pso, form, state, call });
        }
        _ => pso.program.recorded.store(false, Ordering::Release),
    }
}

/// Takes the call recorded in native list `list`.
pub(super) fn pending(list: usize) -> Option<Pending> {
    let found = lock(&PENDING).remove(&list)?;
    found.pso.program.recorded.store(false, Ordering::Release);
    Some(found)
}

pub(super) fn forget_list(list: usize) {
    let _ = pending(list);
}
