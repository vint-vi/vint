//! The words of a hitch report: one block of `hitches.txt`, one row of
//! `hitches.tsv`, the rows of `hitch-events.tsv` and the log line. Pure.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::chain::{Busy, Cause, Event, Frame, Kind, NO_CPU, Segment, Thread, remainder, union};

/// Header of `hitches.tsv`; times in ms.
pub const HEADER: &str = "frame\tt_s\twall\tmedian\tunexplained\tcode\tnamed\tgpu\tdisk\tdisplay\tpace\tsleep\twaking\tpage_faults\thard_faults\tresident_mib\tvideo_mib\tvideo_budget_mib\ttop\n";

/// Header of `hitch-events.tsv`; `ms` counts from the hitch frame's
/// start, `cpu` is the logical processor the thread was on when it ended (empty: not known).
pub const EVENTS_HEADER: &str = "hitch\ttid\trole\tkind\tname\tobject\tvalue\tms\ttook_ms\tcpu\n";

/// Where a thread was when it was looked at during a frame that ran late.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub at: u64,
    pub tid: u32,
    pub chain: String,
}

/// What another process did around the frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Other {
    pub name: String,
    pub pid: u32,
    pub cpu_ms: f64,
    pub read_mib: f64,
    pub written_mib: f64,
}

/// What the system counted; `None`: not known.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Machine {
    /// Page faults of the process in the frame, disk or not.
    pub page_faults: Option<u32>,
    /// Faults read from disk, over `window_ms`.
    pub hard_faults: Option<u32>,
    /// The time between the two readings around the frame.
    pub window_ms: f64,
    /// Resident memory at the frame's end and its change in the frame, MiB.
    pub resident: Option<(f64, f64)>,
    /// Video memory in use, its change around the frame and the budget, MiB.
    pub video: Option<(f64, f64, f64)>,
    /// Context switches over the window by thread id.
    pub switches: Vec<(u32, u32)>,
    pub others: Vec<Other>,
}

/// Everything known about one late frame.
pub struct Hitch<'a> {
    pub frame: Frame,
    pub t_s: f64,
    pub median: u64,
    pub ticks_per_ms: f64,
    pub segments: &'a [Segment],
    pub threads: &'a [Thread],
    /// The timed executes from `gpu_from`, some frames earlier, to the end.
    pub gpu: &'a [Busy],
    pub gpu_from: u64,
    pub role: &'a dyn Fn(u32) -> &'static str,
    pub looks: &'a [Look],
    /// Short waits of the frame that were looked into: how many, on which
    /// object, from where.
    pub waiters: &'a [(usize, u64, String)],
    pub machine: Machine,
}

/// The words for a cause.
fn words(cause: Cause) -> String {
    match cause {
        Cause::Named(name) => format!("in {name}"),
        Cause::Blocked(name) => format!("in {name}, blocked there (off the CPU)"),
        Cause::Code => "ran code without a name (title code or a spin)".into(),
        Cause::Gpu(lane) => format!("waited for the GPU, {lane} busy"),
        Cause::Disk(name) => format!("waited for the disk ({name})"),
        Cause::Display(name) => format!("waited for the display ({name})"),
        Cause::Pace(name) => format!("slept for the frame cap ({name})"),
        Cause::Sleep => "slept (Sleep)".into(),
        Cause::Waking => "wait ended, not running yet".into(),
        Cause::GpuIdle(name) => format!("UNEXPLAINED: waited for a submitted fence ({name}), no timed GPU work ran"),
        Cause::GpuUntimed(name) => format!("UNEXPLAINED: waited for a fence ({name}), no GPU times"),
        Cause::NeverSubmitted(name) => format!("UNEXPLAINED: waited for a fence ({name}) nobody was seen to signal"),
        Cause::NoReleaser(name) => format!("UNEXPLAINED: {name}, nobody was seen to end it"),
        Cause::TimedOut(name) => format!("UNEXPLAINED: {name} ran out of time"),
        Cause::NotRunning => "UNEXPLAINED: did not run, no wait recorded".into(),
        Cause::Unchecked => "UNEXPLAINED: no wait recorded, CPU time not known".into(),
        Cause::Lapped => "UNEXPLAINED: events overwritten".into(),
        Cause::NoEvents => "UNEXPLAINED: nothing recorded of the thread".into(),
        Cause::Circle => "UNEXPLAINED: threads waited in a circle".into(),
    }
}

