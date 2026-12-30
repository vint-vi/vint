//! The frame-stall watchdog of the measuring build: when no frame is
//! presented for longer than a threshold, it records where every thread of
//! the process is, so one run names what the frame thread waits on.
//!
//! # How it works
//!
//! The present path bumps a heartbeat once per frame
//! ([`perf::heartbeat`](crate::perf::heartbeat)). A watchdog thread polls it
//! every few milliseconds ([`Detector`]). When no present arrives for
//! [`StallConfig::threshold`] it samples every thread of the process, then
//! again every [`StallConfig::interval`] while the stall lasts, up to
//! [`StallConfig::max_samples`] samples. When the next present arrives it
//! writes the stall's duration.
//!
//! A stall that ends soon after the threshold is over before a pass over
//! every thread has reached the thread that held the frame. So a frame
//! that is only late ([`StallConfig::early`]) gets one small sample first:
//! the few threads that make the frame ([`frame_threads`]), each with its
//! stack, its scheduler state and its [`phase`](crate::phase). It costs
//! those threads one short suspension each and no other thread anything,
//! so it runs in every measuring build; the pass over every thread stays
//! at the threshold, where a frame is lost anyway, and starts with the same
//! threads.
//!
//! One sample of one thread (`capture`): `SuspendThread`, `GetThreadContext`,
//! a copy of the thread's live stack (from `rsp` to the stack base, capped)
//! into a buffer allocated at start, `ResumeThread`. Nothing else runs while
//! the thread is suspended: no allocation, no lock, no log, no loader or
//! heap call (the suspended thread may hold any of them). The resume is
//! in a drop guard. Only after the resume is the copy unwound
//! (`RtlLookupFunctionEntry` / `RtlVirtualUnwind` over the copy, its
//! stack pointers rebased into it, the way a sampling profiler does), and the
//! return addresses named (`symbols`): `title+0x<rva> va=0x<va>` through
//! the app's title describer, the host executable's frames with their PDB
//! symbol (dbghelp), other frames as `<module>+0x<offset>` from a module list
//! read without the loader lock.
//!
//! # Output
//!
//! `stalls.tsv` ([`HEADER`]): one `sample` row per thread per sample (its
//! role, name, start, scheduler state and wait reason, context switches since
//! the previous sample, and up to [`StallConfig::frames`] frames innermost
//! first, `=` when unchanged since the thread's previous sample of the same
//! stall), and one `end` row per stall with its duration. One summary line
//! per stall goes to the log through the app's `emit`. A late frame's small
//! sample is one `early` row per thread and, when the frame ended without
//! becoming a stall, one `late` row with its duration and one log line.
//!
//! Fixed settings ([`StallConfig::default`]): the small sample at 40 ms, a
//! 100 ms threshold (below it the pass over every thread would fall on frames
//! a measurement counts), 10 samples per stall. A measuring instrument:
//! nothing reads it to decide.

mod capture;
mod symbols;
mod watch;
#[cfg(test)]
mod tests;

use std::fmt::Write as _;
use std::time::Duration;

pub use capture::{Sampler, Stack, ThreadSample, tls_word};
pub use symbols::Places;
pub use watch::{start, stop, watch};

/// The watchdog's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StallConfig {
    /// A gap between presents longer than this is a stall.
    pub threshold: Duration,
    /// Time between two samples of one stall.
    pub interval: Duration,
    /// Samples per stall at most.
    pub max_samples: u32,
    /// Stalls sampled per run at most; later ones only get their `end` row.
    pub max_stalls: u32,
    /// Frames kept per thread.
    pub frames: usize,
    /// How often the heartbeat is read.
    pub poll: Duration,
    /// A gap between presents longer than this gets the small sample of the
    /// frame's threads, once; `None`: no small sample.
    pub early: Option<Duration>,
    /// Small samples per run at most.
    pub max_early: u32,
}

impl Default for StallConfig {
    fn default() -> Self {
        Self {
            threshold: Duration::from_millis(100),
            interval: Duration::from_millis(50),
            max_samples: 10,
            max_stalls: 200,
            // A driver compile is 40+ frames deep inside the driver: the
            // title or host frame that asked for it lies below them.
            frames: 64,
            poll: Duration::from_millis(5),
            // Over twice a frame of 60 a second: a handful a minute in play.
            early: Some(Duration::from_millis(40)),
            max_early: 2000,
        }
    }
}


