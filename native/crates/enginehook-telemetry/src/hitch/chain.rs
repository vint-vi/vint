//! From the events of the threads to the parts of one frame's wall time.
//! Pure: no clock, no thread, no system call.
//!
//! [`walk`] starts at the present, on the thread that presented, and goes back
//! to the frame's start. While the thread ran, the time is that thread's; at a
//! wait it moves to the thread that ended the wait, at the moment it did, and
//! goes on there. The segments follow each other without a gap, so they always
//! add up to the frame's wall time, and a segment nothing accounts for is one
//! of the causes [`Cause::explained`] refuses: it is never spread over the rest.

/// What an [`Event`] records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// Named work (a `timed!` scope, a call into the system layer).
    Span,
    /// A named lock held.
    Held,
    /// The thread's CPU cycles at a moment.
    Mark,
    /// A wait on `object` that another thread ended.
    Wait,
    /// A wait on `object` whose time ran out.
    TimedOut,
    /// A lock at `object`, held before by thread `value` (0: not known).
    Lock,
    /// A sleep of `value` ms.
    Sleep,
    /// A wait for the fence `object` to reach `value`.
    Fence,
    Disk,
    Display,
    Pace,
    /// The thread ended the waits on `object`.
    Signal,
    /// The thread submitted the signal of the fence `object` to `value` on the
    /// queue `name`.
    FenceSignal,
    /// The thread made the queue `name` wait until the fence `object` holds
    /// `value`, which it did not yet.
    QueueWait,
}

impl Kind {
    const ALL: [Kind; 14] = [
        Kind::Span,
        Kind::Held,
        Kind::Mark,
        Kind::Wait,
        Kind::TimedOut,
        Kind::Lock,
        Kind::Sleep,
        Kind::Fence,
        Kind::Disk,
        Kind::Display,
        Kind::Pace,
        Kind::Signal,
        Kind::FenceSignal,
        Kind::QueueWait,
    ];

    pub(super) fn from_code(code: u8) -> Kind {
        Self::ALL.get(code as usize).copied().unwrap_or(Kind::Mark)
    }

    /// The thread did not run during the event.
    pub fn is_wait(self) -> bool {
        matches!(
            self,
            Kind::Wait | Kind::TimedOut | Kind::Lock | Kind::Sleep | Kind::Fence | Kind::Disk | Kind::Display | Kind::Pace
        )
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Kind::Span => "work",
            Kind::Held => "held",
            Kind::Mark => "mark",
            Kind::Wait => "wait",
            Kind::TimedOut => "timed-out",
            Kind::Lock => "lock",
            Kind::Sleep => "sleep",
            Kind::Fence => "fence",
            Kind::Disk => "disk",
            Kind::Display => "display",
            Kind::Pace => "pace",
            Kind::Signal => "signal",
            Kind::FenceSignal => "fence-signal",
            Kind::QueueWait => "queue-wait",
        }
    }
}

/// [`Event::cpu`] of an event nobody asked the processor of.
pub const NO_CPU: u8 = 0xff;

/// One event of one thread; times in TSC ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: Kind,
    pub name: &'static str,
    pub object: u64,
    pub value: u64,
    pub start: u64,
    pub end: u64,
    /// The thread's CPU cycles at `end`; 0: not read.
    pub cycles: u64,
    /// The logical processor the thread was on when the event was kept;
    /// [`NO_CPU`]: not read.
    pub cpu: u8,
}

/// One thread's events, by their end.
#[derive(Clone, Debug, Default)]
pub struct Thread {
    pub tid: u32,
    pub events: Vec<Event>,
    /// Events before this moment were overwritten (0: none was).
    pub lapped: u64,
}

/// One presented frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub frame: u64,
    /// The previous present and this one.
    pub begin: u64,
    pub end: u64,
    /// The thread that presented.
    pub tid: u32,
}

/// The GPU ran an execute of `lane`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Busy {
    pub lane: &'static str,
    pub begin: u64,
    pub end: u64,
}

