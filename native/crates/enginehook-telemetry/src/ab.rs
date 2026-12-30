//! Measuring build only: one named switch turned off and on in short blocks
//! of one run, so that a gain of a tenth of a millisecond is told from the
//! run's own drift.
//!
//! The plan is a function of the frame index alone ([`place`]): blocks of
//! `block` frames in quartets, `A B B A` then `B A A B` and so on, so that a
//! drift that is a line or a curve over a quartet pair falls out of the
//! difference. The first `skip` frames of each block are not counted: lists
//! recorded before the turn, and whatever the picture keeps of the frames
//! before (history, exposure). A trial of the same thing against itself
//! (`same`) never turns the switch; it tells what the tool sees with no
//! change, which is the smallest gain it can show.
//!
//! A place in the code asks with [`ab_on!`]: outside the plan, and in every
//! build without telemetry, the answer is the place's own default (there the
//! macro is that expression and nothing else). Per call: two relaxed loads.
//! Two switches are not places in the code: `recorders-priority` and
//! `render-priority` are set on the title's threads when the side changes
//! (`ab_priority`).
//!
//! Per presented frame: one load, at a block's start one store and one row in
//! a list made before. The engine pass named for the trial is summed per frame
//! by the GPU timer's reader thread ([`pass`]). The files are written once,
//! at the end ([`write`]): `ab-plan.tsv`, `ab-blocks.tsv`, `ab-pass.tsv`.
//! Everything else of a frame is in `frame-times.tsv` and `frame-cpu.tsv`
//! under the same frame index.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use enginehook_contract::durable;

/// Frames after the plan's last one before the files are written: the GPU
/// records of a frame come a few frames late (`frame_times::LAG`).
pub const TAIL: u64 = 300;
/// Figures of the card at a block's start.
pub const FIGURES: usize = 6;

/// What a trial turns and how.
#[derive(Clone, Debug, PartialEq)]
pub struct Trial {
    /// The switch, as the place in the code names it; `a+b` turns both.
    pub name: String,
    /// The same thing against itself: the switch is never turned.
    pub same: bool,
    /// Frames of a block.
    pub block: u32,
    /// Frames at a block's start that are not counted.
    pub skip: u32,
    pub quartets: u32,
    /// The engine passes summed per frame.
    pub passes: Vec<Pass>,
    /// Where on the benchmark's route the camera stands; `None`: it flies
    /// the route again and again (slow frames come with new places).
    pub hold: Option<Duration>,
    /// Names of counters whose events are kept per block.
    pub counters: Vec<String>,
    /// Switches held at one value for the whole run, from before the title
    /// plays: a flight that is one side of a comparison between flights.
    pub fixed: Vec<(String, bool)>,
}

/// A row of `gpu-passes.tsv` that a trial sums per frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    /// An engine pass, by its marker value.
    Marker(u32),
    /// The work outside every marker of one of the title's render phases.
    Phase(u32),
}

impl std::fmt::Display for Pass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Pass::Marker(value) => write!(f, "{value:#x}"),
            Pass::Phase(phase) => write!(f, "phase:{phase}"),
        }
    }
}

/// As `gpu-passes.tsv` names it: `0x<hash>`, the `0x` optional, or `phase:<n>`.
impl std::str::FromStr for Pass {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.strip_prefix("phase:") {
            Some(phase) => phase.parse().map(Pass::Phase),
            None => u32::from_str_radix(text.trim_start_matches("0x"), 16).map(Pass::Marker),
        }
    }
}

impl Trial {
    /// Whether the trial turns the switch `name`: its own name, or one of
    /// several joined by `+`, which are then turned together.
    pub fn turns(&self, name: &str) -> bool {
        self.name.split('+').any(|one| one == name)
    }

    /// The value the run holds the switch `name` at, and its place in
    /// [`Trial::fixed`].
    fn held(&self, name: &str) -> Option<(usize, bool)> {
        self.fixed.iter().position(|(one, _)| one == name).map(|at| (at, self.fixed[at].1))
    }

    /// Whether the trial turns `name` or holds it.
    fn names(&self, name: &str) -> bool {
        self.turns(name) || self.held(name).is_some()
    }

    /// Frames of the whole plan.
    pub fn frames(&self) -> u64 {
        u64::from(self.quartets) * 4 * u64::from(self.block)
    }
}

/// The two sides of a trial: `A` is the switch off, `B` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    A,
    B,
}

/// Where a frame is in the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub block: u32,
    pub arm: Arm,
    /// Past the block's first `skip` frames.
    pub counted: bool,
}