/// What the watchdog does after one heartbeat reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    /// Sample every thread: sample `index` of stall `stall`, `stalled_ns`
    /// since the last present.
    Sample { stall: u32, index: u32, stalled_ns: u64 },
    /// Stall `stall` ended: it began at `since_ns` (the last present before
    /// it) and lasted `duration_ns` (to the present that ended it).
    End { stall: u32, since_ns: u64, duration_ns: u64, samples: u32 },
    /// The frame is late, `stalled_ns` since the last present: the small
    /// sample `early` of the frame's threads.
    Early { early: u32, stalled_ns: u64 },
    /// The frame of small sample `early` ended before it became a stall.
    Late { early: u32, since_ns: u64, duration_ns: u64 },
}

#[derive(Clone, Copy, Debug)]
struct Open {
    stall: u32,
    since_ns: u64,
    samples: u32,
    next_ns: u64,
}

/// The stall state machine over heartbeat readings. Pure: the caller passes
/// the time.
#[derive(Debug)]
pub struct Detector {
    threshold_ns: u64,
    interval_ns: u64,
    max_samples: u32,
    early_ns: Option<u64>,
    max_early: u32,
    last: Option<(u64, u64)>,
    open: Option<Open>,
    stalls: u32,
    /// Small samples so far, and whether this gap had its one.
    earlies: u32,
    early: bool,
}

impl Detector {
    pub fn new(config: &StallConfig) -> Self {
        Self {
            threshold_ns: config.threshold.as_nanos() as u64,
            interval_ns: config.interval.as_nanos() as u64,
            max_samples: config.max_samples.max(1),
            early_ns: config.early.map(|early| early.as_nanos() as u64),
            max_early: config.max_early,
            last: None,
            open: None,
            stalls: 0,
            earlies: 0,
            early: false,
        }
    }

    /// One reading: `presents` at `now_ns`. Nothing happens before the first
    /// present (boot is not a stall).
    pub fn poll(&mut self, now_ns: u64, presents: u64) -> Action {
        let Some((count, at)) = self.last else {
            if presents != 0 {
                self.last = Some((presents, now_ns));
            }
            return Action::Nothing;
        };
        if presents != count {
            self.last = Some((presents, now_ns));
            let early = std::mem::take(&mut self.early);
            return match self.open.take() {
                Some(open) => Action::End {
                    stall: open.stall,
                    since_ns: open.since_ns,
                    duration_ns: now_ns.saturating_sub(open.since_ns),
                    samples: open.samples,
                },
                None if early => Action::Late { early: self.earlies, since_ns: at, duration_ns: now_ns.saturating_sub(at) },
                None => Action::Nothing,
            };
        }
        let stalled_ns = now_ns.saturating_sub(at);
        match &mut self.open {
            None if stalled_ns > self.threshold_ns => {
                self.stalls += 1;
                let stall = self.stalls;
                self.open = Some(Open { stall, since_ns: at, samples: 1, next_ns: now_ns + self.interval_ns });
                Action::Sample { stall, index: 0, stalled_ns }
            }
            Some(open) if open.samples < self.max_samples && now_ns >= open.next_ns => {
                open.samples += 1;
                open.next_ns = now_ns + self.interval_ns;
                Action::Sample { stall: open.stall, index: open.samples - 1, stalled_ns }
            }
            // A reading that comes after the threshold went to the arm above:
            // the pass over every thread starts with the same threads.
            None if !self.early && self.earlies < self.max_early && self.early_ns.is_some_and(|early| stalled_ns > early) => {
                self.early = true;
                self.earlies += 1;
                Action::Early { early: self.earlies, stalled_ns }
            }
            _ => Action::Nothing,
        }
    }
}

/// Header of `stalls.tsv`.
pub const HEADER: &str = "kind\tstall\tsample\tt_s\tms\ttid\trole\tname\tstart\tstate\twait\tcs\tnote\tframes\n";

/// A thread's part in the frame: the threads that last presented and opened
/// a frame, else by where it started (`start` as [`Places::describe`]
/// names it): the title, the host executable (`exe`), or another module.
pub fn role(tid: u32, beat: &crate::perf::Heartbeat, start: &str, exe: &str) -> &'static str {
    match (tid == beat.present_thread, tid == beat.begin_thread) {
        (true, true) => "frame",
        (true, false) => "present",
        (false, true) => "begin",
        _ if start.starts_with("title+") => "title",
        _ if !exe.is_empty() && start.starts_with(exe) => "host",
        _ => "other",
    }
}