/// Where a segment's time went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cause {
    /// The thread was inside this named work.
    Named(&'static str),
    /// The thread was inside this named work and its CPU time says it did not
    /// run: the call is known, what it waited for in there is not.
    Blocked(&'static str),
    /// The thread ran code with no name here; its CPU time says it ran.
    Code,
    /// Waiting on a fence while the GPU ran this lane.
    Gpu(&'static str),
    Disk(&'static str),
    Display(&'static str),
    Pace(&'static str),
    Sleep,
    /// The wait had been ended, the thread was not running yet.
    Waking,
    /// Waiting on a submitted fence while no timed execute ran on the GPU.
    GpuIdle(&'static str),
    /// Waiting on a fence, with no GPU times for the frame.
    GpuUntimed(&'static str),
    /// Waiting on a fence whose signal was not seen submitted.
    NeverSubmitted(&'static str),
    /// A wait nobody was seen to end.
    NoReleaser(&'static str),
    /// A wait whose time ran out: what it was for did not come.
    TimedOut(&'static str),
    /// No wait recorded, and the CPU time says the thread did not run.
    NotRunning,
    /// No wait recorded, and no CPU time to tell whether the thread ran.
    Unchecked,
    /// The thread's events of that time were overwritten.
    Lapped,
    /// Nothing is recorded of the thread.
    NoEvents,
    /// The threads led to each other in a circle.
    Circle,
}

impl Cause {
    /// Whether the cause accounts for the time.
    pub fn explained(self) -> bool {
        matches!(
            self,
            Cause::Named(_)
                | Cause::Blocked(_)
                | Cause::Code
                | Cause::Gpu(_)
                | Cause::Disk(_)
                | Cause::Display(_)
                | Cause::Pace(_)
                | Cause::Sleep
                | Cause::Waking
        )
    }
}

/// A part of the frame's wall time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub begin: u64,
    pub end: u64,
    /// The thread the time is of.
    pub tid: u32,
    pub cause: Cause,
    /// The object waited on, or the id of the named work.
    pub object: u64,
}

impl Segment {
    pub fn ticks(&self) -> u64 {
        self.end - self.begin
    }
}

/// The time no cause accounts for.
pub fn remainder(segments: &[Segment]) -> u64 {
    segments.iter().filter(|s| !s.cause.explained()).map(Segment::ticks).sum()
}

/// Moves from thread to thread without going back in time before the walk
/// gives up.
const TURNS: u32 = 32;
/// CPU time missing from a stretch that still counts as run: the readings are
/// taken a little after the moments they stand for.
const SLACK: u64 = 16;

struct Walk<'a> {
    threads: &'a [Thread],
    gpu: &'a [Busy],
    begin: u64,
    out: Vec<Segment>,
}

/// The parts of `frame`'s wall time, first to last. They follow each other
/// from `frame.begin` to `frame.end`. `gpu`: the busy times of the timed
/// queues around the frame, in any order.
pub fn walk(threads: &[Thread], frame: &Frame, gpu: &[Busy]) -> Vec<Segment> {
    let mut walk = Walk { threads, gpu, begin: frame.begin, out: Vec::new() };
    let (mut at, mut tid) = (frame.end, frame.tid);
    let mut turns = 0;
    while at > frame.begin {
        let before = at;
        (at, tid) = walk.step(at, tid);
        turns = if at < before { 0 } else { turns + 1 };
        if turns > TURNS {
            walk.push(frame.begin, at, tid, Cause::Circle, 0);
            break;
        }
    }
    walk.out.reverse();
    walk.out
}

impl Walk<'_> {
    /// Adds the segment `[from, to)`, cut at the frame's start.
    fn push(&mut self, from: u64, to: u64, tid: u32, cause: Cause, object: u64) {
        let from = from.max(self.begin);
        if to <= from {
            return;
        }
        match self.out.last_mut() {
            // The walk goes backwards: this one ends where the last begins.
            Some(last) if last.begin == to && last.tid == tid && last.cause == cause && last.object == object => last.begin = from,
            _ => self.out.push(Segment { begin: from, end: to, tid, cause, object }),
        }
    }

    fn thread(&self, tid: u32) -> Option<&Thread> {
        self.threads.iter().find(|t| t.tid == tid)
    }

    /// Accounts for the time of `tid` just before `at`; answers where the
    /// walk goes on.
    fn step(&mut self, at: u64, tid: u32) -> (u64, u32) {
        let begin = self.begin;
        let Some(thread) = self.threads.iter().find(|t| t.tid == tid) else {
            self.push(begin, at, tid, Cause::NoEvents, 0);
            return (begin, tid);
        };
        // The wait that ended last before `at` (or still ran then).
        let waits = || thread.events.iter().filter(|e| e.kind.is_wait() && e.start < at);
        let newest = waits().max_by_key(|e| (e.end.min(at), std::cmp::Reverse(e.start)));
        let ran_from = newest.map_or(begin, |w| w.end.min(at)).max(begin);
        if ran_from < at {
            self.ran(thread, ran_from, at);
            return (ran_from, tid);
        }
        let Some(mut wait) = newest else { return (begin, tid) };
        // A wait of ours may hold waits of the system layer: where the outer
        // one has no releaser, the one inside may.
        let mut found = self.releaser(thread, wait, at);
        while found.is_none() && matches!(wait.kind, Kind::Wait | Kind::Lock) {
            let inner = waits().filter(|e| e.start > wait.start && e.end <= wait.end && e.end >= at.min(wait.end).saturating_sub(SLACK));
            let Some(next) = inner.min_by_key(|e| e.start) else { break };
            wait = next;
            found = self.releaser(thread, wait, at);
        }
        let from = wait.start.max(begin);
        let name = wait.name;
        let whole = match wait.kind {
            Kind::Sleep => Cause::Sleep,
            Kind::Disk => Cause::Disk(name),
            Kind::Display => Cause::Display(name),
            Kind::Pace => Cause::Pace(name),
            Kind::TimedOut => Cause::TimedOut(name),
            Kind::Fence => return self.fence(wait, at, tid),
            _ => match found {
                Some((moment, by)) => {
                    let moment = self.running_at(by, moment.min(at));
                    self.push(moment, at, tid, Cause::Waking, wait.object);
                    return (moment.max(begin), by);
                }
                None => Cause::NoReleaser(name),
            },
        };
        self.push(from, at, tid, whole, wait.object);
        (from, tid)
    }

    /// The moment and the thread that ended `wait`.
    fn releaser(&self, own: &Thread, wait: &Event, at: u64) -> Option<(u64, u32)> {
        match wait.kind {
            Kind::Lock => (wait.value != 0 && wait.value != u64::from(own.tid)).then(|| (wait.end.min(at), wait.value as u32)),
            Kind::Wait => {
                // One call may wait on several objects: one event each.
                let objects = || own.events.iter().filter(|e| e.kind == Kind::Wait && e.start == wait.start && e.end == wait.end);
                let signals = self.threads.iter().filter(|t| t.tid != own.tid).flat_map(|t| {
                    let of = |e: &&Event| {
                        e.kind == Kind::Signal && e.end >= wait.start && e.end <= wait.end && objects().any(|o| o.object == e.object)
                    };
                    t.events.iter().filter(of).map(|e| (e.end, t.tid))
                });
                signals.max()
            }
            _ => None,
        }
    }

    /// `moment`, or the start of the wait `tid` was already in then: it had
    /// released the lock before that.
    fn running_at(&self, tid: u32, moment: u64) -> u64 {
        let waits = self.thread(tid).into_iter().flat_map(|t| &t.events).filter(|e| e.kind.is_wait());
        waits.filter(|e| e.start < moment && e.end > moment).map(|e| e.start).min().unwrap_or(moment)
    }

    /// A wait on a fence: before the signal was submitted the time is the
    /// submitting thread's, after it the GPU's.
    fn fence(&mut self, wait: &Event, at: u64, tid: u32) -> (u64, u32) {
        let begin = self.begin;
        let signals = self.threads.iter().flat_map(|t| t.events.iter().map(move |e| (e, t.tid)));
        let submitted = signals
            .filter(|(e, _)| e.kind == Kind::FenceSignal && e.object == wait.object && e.value >= wait.value && e.end <= wait.end)
            .map(|(e, by)| (e.end, by))
            .min();
        let from = wait.start.max(begin);
        let Some((moment, by)) = submitted else {
            self.push(from, at, tid, Cause::NeverSubmitted(wait.name), wait.object);
            return (from, tid);
        };
        let gpu_from = moment.max(from).min(at);
        self.gpu(wait, gpu_from, at, tid);
        if moment > from && by != tid { (gpu_from, by) } else { (gpu_from, tid) }
    }

    /// `[from, to)` of a fence wait, split by what the GPU ran.
    fn gpu(&mut self, wait: &Event, from: u64, to: u64, tid: u32) {
        if self.gpu.is_empty() {
            self.push(from, to, tid, Cause::GpuUntimed(wait.name), wait.object);
            return;
        }
        let gpu = self.gpu;
        let near: Vec<&Busy> = gpu.iter().filter(|b| b.begin < to && b.end > from).collect();
        let cuts = cuts(from, to, near.iter().flat_map(|b| [b.begin, b.end]));
        for pair in cuts.windows(2).rev() {
            // The direct queue names the time where several run.
            let on = near.iter().filter(|b| b.begin <= pair[0] && b.end >= pair[1]).min_by_key(|b| (b.lane != "direct", b.lane));
            let cause = on.map_or(Cause::GpuIdle(wait.name), |b| Cause::Gpu(b.lane));
            self.push(pair[0], pair[1], tid, cause, if on.is_some() { 0 } else { wait.object });
        }
    }

    /// `thread` was in no recorded wait during `[from, to)`.
    fn ran(&mut self, thread: &Thread, from: u64, to: u64) {
        let spans: Vec<&Event> = thread.events.iter().filter(|e| e.kind == Kind::Span && e.start < to && e.end > from).collect();
        let lapped = thread.lapped.clamp(from, to);
        let edges = spans.iter().flat_map(|s| [s.start, s.end]).chain([lapped]);
        for pair in cuts(from, to, edges).windows(2).rev() {
            let (a, b) = (pair[0], pair[1]);
            let inside = spans.iter().filter(|s| s.start <= a && s.end >= b).max_by_key(|s| (s.start, std::cmp::Reverse(s.end)));
            if let Some(span) = inside {
                let hidden = missing(thread, a, b).unwrap_or(0);
                self.push(a + hidden, b, thread.tid, Cause::Named(span.name), span.object);
                self.push(a, a + hidden, thread.tid, Cause::Blocked(span.name), span.object);
            } else if b <= lapped && lapped > from {
                self.push(a, b, thread.tid, Cause::Lapped, 0);
            } else {
                // Where in the stretch it did not run is not known: at its
                // start, the segment's order says no more.
                let (hidden, cause) = match missing(thread, a, b) {
                    Some(hidden) => (hidden, Cause::NotRunning),
                    None => (b - a, Cause::Unchecked),
                };
                self.push(a + hidden, b, thread.tid, Cause::Code, 0);
                self.push(a, a + hidden, thread.tid, cause, 0);
            }
        }
    }
}

/// `from`, `to` and the edges between them, in order.
fn cuts(from: u64, to: u64, edges: impl Iterator<Item = u64>) -> Vec<u64> {
    let mut cuts: Vec<u64> = edges.filter(|e| *e > from && *e < to).chain([from, to]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    cuts
}

/// How much of `[a, b)`, a stretch in which no event starts or ends, `thread`
/// did not run: from its CPU cycles at the events around it. `None`: they were not read.
fn missing(thread: &Thread, a: u64, b: u64) -> Option<u64> {
    let read = || thread.events.iter().filter(|e| e.cycles != 0);
    let first = read().filter(|e| e.end <= a).max_by_key(|e| e.end)?;
    let last = read().filter(|e| e.end >= b).min_by_key(|e| e.end)?;
    let ran = last.cycles.checked_sub(first.cycles)?;
    // Time off the CPU may as well be in the other events between the two
    // readings; the named work around the stretch itself accounts for nothing.
    let known: Vec<(u64, u64)> = thread
        .events
        .iter()
        .filter(|e| (e.kind.is_wait() || (e.kind == Kind::Span && !(e.start <= a && e.end >= b))) && e.start < last.end && e.end > first.end)
        .map(|e| (e.start.max(first.end), e.end.min(last.end)))
        .collect();
    let wall = last.end - first.end;
    let hidden = wall.saturating_sub(ran).saturating_sub(union(known));
    Some(if hidden <= wall / SLACK { 0 } else { hidden.min(b - a) })
}

/// The time covered by the intervals.
pub(super) fn union(mut spans: Vec<(u64, u64)>) -> u64 {
    spans.sort_unstable();
    let (mut total, mut to) = (0, 0);
    for (a, b) in spans {
        total += b.max(to) - a.max(to);
        to = to.max(b);
    }
    total
}
