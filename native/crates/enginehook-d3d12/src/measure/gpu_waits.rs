//! Diagnostics builds only: which GPU wait a stopped GPU stands in.
//!
//! Every execute, `Wait` and `Signal` handed to a queue is noted in queue
//! order. A queue stands right after the last signal its fence completed:
//! the first command past it is either an execute (the GPU runs it, or hangs
//! in it) or a wait whose value has not come ([`stand`]). Following the
//! signaller of that value from queue to queue ends at the execute that
//! holds everything, at a value nobody was handed, or back at the start: a
//! cycle ([`chain`]).
//!
//! A removed device answers `u64::MAX` from every fence, so nothing can be
//! read after it. The removal watcher takes a [`Sample`] every [`TICK_MS`];
//! the report prints the last one taken while the device was alive, at the
//! first sight of a removal from any path ([`removed`]) and when no engine
//! queue completed anything for [`STALL_MS`] ([`sample`]). A report, never
//! read to make a product decision.

use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Instant;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandQueue, ID3D12Device, ID3D12Fence, D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_LIST_TYPE_COPY,
};
use windows::core::Interface;

use crate::resource::upload::UploadTimeline;

/// How often the watcher samples.
pub(crate) const TICK_MS: u32 = 250;
/// No engine queue completed anything for this long: the GPU stopped, or
/// the title stopped submitting.
const STALL_MS: u64 = 2_000;
/// Stalls one process prints (a loading screen may be one).
const STALLS_MOST: u32 = 4;
/// Commands one queue keeps when nothing samples it.
const KEPT: usize = 1 << 14;
/// Upload values whose records a report prints.
const STUCK: usize = 4;

/// One command handed to a queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    /// The `n`th execute noted, of `lists` lists.
    Execute { n: u64, lists: u32 },
    Wait { fence: usize, value: u64 },
    Signal { fence: usize, value: u64 },
}

#[derive(Debug, Default)]
struct Queue {
    raw: usize,
    name: String,
    commands: VecDeque<Command>,
}

/// Where a queue stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stand {
    /// Everything it was handed is complete.
    Idle,
    /// It was handed this execute and nothing holds it back.
    Execute { n: u64, lists: u32 },
    /// It waits for this value.
    Wait { fence: usize, value: u64 },
}

/// Index of the first command past the last completed signal.
fn head(commands: &VecDeque<Command>, completed: &dyn Fn(usize) -> u64) -> usize {
    let done = |c: &Command| matches!(*c, Command::Signal { fence, value } if completed(fence) >= value);
    commands.iter().rposition(done).map_or(0, |last| last + 1)
}

fn stand(commands: &VecDeque<Command>, completed: &dyn Fn(usize) -> u64) -> Stand {
    for command in commands.iter().skip(head(commands, completed)) {
        match *command {
            Command::Execute { n, lists } => return Stand::Execute { n, lists },
            Command::Wait { fence, value } if completed(fence) < value => return Stand::Wait { fence, value },
            Command::Wait { .. } | Command::Signal { .. } => {}
        }
    }
    Stand::Idle
}

/// The queue that was handed the signal which reaches `value` on `fence`
/// first. Several queues may write one label, each a later frame's value, and
/// a signal of a higher value than the awaited one is itself behind that one:
/// the lowest value that reaches is the one waited for.
fn signaller(queues: &[Queue], fence: usize, value: u64) -> Option<usize> {
    let reaches = |c: &Command| match *c {
        Command::Signal { fence: f, value: v } if f == fence && v >= value => Some(v),
        _ => None,
    };
    let lowest = |(at, q): (usize, &Queue)| q.commands.iter().filter_map(reaches).min().map(|v| (v, at));
    queues.iter().enumerate().filter_map(lowest).min().map(|(_, at)| at)
}

/// What holds queue `from`, one queue to the next.
fn chain(queues: &[Queue], from: usize, completed: &dyn Fn(usize) -> u64, name: &dyn Fn(usize) -> String) -> String {
    let (mut at, mut seen, mut out) = (from, Vec::new(), queues[from].name.clone());
    loop {
        seen.push(at);
        match stand(&queues[at].commands, completed) {
            Stand::Idle => out.push_str(": idle"),
            Stand::Execute { n, lists } => {
                let _ = write!(out, ": execute {n} of {lists} lists handed over and not finished, no wait before it");
            }
            Stand::Wait { fence, value } => {
                let _ = write!(out, " waits {}>={value} (completed {}) from ", name(fence), completed(fence));
                match signaller(queues, fence, value) {
                    None => out.push_str("no queue: a value the CPU, the disk or a later submission signals"),
                    Some(next) => {
                        out.push_str(&queues[next].name);
                        if !seen.contains(&next) {
                            at = next;
                            continue;
                        }
                        out.push_str(": CYCLE");
                    }
                }
            }
        }
        return out;
    }
}