/// `KTHREAD_STATE` as a word.
pub fn state_name(state: u32) -> &'static str {
    match state {
        0 => "init",
        1 => "ready",
        2 => "running",
        3 => "standby",
        4 => "terminated",
        5 => "waiting",
        6 => "transition",
        7 => "deferred-ready",
        _ => "?",
    }
}

/// `KWAIT_REASON` as its name. `WrAlertByThreadId` is a user-mode lock
/// (SRW lock, critical section, condition variable, `WaitOnAddress`);
/// `UserRequest` / `WrUserRequest` a wait on a handle (event, fence event,
/// `WaitForSingleObject`); `DelayExecution` a `Sleep`.
pub fn wait_name(reason: u32) -> &'static str {
    const NAMES: [&str; 42] = [
        "Executive", "FreePage", "PageIn", "PoolAllocation", "DelayExecution", "Suspended", "UserRequest",
        "WrExecutive", "WrFreePage", "WrPageIn", "WrPoolAllocation", "WrDelayExecution", "WrSuspended",
        "WrUserRequest", "WrSpare0", "WrQueue", "WrLpcReceive", "WrLpcReply", "WrVirtualMemory", "WrPageOut",
        "WrRendezvous", "WrKeyedEvent", "WrTerminated", "WrProcessInSwap", "WrCpuRateControl", "WrCalloutStack",
        "WrKernel", "WrResource", "WrPushLock", "WrMutex", "WrQuantumEnd", "WrDispatchInt", "WrPreempted",
        "WrYieldExecution", "WrFastMutex", "WrGuardedMutex", "WrRundown", "WrAlertByThreadId", "WrDeferredPreempt",
        "WrPhysicalFault", "WrIoRing", "WrMdlCache",
    ];
    NAMES.get(reason as usize).copied().unwrap_or("?")
}

/// A suspension longer than this found its thread in a kernel call.
pub const HELD: Duration = Duration::from_millis(5);

/// What tells the causes of one stall apart, in its log line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Causes {
    /// The longest suspension over [`HELD`], its thread and chain: one thread
    /// sat in a long kernel call (a memory or driver call).
    pub held: Option<(Duration, u32, String)>,
    /// The longest pass over all threads.
    pub pass: Duration,
    /// The longest oversleep of the watchdog itself: long when the whole
    /// process or machine stood still.
    pub late: Duration,
    /// Page faults read from disk between the first sample and the end.
    pub faults: Option<u32>,
}

impl Causes {
    /// The end of the stall's log line; `most` frames of the held thread.
    pub fn line(&self, most: usize) -> String {
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let mut line = format!("watchdog-late={:.0}ms longest-pass={:.0}ms hard-faults=", ms(self.late), ms(self.pass));
        let _ = match self.faults {
            Some(n) => write!(line, "{n}"),
            None => write!(line, "unknown"),
        };
        if let Some((held, tid, chain)) = &self.held {
            let top: Vec<&str> = chain.split(" < ").take(most).collect();
            let _ = write!(line, " kernel-call-thread={tid} for {:.0}ms: {}", ms(*held), top.join(" < "));
        }
        line
    }
}

/// Keeps text on one tsv field: no tabs, newlines or quotes.
pub fn clean(text: &str) -> String {
    text.chars().map(|c| if c.is_control() || c == '"' { ' ' } else { c }).collect::<String>().trim().to_string()
}

static NOTE: std::sync::OnceLock<fn(&mut String)> = std::sync::OnceLock::new();

/// Registers the text every sample's rows carry in the `note` column (the
/// app's work in flight, e.g. the pipeline compile backlog). The function is
/// called once per sample on the watchdog thread, after every thread was
/// resumed; it must read atomics only (a title thread may hold any lock).
/// The first registration wins.
pub fn set_note(note: fn(&mut String)) {
    let _ = NOTE.set(note);
}

/// The registered sample note, cleaned to one tsv field; empty without one.
pub(crate) fn sample_note() -> String {
    let mut out = String::new();
    if let Some(note) = NOTE.get() {
        note(&mut out);
    }
    clean(&out)
}

/// The threads that make the frame, for the small sample and the head of a
/// pass: the title's render, main and submit threads as the role scanner
/// named them, then the threads that last opened and presented a frame
/// (the same ones, known before the scanner's first pass).
pub fn frame_threads(beat: &crate::perf::Heartbeat) -> Vec<u32> {
    use crate::roles::{Role, threads};
    let mut out = Vec::new();
    let named = [Role::Render, Role::Main, Role::Submit].into_iter().flat_map(threads);
    for tid in named.chain([beat.begin_thread, beat.present_thread]) {
        if tid != 0 && !out.contains(&tid) {
            out.push(tid);
        }
    }
    out
}