/// Of how many short waits of a thread one is looked into (`who.rs`): a walk of
/// the stack costs a microsecond or two, rare enough not to change the queue.
pub(super) const ONE_IN: u32 = 16;

/// Segments and work shorter than this are summed, not listed.
const LISTED_MS: f64 = 0.1;
/// Idle stretches of the direct queue shorter than this are not listed.
const IDLE_MS: f64 = 0.5;

impl Hitch<'_> {
    fn ms(&self, ticks: u64) -> f64 {
        ticks as f64 / self.ticks_per_ms
    }

    fn wall(&self) -> f64 {
        self.ms(self.frame.end - self.frame.begin)
    }

    pub fn unexplained(&self) -> f64 {
        self.ms(remainder(self.segments))
    }

    fn at(&self, tsc: u64) -> f64 {
        (tsc as f64 - self.frame.begin as f64) / self.ticks_per_ms
    }

    /// The time per thread role and cause, longest first.
    fn totals(&self) -> Vec<(f64, String)> {
        let mut sums: BTreeMap<String, u64> = BTreeMap::new();
        for s in self.segments {
            *sums.entry(format!("{} {}", (self.role)(s.tid), words(s.cause))).or_default() += s.ticks();
        }
        let mut out: Vec<_> = sums.into_iter().map(|(what, ticks)| (self.ms(ticks), what)).collect();
        out.sort_by(|a, b| b.0.total_cmp(&a.0));
        out
    }

    /// The log line.
    pub fn line(&self) -> String {
        let mut out = format!(
            "hitch frame={} t={:.2}s wall={:.1}ms median={:.1}ms unexplained={:.1}ms:",
            self.frame.frame,
            self.t_s,
            self.wall(),
            self.ms(self.median),
            self.unexplained()
        );
        for (ms, what) in self.totals().iter().take(4) {
            let _ = write!(out, " {ms:.1}ms {what};");
        }
        out.push_str(" (hitches.txt)");
        out
    }

    /// The row of `hitches.tsv`.
    pub fn row(&self) -> String {
        let sum = |of: fn(Cause) -> bool| self.ms(self.segments.iter().filter(|s| of(s.cause)).map(Segment::ticks).sum());
        let m = &self.machine;
        let cell = |v: Option<f64>| v.map(|v| format!("{v:.0}")).unwrap_or_default();
        format!(
            "{}\t{:.4}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            self.frame.frame,
            self.t_s,
            self.wall(),
            self.ms(self.median),
            self.unexplained(),
            sum(|c| c == Cause::Code),
            sum(|c| matches!(c, Cause::Named(_) | Cause::Blocked(_))),
            sum(|c| matches!(c, Cause::Gpu(_))),
            sum(|c| matches!(c, Cause::Disk(_))),
            sum(|c| matches!(c, Cause::Display(_))),
            sum(|c| matches!(c, Cause::Pace(_))),
            sum(|c| c == Cause::Sleep),
            sum(|c| c == Cause::Waking),
            cell(m.page_faults.map(f64::from)),
            cell(m.hard_faults.map(f64::from)),
            cell(m.resident.map(|r| r.0)),
            cell(m.video.map(|v| v.0)),
            cell(m.video.map(|v| v.2)),
            self.totals().first().map(|(ms, what)| format!("{ms:.1} {what}")).unwrap_or_default(),
        )
    }

    /// The block of `hitches.txt`.
    pub fn block(&self) -> String {
        let (wall, rest) = (self.wall(), self.unexplained());
        let mut out = format!(
            "=== frame {} at {:.2} s: {wall:.2} ms (median {:.2}), explained {:.2}, UNEXPLAINED {rest:.2} ms ({:.0}%)\n",
            self.frame.frame,
            self.t_s,
            self.ms(self.median),
            wall - rest,
            if wall > 0.0 { rest / wall * 100.0 } else { 0.0 },
        );
        out.push_str("  where the time went:\n");
        for (ms, what) in self.totals() {
            let _ = writeln!(out, "    {ms:8.2} ms  {what}");
        }
        self.chain(&mut out);
        self.queues(&mut out);
        self.threads(&mut out);
        self.work(&mut out);
        self.looks(&mut out);
        self.waiters(&mut out);
        self.machine(&mut out);
        out.push('\n');
        out
    }

    fn chain(&self, out: &mut String) {
        out.push_str("  the chain to the present, in order (start in the frame, length):\n");
        let mut short = (0, 0);
        for s in self.segments {
            if self.ms(s.ticks()) < LISTED_MS {
                short = (short.0 + 1, short.1 + s.ticks());
                continue;
            }
            let _ = write!(out, "    {:8.2} {:8.2} ms  {}/{} {}", self.at(s.begin), self.ms(s.ticks()), (self.role)(s.tid), s.tid, words(s.cause));
            if s.object != 0 {
                let _ = write!(out, " [{:#x}]", s.object);
            }
            out.push('\n');
            if !s.cause.explained() {
                for (tid, e, ticks) in self.beside(s) {
                    let _ = writeln!(out, "                          meanwhile {}/{tid} {} {} {:.2} ms", (self.role)(tid), e.kind.label(), e.name, self.ms(ticks));
                }
            }
        }
        if short.0 != 0 {
            let _ = writeln!(out, "    {:8} {:8.2} ms  in {} parts under {LISTED_MS} ms", "", self.ms(short.1), short.0);
        }
    }

    /// The fences the frame's threads waited for, with the submission of their
    /// signal, and what the queues did from some frames earlier on: a late
    /// fence is late because of work submitted before the frame began.
    fn queues(&self, out: &mut String) {
        let Frame { begin, end, .. } = self.frame;
        let all = || self.threads.iter().flat_map(|t| t.events.iter().map(move |e| (t.tid, e)));
        let waited = |e: &Event| e.kind == Kind::Fence && e.start < end && e.end > begin && self.ms(e.end - e.start) >= LISTED_MS;
        out.push_str("  fences waited for on the CPU:\n");
        for (tid, e) in all().filter(|(_, e)| waited(e)) {
            let _ = write!(out, "    {:8.2} {:8.2} ms  {}/{tid} [{:#x}] value {}", self.at(e.start), self.ms(e.end - e.start), (self.role)(tid), e.object, e.value);
            let signal = all().filter(|(_, s)| s.kind == Kind::FenceSignal && s.object == e.object && s.value >= e.value).min_by_key(|(_, s)| s.value);
            let _ = match signal {
                Some((by, s)) => writeln!(out, "; signal {} submitted at {:.2} by {}/{by} on {}", s.value, self.at(s.end), (self.role)(by), if s.name.is_empty() { "a queue without a timer" } else { s.name }),
                None => writeln!(out, "; its signal was not seen submitted"),
            };
        }
        if self.gpu.is_empty() {
            out.push_str("  GPU: no times\n");
            return;
        }
        let from = self.gpu_from;
        let of = |lane: &'static str, from: u64, to: u64| {
            let inside = self.gpu.iter().filter(move |b| b.lane == lane && b.end > from && b.begin < to);
            inside.map(|b| (b.begin.max(from), b.end.min(to))).collect::<Vec<_>>()
        };
        let mut lanes: Vec<&'static str> = self.gpu.iter().map(|b| b.lane).collect();
        lanes.sort_unstable();
        lanes.dedup();
        let _ = write!(out, "  GPU from {:.2} on, busy in all and in the frame:", self.at(from));
        for lane in lanes {
            let _ = write!(out, " {lane} {:.2} / {:.2} ms;", self.ms(union(of(lane, from, end))), self.ms(union(of(lane, begin, end))));
        }
        out.push('\n');
        let mut direct = of("direct", from, end);
        direct.sort_unstable();
        let Some(mut idle_from) = direct.first().map(|d| d.1) else { return };
        for (next, until) in direct {
            if next > idle_from && self.ms(next - idle_from) >= IDLE_MS {
                let _ = write!(out, "    {:8.2} {:8.2} ms  direct idle", self.at(idle_from), self.ms(next - idle_from));
                let _ = write!(out, ", compute ran {:.2} ms of it", self.ms(union(of("compute", idle_from, next))));
                // What ended last before it went on is what it may have waited for.
                if let Some(b) = self.gpu.iter().filter(|b| b.lane != "direct" && b.end > idle_from && b.end <= next).max_by_key(|b| b.end) {
                    let _ = write!(out, "; it went on {:.3} ms after a {} execute of {:.2} ms", self.ms(next - b.end), b.lane, self.ms(b.end - b.begin));
                }
                out.push('\n');
            }
            idle_from = idle_from.max(until);
        }
        if let Some(b) = self.gpu.iter().filter(|b| b.lane != "direct").max_by_key(|b| b.end - b.begin) {
            let _ = writeln!(out, "    {:8.2} {:8.2} ms  longest {} execute", self.at(b.begin), self.ms(b.end - b.begin), b.lane);
        }
    }

    /// The longest named work and locks held on other threads during `s`.
    fn beside(&self, s: &Segment) -> Vec<(u32, &Event, u64)> {
        let mut found: Vec<_> = self
            .threads
            .iter()
            .filter(|t| t.tid != s.tid)
            .flat_map(|t| t.events.iter().map(|e| (t.tid, e)))
            .filter(|(_, e)| matches!(e.kind, Kind::Span | Kind::Held | Kind::Disk) && e.start < s.end && e.end > s.begin)
            .map(|(tid, e)| (tid, e, e.end.min(s.end) - e.start.max(s.begin)))
            .collect();
        found.sort_by_key(|(.., ticks)| std::cmp::Reverse(*ticks));
        found.truncate(3);
        found
    }

    /// The waits and the CPU time of the frame's threads and of those the
    /// chain went through.
    fn threads(&self, out: &mut String) {
        let Frame { begin, end, .. } = self.frame;
        out.push_str("  threads in the frame (waited, CPU, and the longest waits):\n");
        for t in self.threads {
            let role = (self.role)(t.tid);
            if !(matches!(role, "main" | "render" | "submit" | "record") || self.segments.iter().any(|s| s.tid == t.tid)) {
                continue;
            }
            let mut waits: Vec<&Event> = t.events.iter().filter(|e| e.kind.is_wait() && e.start < end && e.end > begin).collect();
            let waited = union(waits.iter().map(|e| (e.start.max(begin), e.end.min(end))).collect());
            let cpu = cpu(t, begin, end).map_or("?".to_owned(), |c| format!("{:.2}", self.ms(c)));
            let _ = write!(out, "    {role}/{} waited {:.2} CPU {cpu}", t.tid, self.ms(waited));
            if let Some((_, n)) = self.machine.switches.iter().find(|(tid, _)| *tid == t.tid) {
                let _ = write!(out, " switches {n} in {:.0} ms", self.machine.window_ms);
            }
            waits.sort_by_key(|e| std::cmp::Reverse(e.end - e.start));
            for e in waits.iter().take(3) {
                let _ = write!(out, "; {} {} {:.2} ms [{:#x}]", e.kind.label(), e.name, self.ms(e.end - e.start), e.object);
                if e.kind == Kind::Lock && e.value != 0 {
                    let _ = write!(out, " held by {}/{}", (self.role)(e.value as u32), e.value);
                }
            }
            if t.lapped > begin {
                out.push_str("; EARLIER EVENTS OVERWRITTEN");
            }
            out.push('\n');
        }
    }

    /// The longest named work of any thread, then the pipelines.
    fn work(&self, out: &mut String) {
        let Frame { begin, end, .. } = self.frame;
        let mut spans: Vec<(u32, &Event)> = self
            .threads
            .iter()
            .flat_map(|t| t.events.iter().map(|e| (t.tid, e)))
            .filter(|(_, e)| matches!(e.kind, Kind::Span | Kind::Held) && e.start < end && e.end > begin)
            .collect();
        spans.sort_by_key(|(_, e)| std::cmp::Reverse(e.end.min(end) - e.start.max(begin)));
        let line = |out: &mut String, tid: u32, e: &Event| {
            let _ = write!(out, "    {:8.2} {:8.2} ms  {}/{tid} {}{}", self.at(e.start), self.ms(e.end - e.start), (self.role)(tid), if e.kind == Kind::Held { "holds lock " } else { "" }, e.name);
            if e.object != 0 {
                let _ = write!(out, " [{:#x}]", e.object);
            }
            out.push('\n');
        };
        let _ = writeln!(out, "  longest work on any thread ({} pieces over 0.1 ms):", spans.len());
        for (tid, e) in spans.iter().take(12) {
            line(out, *tid, e);
        }
        let pipelines: Vec<_> = spans.iter().filter(|(_, e)| e.name.starts_with("pipeline/")).collect();
        let total: u64 = pipelines.iter().map(|(_, e)| e.end.min(end) - e.start.max(begin)).sum();
        let _ = writeln!(out, "  pipeline work: {} pieces, {:.2} ms summed over threads (nested ones count twice)", pipelines.len(), self.ms(total));
        for (tid, e) in pipelines.iter().take(12) {
            line(out, *tid, e);
        }
    }

    fn looks(&self, out: &mut String) {
        let looks: Vec<_> = self.looks.iter().filter(|l| l.at >= self.frame.begin && l.at <= self.frame.end).collect();
        if looks.is_empty() {
            return;
        }
        out.push_str("  where the frame's threads were while it ran late (innermost first):\n");
        for l in looks {
            let _ = writeln!(out, "    {:8.2} {}/{} {}", self.at(l.at), (self.role)(l.tid), l.tid, l.chain);
        }
    }

    fn waiters(&self, out: &mut String) {
        if self.waiters.is_empty() {
            return;
        }
        let _ = writeln!(out, "  who made the short waits (one in {} looked into, innermost first):", ONE_IN);
        for (n, object, chain) in self.waiters {
            let _ = writeln!(out, "    {n:5} [{object:#x}] {chain}");
        }
    }

    fn machine(&self, out: &mut String) {
        let m = &self.machine;
        let known = |v: Option<u32>| v.map_or("not known".to_owned(), |v| v.to_string());
        let _ = write!(out, "  memory: page faults {} in the frame, {} from disk in the {:.0} ms around it", known(m.page_faults), known(m.hard_faults), m.window_ms);
        if let Some((now, change)) = m.resident {
            let _ = write!(out, "; resident {now:.0} MiB ({change:+.1})");
        }
        if let Some((now, change, budget)) = m.video {
            let _ = write!(out, "; video {now:.0} of {budget:.0} MiB ({change:+.1})");
        }
        out.push('\n');
        if m.window_ms == 0.0 {
            out.push_str("  other processes: not known\n");
            return;
        }
        let _ = writeln!(out, "  other processes in the {:.0} ms around it:", m.window_ms);
        for o in &m.others {
            let _ = writeln!(out, "    {}/{} CPU {:.0} ms, read {:.1} MiB, wrote {:.1} MiB", o.name, o.pid, o.cpu_ms, o.read_mib, o.written_mib);
        }
        if m.others.is_empty() {
            out.push_str("    none with 5% of a core or 1 MiB\n");
        }
    }

    /// The rows of `hitch-events.tsv`: every event that ended in
    /// `(from, to]`, but wake-ups only where they ended a listed wait.
    pub fn events(&self, from: u64, to: u64) -> String {
        let mut waited: Vec<u64> = Vec::new();
        for e in self.threads.iter().flat_map(|t| &t.events).filter(|e| matches!(e.kind, Kind::Wait | Kind::Fence | Kind::QueueWait)) {
            waited.push(e.object);
        }
        waited.sort_unstable();
        waited.dedup();
        let mut out = String::new();
        for t in self.threads {
            for e in t.events.iter().filter(|e| e.end > from && e.end <= to && e.kind != Kind::Mark) {
                if matches!(e.kind, Kind::Signal | Kind::FenceSignal) && waited.binary_search(&e.object).is_err() {
                    continue;
                }
                let _ = writeln!(
                    out,
                    "{}\t{}\t{}\t{}\t{}\t{:#x}\t{}\t{:.3}\t{:.3}\t{}",
                    self.frame.frame,
                    t.tid,
                    (self.role)(t.tid),
                    e.kind.label(),
                    e.name,
                    e.object,
                    e.value,
                    self.at(e.start),
                    self.ms(e.end - e.start),
                    if e.cpu == NO_CPU { String::new() } else { e.cpu.to_string() }
                );
            }
        }
        out
    }
}

/// CPU time of `t` in `[begin, end)`, from the readings around it, scaled to
/// the frame where they lie outside it.
fn cpu(t: &Thread, begin: u64, end: u64) -> Option<u64> {
    let read = || t.events.iter().filter(|e| e.cycles != 0);
    let first = read().filter(|e| e.end <= begin).max_by_key(|e| e.end)?;
    let last = read().filter(|e| e.end >= end).min_by_key(|e| e.end)?;
    let ran = last.cycles.checked_sub(first.cycles)? as f64;
    let wall = last.end - first.end;
    Some(if wall == 0 { 0 } else { (ran * (end - begin) as f64 / wall as f64) as u64 })
}