#[derive(Default)]
struct Log {
    queues: Vec<Queue>,
    /// Every fence named by a command, kept alive so it can be read.
    fences: HashMap<usize, (ID3D12Fence, String)>,
    executes: u64,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

fn note(queue: &ID3D12CommandQueue, make: impl FnOnce(&mut Log) -> Command) {
    let mut guard = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    let log = guard.get_or_insert_with(Log::default);
    let command = make(log);
    let at = log.queue(queue);
    let commands = &mut log.queues[at].commands;
    if commands.len() == KEPT {
        commands.pop_front();
    }
    commands.push_back(command);
}

impl Log {
    fn queue(&mut self, queue: &ID3D12CommandQueue) -> usize {
        let raw = queue.as_raw() as usize;
        if let Some(at) = self.queues.iter().position(|q| q.raw == raw) {
            return at;
        }
        // SAFETY: a live queue; reads only.
        let kind = match unsafe { queue.GetDesc() }.Type {
            D3D12_COMMAND_LIST_TYPE_COMPUTE => "compute",
            D3D12_COMMAND_LIST_TYPE_COPY => "copy",
            _ => "direct",
        };
        let same = self.queues.iter().filter(|q| q.name.starts_with(kind)).count();
        self.queues.push(Queue { raw, name: format!("{kind}{same}"), commands: VecDeque::new() });
        self.queues.len() - 1
    }

    fn fence(&mut self, queue: &ID3D12CommandQueue, fence: &ID3D12Fence, signals: bool) -> usize {
        let raw = fence.as_raw() as usize;
        if !self.fences.contains_key(&raw) {
            let name = if signals {
                let at = self.queue(queue);
                format!("fence-of-{}", self.queues[at].name)
            } else {
                format!("fence-{raw:#x}")
            };
            self.fences.insert(raw, (fence.clone(), name));
        }
        raw
    }

    /// The fences' completed values, `None` once the device is removed.
    fn completed(&self) -> Option<HashMap<usize, u64>> {
        self.fences
            .iter()
            .map(|(&raw, (fence, _))| {
                // SAFETY: a fence this log holds; reads only.
                let value = unsafe { fence.GetCompletedValue() };
                (value != u64::MAX).then_some((raw, value))
            })
            .collect()
    }