/// What thread `tid` is in the title and what it did last, for the `note`
/// column: `as=<role>` and, for a role with a [`phase`](crate::phase),
/// `phase=<word>` at clock `now`. Empty for a thread without a title role.
pub fn doing(tid: u32, now: u64, ticks_per_ns: f64) -> String {
    use crate::roles::Role;
    let Some(role) = crate::roles::role_of(tid).filter(|role| !matches!(role, Role::Other | Role::Ours | Role::Title)) else {
        return String::new();
    };
    match crate::phase::of(role).filter(|_| crate::phase::FOLLOWED.contains(&role)) {
        Some(phase) => format!("as={} phase={}", role.name(), crate::phase::text(phase, now, ticks_per_ns)),
        None => format!("as={}", role.name()),
    }
}

/// One `sample` row (newline-terminated). `frames` is the rendered chain;
/// `extra` the sample's note ([`set_note`]), after the thread's own.
#[allow(clippy::too_many_arguments)]
pub fn sample_row(
    stall: u32,
    index: u32,
    t_s: f64,
    stalled_ms: f64,
    thread: &ThreadSample,
    role: &str,
    start: &str,
    switches: Option<u64>,
    frames: &str,
    extra: &str,
) -> String {
    row("sample", stall, index, t_s, stalled_ms, thread, role, start, switches, frames, extra)
}

/// One `early` row: a thread of small sample `early`, in the columns of a
/// `sample` row.
#[allow(clippy::too_many_arguments)]
pub fn early_row(early: u32, t_s: f64, stalled_ms: f64, thread: &ThreadSample, role: &str, start: &str, frames: &str, extra: &str) -> String {
    row("early", early, 0, t_s, stalled_ms, thread, role, start, None, frames, extra)
}

/// The `late` row of a frame that had a small sample and ended before the
/// threshold: `t_s` when the frame began, `ms` its duration.
pub fn late_row(early: u32, t_s: f64, duration_ms: f64) -> String {
    format!("late\t{early}\t1\t{t_s:.3}\t{duration_ms:.1}\t-\t-\t-\t-\t-\t-\t-\t-\t-\n")
}

#[allow(clippy::too_many_arguments)]
fn row(
    kind: &str,
    stall: u32,
    index: u32,
    t_s: f64,
    stalled_ms: f64,
    thread: &ThreadSample,
    role: &str,
    start: &str,
    switches: Option<u64>,
    frames: &str,
    extra: &str,
) -> String {
    let (state, wait) = match thread.sched {
        Some(s) if s.state == 5 => (state_name(s.state), wait_name(s.wait)),
        Some(s) => (state_name(s.state), "-"),
        None => ("-", "-"),
    };
    let cs = switches.map_or_else(|| "-".to_string(), |n| n.to_string());
    let held = if thread.stack.held >= HELD { format!("held_ms={}", thread.stack.held.as_millis()) } else { String::new() };
    let parts: Vec<&str> = [thread.stack.note, &held, extra].into_iter().filter(|part| !part.is_empty()).collect();
    let note = if parts.is_empty() { "-".to_string() } else { parts.join(" ") };
    let mut row = String::new();
    let _ = writeln!(
        row,
        "{kind}\t{stall}\t{index}\t{t_s:.3}\t{stalled_ms:.1}\t{}\t{role}\t{}\t{start}\t{state}\t{wait}\t{cs}\t{note}\t{frames}",
        thread.tid,
        clean(&thread.name),
    );
    row
}

/// The `end` row of a stall: its duration and how many samples it got.
pub fn end_row(stall: u32, samples: u32, t_s: f64, duration_ms: f64) -> String {
    format!("end\t{stall}\t{samples}\t{t_s:.3}\t{duration_ms:.1}\t-\t-\t-\t-\t-\t-\t-\t-\t-\n")
}

/// The log line of an ended stall: its duration and the frame thread's
/// innermost frames at its last sample (`frames`: rendered, ` < `-joined).
pub fn summary(stall: u32, t_s: f64, duration_ms: f64, samples: u32, frame_thread: Option<(u32, &str)>, most: usize) -> String {
    let mut line = format!("stall #{stall} t={t_s:.2}s {duration_ms:.0}ms samples={samples}");
    if let Some((tid, frames)) = frame_thread {
        let top: Vec<&str> = frames.split(" < ").take(most).collect();
        let _ = write!(line, " frame-thread={tid}: {}", top.join(" < "));
    }
    line.push_str(" (stalls.tsv)");
    line
}