/// The place of `frame` in a plan that starts at `first`; `None` outside it.
pub fn place(first: u64, block: u32, skip: u32, quartets: u32, frame: u64) -> Option<Place> {
    let (at, block_frames) = (frame.checked_sub(first)?, u64::from(block.max(1)));
    let index = at / block_frames;
    if first == 0 || index >= u64::from(quartets) * 4 {
        return None;
    }
    // A B B A, then B A A B.
    let inner = matches!(index % 4, 1 | 2);
    let arm = if inner == ((index / 4) % 2 == 0) { Arm::B } else { Arm::A };
    Some(Place { block: index as u32, arm, counted: at % block_frames >= u64::from(skip) })
}

/// The thread roles whose processor time is kept per block.
const ROLES: [crate::roles::Role; 2] = [crate::roles::Role::Jobs0, crate::roles::Role::Record];

/// The start of a block; the row after the last block closes it.
struct Block {
    /// `None`: the end of the plan.
    place: Option<(u32, Arm)>,
    first_frame: u64,
    /// Since the plan began.
    at: Duration,
    figures: [Option<u64>; FIGURES],
    /// Processor time so far of the threads of each of [`ROLES`], in 100 ns.
    cpu: [u64; ROLES.len()],
    /// Events so far of the trial's counters.
    events: Vec<u64>,
}

/// Processor time so far of the threads recorded with `role`, in 100 ns: one
/// open, one question and one close per thread, a few microseconds each, at a
/// block's start only (frames that are not counted).
#[cfg(windows)]
fn cpu_of(role: crate::roles::Role) -> u64 {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
    let mut sum = 0u64;
    for tid in crate::roles::threads(role) {
        // SAFETY: plain open of a thread of this process; closed below.
        let handle = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid) };
        if handle.is_null() {
            continue;
        }
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: a live handle and four live structures.
        if unsafe { GetThreadTimes(handle, &mut made, &mut ended, &mut kernel, &mut user) } != 0 {
            let wide = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
            sum += wide(kernel) + wide(user);
        }
        // SAFETY: the handle opened above.
        unsafe { CloseHandle(handle) };
    }
    sum
}

#[cfg(not(windows))]
fn cpu_of(_role: crate::roles::Role) -> u64 {
    0
}

struct State {
    trial: Trial,
    /// Per frame of the plan, the GPU nanoseconds of each named pass.
    pass_ns: Box<[AtomicU64]>,
    blocks: Mutex<Vec<Block>>,
    /// The trial's counters, found when the plan begins.
    counters: OnceLock<Vec<&'static crate::Counter>>,
    began: OnceLock<std::time::Instant>,
    /// Per switch of [`Trial::fixed`]: a place of the code asked for it.
    asked: Box<[AtomicBool]>,
}