    /// Drops what every queue has passed and answers one line per queue.
    fn lines(&mut self) -> Option<Vec<String>> {
        let values = self.completed()?;
        let completed = |fence: usize| values.get(&fence).copied().unwrap_or(0);
        for queue in &mut self.queues {
            let passed = head(&queue.commands, &completed);
            queue.commands.drain(..passed);
        }
        let name = |fence: usize| self.fences.get(&fence).map_or_else(|| format!("{fence:#x}"), |f| f.1.clone());
        let line = |(at, queue): (usize, &Queue)| {
            let open = queue.commands.iter().filter_map(|c| match *c {
                Command::Wait { fence, value } if completed(fence) < value => {
                    let by = signaller(&self.queues, fence, value).map_or("nobody yet", |q| self.queues[q].name.as_str());
                    Some(format!("{}>={value}/{} by {by}", name(fence), completed(fence)))
                }
                _ => None,
            });
            let open: Vec<String> = open.collect();
            let executes = queue.commands.iter().filter(|c| matches!(c, Command::Execute { .. })).count();
            format!(
                "queue {} | executes not finished {executes}, open waits {} [{}]",
                chain(&self.queues, at, &completed, &name),
                open.len(),
                open.iter().take(12).map(String::as_str).collect::<Vec<_>>().join(", ")
            )
        };
        Some(self.queues.iter().enumerate().map(line).collect())
    }
}

/// Names `queue` in the report (else its kind and a number).
pub(crate) fn name_queue(queue: &ID3D12CommandQueue, name: &str) {
    let mut guard = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    let log = guard.get_or_insert_with(Log::default);
    let at = log.queue(queue);
    log.queues[at].name = name.to_owned();
}

/// Names `fence` in the report.
pub(crate) fn name_fence(fence: &ID3D12Fence, name: String) {
    let mut guard = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    guard.get_or_insert_with(Log::default).fences.insert(fence.as_raw() as usize, (fence.clone(), name));
}

/// Notes one execute about to be handed to `queue`.
pub(crate) fn execute(queue: &ID3D12CommandQueue, lists: usize) {
    note(queue, |log| {
        log.executes += 1;
        Command::Execute { n: log.executes, lists: lists as u32 }
    });
}

/// Notes one `Wait` about to be handed to `queue`.
pub(crate) fn wait(queue: &ID3D12CommandQueue, fence: &ID3D12Fence, value: u64) {
    note(queue, |log| Command::Wait { fence: log.fence(queue, fence, false), value });
}

/// Notes one `Signal` about to be handed to `queue`.
pub(crate) fn signal(queue: &ID3D12CommandQueue, fence: &ID3D12Fence, value: u64) {
    note(queue, |log| Command::Signal { fence: log.fence(queue, fence, true), value });
}

/// The state read while the device was alive.
#[derive(Clone, Default)]
struct Sample {
    taken: Option<Instant>,
    lines: Vec<String>,
    /// The oldest upload values not completed.
    stuck: Vec<u64>,
}

static UPLOADS: OnceLock<Weak<UploadTimeline>> = OnceLock::new();
static LAST: Mutex<Option<Sample>> = Mutex::new(None);
static SAMPLED: AtomicBool = AtomicBool::new(false);
static STALL: Mutex<Stall> = Mutex::new(Stall { key: Vec::new(), since_ms: 0, printed: false, prints: 0 });

/// The uploader whose clocks a sample reads: the first one made.
pub(crate) fn uploads(timeline: Weak<UploadTimeline>) {
    let _ = UPLOADS.set(timeline);
}

/// Whether the caller is the one watcher that samples (the first device's).
pub(crate) fn claim() -> bool {
    !SAMPLED.swap(true, Ordering::AcqRel)
}

/// When the engine queues' completed values last moved.
struct Stall {
    key: Vec<u64>,
    since_ms: u64,
    printed: bool,
    prints: u32,
}

impl Stall {
    /// Whether to print now: `key` (non-zero: the engine submitted) has
    /// stood for [`STALL_MS`] and was not printed yet.
    fn due(&mut self, key: &[u64], now_ms: u64) -> bool {
        if self.key != key {
            (self.key, self.since_ms, self.printed) = (key.to_vec(), now_ms, false);
            return false;
        }
        let due = !self.printed && self.prints < STALLS_MOST && key.iter().any(|&v| v != 0) && now_ms - self.since_ms >= STALL_MS;
        if due {
            self.printed = true;
            self.prints += 1;
        }
        due
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One tick of the watcher: keeps a [`Sample`] while `device` is alive, and
/// prints it once per stall.
pub(crate) fn sample(device: &ID3D12Device) {
    let Some(uploads) = UPLOADS.get().and_then(Weak::upgrade) else { return };
    let taken = Instant::now();
    let Some(mut lines) = lock(&LOG).as_mut().map_or(Some(Vec::new()), Log::lines) else { return };
    let clocks = uploads.clocks();
    lines.push(clocks.line);
    lines.push(crate::storage::state_line());
    // Removed meanwhile: some of these values are the removal's.
    if crate::removal::reason(device) != 0 {
        return;
    }
    let sample = Sample { taken: Some(taken), lines, stuck: clocks.stuck };
    static START: OnceLock<Instant> = OnceLock::new();
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    let due = lock(&STALL).due(&clocks.engine, now);
    *lock(&LAST) = Some(sample.clone());
    if due {
        print("no engine queue completed anything for 2 s, the device is alive", &sample);
        crate::measure::gpu_trail::log("gpu-stall");
    }
}

/// At the first sight of a removal (`removal::report`, once per process):
/// the last sample. Takes no lock another thread may hold for long.
#[cold]
pub(crate) fn removed(at: &'static str) {
    match LAST.try_lock().ok().and_then(|last| last.clone()) {
        Some(sample) => print(at, &sample),
        None => tracing::error!(at, "GPU waits: no sample was taken before the removal"),
    }
}

#[cold]
fn print(at: &str, sample: &Sample) {
    let age_ms = sample.taken.map_or(0, |t| t.elapsed().as_millis() as u64);
    tracing::error!(at, age_ms, "GPU waits: the queues as last read with the device alive");
    for line in &sample.lines {
        tracing::error!("GPU waits: {line}");
    }
    tracing::error!("GPU waits: {}", crate::storage::error_line());
    if !sample.stuck.is_empty() {
        crate::resource::upload_trace::print(&sample.stuck[..sample.stuck.len().min(STUCK)]);
    }
}

#[cfg(test)]
#[path = "tests/gpu_waits.rs"]
mod tests;