/// The card's figures now, and their names.
pub type Sampler = (fn() -> [Option<u64>; FIGURES], [&'static str; FIGURES]);

static STATE: OnceLock<State> = OnceLock::new();
static DIR: OnceLock<PathBuf> = OnceLock::new();
static SAMPLER: OnceLock<Sampler> = OnceLock::new();
/// The plan's first frame (0: not begun).
static FIRST: AtomicU64 = AtomicU64::new(0);
/// What the switch is now: 0 the place's default, 1 off, 2 on.
static TURN: AtomicU8 = AtomicU8::new(0);
static WRITTEN: AtomicBool = AtomicBool::new(false);

/// Names the run's trial; once, before the title runs.
pub fn set(trial: Trial) {
    let frames = usize::try_from(trial.frames()).unwrap_or(0);
    let blocks = Mutex::new(Vec::with_capacity(trial.quartets as usize * 4 + 1));
    let pass_ns = (0..frames * trial.passes.len()).map(|_| AtomicU64::new(0)).collect();
    let asked = trial.fixed.iter().map(|_| AtomicBool::new(false)).collect();
    let _ = STATE.set(State { trial, pass_ns, blocks, counters: OnceLock::new(), began: OnceLock::new(), asked });
}

/// The folder the files are written to (that of `frame-times.tsv`).
pub fn set_dir(dir: &Path) {
    let _ = DIR.set(dir.to_path_buf());
}

/// Who tells the card's clocks and temperature at a block's start.
pub fn set_sampler(sampler: Sampler) {
    let _ = SAMPLER.set(sampler);
}

/// The run's trial, if it has one.
pub fn trial() -> Option<&'static Trial> {
    STATE.get().map(|state| &state.trial)
}

/// Whether the run's trial turns the switch `name` or holds it at a value:
/// what the product does by itself is then left to the trial.
pub fn names(name: &str) -> bool {
    trial().is_some_and(|trial| trial.names(name))
}

/// Starts the plan two frames from now; once.
pub fn begin() {
    if let Some(state) = STATE.get() {
        state.counters.get_or_init(|| state.trial.counters.iter().filter_map(|name| crate::frame::counter(name)).collect());
        state.began.get_or_init(std::time::Instant::now);
    }
    let _ = FIRST.compare_exchange(0, crate::frame_times::frame_index() + 2, Relaxed, Relaxed);
}

/// Whether the plan and its tail are over.
pub fn over() -> bool {
    let (Some(state), first) = (STATE.get(), FIRST.load(Relaxed)) else { return false };
    first != 0 && crate::perf::presents() > first + state.trial.frames() + TAIL
}

/// One present: `frame` is closed, the work from now on is the next one's.
pub(crate) fn presented(frame: u64) {
    let (Some(state), first) = (STATE.get(), FIRST.load(Relaxed)) else { return };
    let (trial, next) = (&state.trial, frame + 1);
    // Threads held at a priority for the whole run: those the scanner has
    // found by now, looked for again about once a second.
    if frame % 64 == 0 {
        let roles: Vec<_> = crate::ab_priority::TRIALS.iter().filter(|(name, _)| trial.held(name).is_some_and(|(_, on)| on)).map(|(_, role)| *role).collect();
        if !roles.is_empty() {
            crate::ab_priority::hold(&roles);
        }
    }
    if first != 0 && next > first + trial.frames() {
        TURN.store(0, Relaxed);
    }
    let place = place(first, trial.block, trial.skip, trial.quartets, next);
    if first == 0 || next < first || next > first + trial.frames() || (next - first) % u64::from(trial.block.max(1)) != 0 {
        return;
    }
    // A block's start, or the end of the last one.
    let turn = match (trial.same, place.map(|place| place.arm)) {
        (true, _) | (_, None) => 0,
        (false, Some(Arm::A)) => 1,
        (false, Some(Arm::B)) => 2,
    };
    TURN.store(turn, Relaxed);
    // A switch that is not asked at a place of the code but set on threads.
    static SIDE: AtomicU8 = AtomicU8::new(0);
    let roles: Vec<_> = crate::ab_priority::TRIALS.iter().filter(|(name, _)| trial.turns(name)).map(|(_, role)| *role).collect();
    if !roles.is_empty() && SIDE.swap(turn, Relaxed) != turn {
        crate::ab_priority::turned(&roles, turn == 2);
    }
    let row = Block {
        place: place.map(|place| (place.block, place.arm)),
        first_frame: next,
        at: state.began.get().map_or(Duration::ZERO, std::time::Instant::elapsed),
        figures: SAMPLER.get().map_or([None; FIGURES], |(read, _)| read()),
        cpu: ROLES.map(cpu_of),
        events: state.counters.get().map_or(Vec::new(), |all| all.iter().map(|counter| counter.totals().events).collect()),
    };
    let mut blocks = state.blocks.lock().unwrap_or_else(PoisonError::into_inner);
    if blocks.len() < blocks.capacity() {
        blocks.push(row);
    }
}

/// GPU time of one stretch of the engine pass `pass`, recorded for `frame`.
pub fn pass(frame: u64, pass: Option<Pass>, ns: u64) {
    let (Some(state), Some(pass), first) = (STATE.get(), pass, FIRST.load(Relaxed)) else { return };
    if first == 0 {
        return;
    }
    let passes = &state.trial.passes;
    let Some(column) = passes.iter().position(|one| *one == pass) else { return };
    let slot = frame.checked_sub(first).and_then(|at| state.pass_ns.get(usize::try_from(at).ok()? * passes.len() + column));
    if let Some(slot) = slot {
        slot.fetch_add(ns, Relaxed);
    }
}

/// One place that asks for a switch ([`ab_on!`]).
pub struct Site {
    name: &'static str,
    /// 0 not asked yet, 1 another trial's or none, 2 this run's, 3 and 4 held
    /// off and on for the whole run.
    mine: AtomicU8,
}

impl Site {
    pub const fn new(name: &'static str) -> Site {
        Site { name, mine: AtomicU8::new(0) }
    }

    /// The switch now; `default` outside the plan and in a run without it.
    #[inline]
    pub fn on(&self, default: bool) -> bool {
        match self.mine.load(Relaxed) {
            2 => match TURN.load(Relaxed) {
                1 => false,
                2 => true,
                _ => default,
            },
            1 => default,
            3 => false,
            4 => true,
            _ => {
                let Some(state) = STATE.get() else { return default };
                let held = state.trial.held(self.name);
                if let Some((at, _)) = held {
                    state.asked[at].store(true, Relaxed);
                }
                let mine = match held {
                    Some((_, on)) => 3 + u8::from(on),
                    None if state.trial.turns(self.name) => 2,
                    None => 1,
                };
                self.mine.store(mine, Relaxed);
                held.map_or(default, |(_, on)| on)
            }
        }
    }
}

/// The held switches as the option wrote them.
fn fixed_text(fixed: &[(String, bool)]) -> String {
    let all: Vec<String> = fixed.iter().map(|(name, on)| format!("{name}={}", if *on { "on" } else { "off" })).collect();
    all.join(",")
}

/// The held switches no place of the code asked for and no thread trial
/// knows: a name written wrong, or a place the run never reached.
fn never_asked(state: &State) -> Vec<&str> {
    let known = |name: &str| crate::ab_priority::TRIALS.iter().any(|(one, _)| *one == name);
    let fixed = state.trial.fixed.iter().zip(state.asked.iter());
    fixed.filter(|((name, _), asked)| !asked.load(Relaxed) && !known(name)).map(|((name, _), _)| name.as_str()).collect()
}

fn plan_text(trial: &Trial, first: u64) -> String {
    let passes: Vec<String> = trial.passes.iter().map(Pass::to_string).collect();
    format!(
        "key\tvalue\nname\t{}\nsame\t{}\nfirst_frame\t{first}\nblock\t{}\nskip\t{}\nquartets\t{}\npasses\t{}\nhold_s\t{}\nswitches\t{}\n",
        trial.name,
        u8::from(trial.same),
        trial.block,
        trial.skip,
        trial.quartets,
        passes.join(","),
        trial.hold.map_or(-1.0, |at| at.as_secs_f64()),
        fixed_text(&trial.fixed)
    )
}

/// Writes the three files; once, after [`over`]. `Ok(None)`: no trial, no
/// folder, or written already.
pub fn write() -> std::io::Result<Option<PathBuf>> {
    let (Some(state), Some(dir)) = (STATE.get(), DIR.get()) else { return Ok(None) };
    if WRITTEN.swap(true, Relaxed) {
        return Ok(None);
    }
    let first = FIRST.load(Relaxed);
    let mut plan = plan_text(&state.trial, first);
    let unknown = never_asked(state);
    if !unknown.is_empty() {
        let _ = writeln!(plan, "switches_never_asked\t{}", unknown.join(","));
        enginehook_contract::elog!(perf, warn, "A/B: no place of the code asked for the held switches {unknown:?}: a wrong name, or a place this run never reached");
    }
    durable::save(&dir.join("ab-plan.tsv"), plan)?;
    // `sum_` columns grow over the run: a block's own is the next row's less its own.
    let mut text = String::from("block\tarm\tfirst_frame\tat_s");
    for name in SAMPLER.get().map_or(["-"; FIGURES], |(_, names)| *names) {
        let _ = write!(text, "\t{name}");
    }
    for role in ROLES {
        let _ = write!(text, "\tsum_cpu_ms_{}", role.name());
    }
    for counter in state.counters.get().map_or(&[][..], Vec::as_slice) {
        let _ = write!(text, "\tsum_{}", counter.name());
    }
    text.push('\n');
    for row in state.blocks.lock().unwrap_or_else(PoisonError::into_inner).iter() {
        match row.place {
            Some((block, arm)) => _ = write!(text, "{block}\t{arm:?}"),
            None => text.push_str("end\t-"),
        }
        let _ = write!(text, "\t{}\t{:.4}", row.first_frame, row.at.as_secs_f64());
        for figure in row.figures {
            match figure {
                Some(figure) => _ = write!(text, "\t{figure}"),
                None => text.push('\t'),
            }
        }
        for cpu in row.cpu {
            let _ = write!(text, "\t{:.3}", cpu as f64 / 1e4);
        }
        for events in &row.events {
            let _ = write!(text, "\t{events}");
        }
        text.push('\n');
    }
    durable::save(&dir.join("ab-blocks.tsv"), text)?;
    let ns: Vec<u64> = state.pass_ns.iter().map(|ns| ns.load(Relaxed)).collect();
    durable::save(&dir.join("ab-pass.tsv"), pass_text(&state.trial.passes, first, &ns))?;
    Ok(Some(dir.clone()))
}

/// Per frame the passes' time together and, where several are named, of each:
/// `ns` holds a frame's passes side by side.
fn pass_text(passes: &[Pass], first: u64, ns: &[u64]) -> String {
    let each = if passes.len() > 1 { passes } else { &[] };
    let mut text = String::from("frame\tpass_ms");
    for pass in each {
        let _ = write!(text, "\tpass_ms_{pass}");
    }
    text.push('\n');
    for (at, frame) in ns.chunks(passes.len().max(1)).enumerate() {
        let _ = write!(text, "{}\t{:.4}", first + at as u64, frame.iter().sum::<u64>() as f64 / 1e6);
        for ns in &frame[..each.len()] {
            let _ = write!(text, "\t{:.4}", *ns as f64 / 1e6);
        }
        text.push('\n');
    }
    text
}

#[cfg(test)]
#[path = "ab_tests.rs"]
mod tests;
