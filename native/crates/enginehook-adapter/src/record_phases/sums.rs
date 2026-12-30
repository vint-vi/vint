//! The sums of the render phase and their rows. Fixed room: eight recorders
//! of 256 list kinds each and one render thread, about 63 KiB.
//!
//! A sum has one writer, the thread it belongs to, which adds with a load and
//! a store: no locked instruction on the title's threads. The writer of the
//! file reads the running totals and takes the difference from the second
//! before. A longest is emptied by the writer while its thread may be
//! storing one: one may be lost, or stay a second more.

use std::cell::Cell;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use super::trace::{self, Line, Trace, What};

/// Recorders with a row of their own; the title makes five. More share the last.
pub(super) const RECORDERS: usize = 8;
/// List kinds with a row of their own; a higher kind is counted in the last.
pub(super) const KINDS: usize = 256;
/// Lengths are counted by the power of two of their ticks.
const STEPS: usize = 48;

pub(super) const HEADER: &str = "t_s\tgroup\tname\tcount\ttotal_us\tlongest_us\n";

struct Sum(AtomicU64);

impl Sum {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    #[inline(always)]
    fn add(&self, more: u64) {
        self.0.store(self.0.load(Relaxed).wrapping_add(more), Relaxed);
    }

    fn get(&self) -> u64 {
        self.0.load(Relaxed)
    }
}

struct Longest(AtomicU64);

impl Longest {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    #[inline(always)]
    fn see(&self, ticks: u64) {
        if ticks > self.0.load(Relaxed) {
            self.0.store(ticks, Relaxed);
        }
    }

    fn take(&self) -> u64 {
        self.0.swap(0, Relaxed)
    }
}

/// The step of a length: lengths below `2^step` ticks, not below `2^(step-1)`.
fn step(ticks: u64) -> usize {
    ((u64::BITS - ticks.leading_zeros()) as usize).min(STEPS - 1)
}

const BATCHES: usize = 0;
const LISTS: usize = 1;
const LIST_TICKS: usize = 2;
const WAITS: usize = 3;
const WAIT_TICKS: usize = 4;
const SPAN_TICKS: usize = 5;
const GAP_TICKS: usize = 6;

/// One recording worker of the title.
struct Recorder {
    /// Lists and their ticks, by kind.
    kinds: [[Sum; 2]; KINDS],
    kind_longest: [Longest; KINDS],
    totals: [Sum; 7],
    gap_longest: Longest,
    gaps: [Sum; STEPS],
    /// The batch it just ended: ticks in lists, the longest list, lists.
    /// Stored before the worker's done event, read by the render thread after it.
    last: [AtomicU64; 3],
}

impl Recorder {
    const fn new() -> Self {
        Self {
            kinds: [const { [const { Sum::new() }; 2] }; KINDS],
            kind_longest: [const { Longest::new() }; KINDS],
            totals: [const { Sum::new() }; 7],
            gap_longest: Longest::new(),
            gaps: [const { Sum::new() }; STEPS],
            last: [const { AtomicU64::new(0) }; 3],
        }
    }
}

/// What a recording thread keeps for the batch it is in.
pub(super) struct Own {
    slot: Cell<usize>,
    began: Cell<u64>,
    lists: Cell<u64>,
    list_ticks: Cell<u64>,
    longest: Cell<u64>,
    waits: Cell<u64>,
    wait_ticks: Cell<u64>,
    /// The traced batch it is in, 0 in any other; its own wait since its last list.
    traced: Cell<u64>,
    list_wait: Cell<u64>,
}

impl Own {
    /// Whether the batch this recorder is in is traced.
    pub(super) fn traced(&self) -> bool {
        self.traced.get() != 0
    }

    pub(super) const fn new() -> Self {
        Self {
            slot: Cell::new(usize::MAX),
            began: Cell::new(0),
            lists: Cell::new(0),
            list_ticks: Cell::new(0),
            longest: Cell::new(0),
            waits: Cell::new(0),
            wait_ticks: Cell::new(0),
            traced: Cell::new(0),
            list_wait: Cell::new(0),
        }
    }
}

const R_BATCHES: usize = 0;
const R_SPAN: usize = 1;
const R_FLOOR: usize = 2;
const R_OVER: usize = 3;
const R_LISTS: usize = 4;
const R_LIST_TICKS: usize = 5;
const R_LIST_WAITS: usize = 6;
const R_LIST_WAIT_TICKS: usize = 7;
const R_RECORDER_WAITS: usize = 8;
const R_RECORDER_WAIT_TICKS: usize = 9;
const R_BETWEEN: usize = 10;
const R_BETWEEN_TICKS: usize = 11;

/// The render thread's side of the batches.
struct Render {
    /// Start events signalled and done events waited for in the open batch.
    asked: Sum,
    answered: Sum,
    began: AtomicU64,
    ended: AtomicU64,
    /// Batches opened; the open one's number when it is traced, else 0.
    batch: AtomicU64,
    traced: AtomicU64,
    totals: [Sum; 12],
    span_longest: Longest,
    list_longest: Longest,
    spans: [Sum; STEPS],
    /// The lists the render thread records itself, by kind: count, ticks of
    /// the recording, ticks of the close and hand-on.
    serial: [[Sum; 3]; KINDS],
    serial_longest: [Longest; KINDS],
    serial_kind: AtomicUsize,
}

/// Every sum of the seam.
pub(super) struct Book {
    recorders: [Recorder; RECORDERS],
    taken: AtomicUsize,
    render: Render,
    pub(super) trace: Trace,
}

impl Book {
    pub(super) const fn new() -> Self {
        Self {
            recorders: [const { Recorder::new() }; RECORDERS],
            taken: AtomicUsize::new(0),
            render: Render {
                asked: Sum::new(),
                answered: Sum::new(),
                began: AtomicU64::new(0),
                ended: AtomicU64::new(0),
                batch: AtomicU64::new(0),
                traced: AtomicU64::new(0),
                totals: [const { Sum::new() }; 12],
                span_longest: Longest::new(),
                list_longest: Longest::new(),
                spans: [const { Sum::new() }; STEPS],
                serial: [const { [const { Sum::new() }; 3] }; KINDS],
                serial_longest: [const { Longest::new() }; KINDS],
                serial_kind: AtomicUsize::new(0),
            },
            trace: Trace::new(),
        }
    }

    /// A line of the traced batch `own` is in, on its own lane.
    #[inline(always)]
    fn line(&self, own: &Own, what: What, line: Line) {
        if own.traced() {
            self.trace.lanes[own.slot.get().min(RECORDERS - 1)].put(Line { batch: own.traced.get(), what: what as u64, ..line });
        }
    }

    /// A line of the render thread, when the open batch is traced.
    #[inline(always)]
    fn render_line(&self, what: What, line: Line) {
        let batch = self.render.traced.load(Relaxed);
        if batch != 0 {
            self.trace.lanes[trace::RENDER].put(Line { batch, what: what as u64, ..line });
        }
    }

    /// The hand-on of a list by the render thread, with the entries the title
    /// had put aside before it and after it.
    pub(super) fn handed(&self, before: u64, after: u64, from: u64, now: u64, on_cpu: u64) {
        let n = self.render.totals[R_LIST_WAITS].get();
        self.render_line(What::HandOn, Line { n, kind: before, entry: after, from, to: now, on_cpu, ..Line::default() });
    }

    /// Whether the open batch is traced (the render thread's own question).
    pub(super) fn render_traced(&self) -> bool {
        self.render.traced.load(Relaxed) != 0
    }

    #[inline(always)]
    fn of(&self, own: &Own) -> &Recorder {
        let mut slot = own.slot.get();
        if slot == usize::MAX {
            slot = self.taken.fetch_add(1, Relaxed).min(RECORDERS - 1);
            own.slot.set(slot);
        }
        &self.recorders[slot]
    }

    /// A recorder's wait for its start event, `from` to `now`: a batch begins.
    #[inline(always)]
    pub(super) fn began(&self, own: &Own, from: u64, now: u64) {
        let recorder = self.of(own);
        let gap = now.saturating_sub(from);
        recorder.totals[GAP_TICKS].add(gap);
        recorder.gap_longest.see(gap);
        recorder.gaps[step(gap)].add(1);
        own.began.set(now);
        for cell in [&own.lists, &own.list_ticks, &own.longest, &own.waits, &own.wait_ticks, &own.list_wait] {
            cell.set(0);
        }
        // Set by the render thread before the start signal this wait ended with.
        own.traced.set(self.render.traced.load(Relaxed));
        self.line(own, What::StartWait, Line { from, to: now, ..Line::default() });
    }

    /// A recorder's wait for the event of the list it took.
    #[inline(always)]
    pub(super) fn waited(&self, own: &Own, from: u64, now: u64) {
        own.waits.set(own.waits.get() + 1);
        own.wait_ticks.set(own.wait_ticks.get() + now.saturating_sub(from));
        own.list_wait.set(own.list_wait.get() + now.saturating_sub(from));
    }

    /// A recorder recorded one list of `kind`, the ring's `entry`, with
    /// `on_cpu` ticks on the processor (read only in a traced batch).
    #[inline(always)]
    pub(super) fn listed(&self, own: &Own, kind: u32, from: u64, now: u64, entry: u64, on_cpu: u64, parts: u32) {
        self.line(own, What::List, Line { n: parts.into(), kind: kind.into(), entry, wait: own.list_wait.replace(0), from, to: now, on_cpu, ..Line::default() });
        let recorder = self.of(own);
        let ticks = now.saturating_sub(from);
        let kind = (kind as usize).min(KINDS - 1);
        recorder.kinds[kind][0].add(1);
        recorder.kinds[kind][1].add(ticks);
        recorder.kind_longest[kind].see(ticks);
        own.lists.set(own.lists.get() + 1);
        own.list_ticks.set(own.list_ticks.get() + ticks);
        own.longest.set(own.longest.get().max(ticks));
    }

    /// The render thread recorded a list of `kind` itself.
    #[inline(always)]
    pub(super) fn serial(&self, kind: u32, from: u64, now: u64) {
        let (kind, ticks) = ((kind as usize).min(KINDS - 1), now.saturating_sub(from));
        let render = &self.render;
        render.serial[kind][0].add(1);
        render.serial[kind][1].add(ticks);
        render.serial_longest[kind].see(ticks);
        render.serial_kind.store(kind, Relaxed);
    }

    /// The render thread closed and handed on the list it has just recorded.
    #[inline(always)]
    pub(super) fn serial_closed(&self, from: u64, now: u64) {
        let render = &self.render;
        render.serial[render.serial_kind.load(Relaxed)][2].add(now.saturating_sub(from));
    }

    /// A recorder took the empty entry that ends its batch; its done event follows.
    #[inline(always)]
    pub(super) fn ended(&self, own: &Own, now: u64) {
        let recorder = self.of(own);
        recorder.totals[BATCHES].add(1);
        recorder.totals[LISTS].add(own.lists.get());
        recorder.totals[LIST_TICKS].add(own.list_ticks.get());
        recorder.totals[WAITS].add(own.waits.get());
        recorder.totals[WAIT_TICKS].add(own.wait_ticks.get());
        recorder.totals[SPAN_TICKS].add(now.saturating_sub(own.began.get()));
        recorder.last[0].store(own.list_ticks.get(), Relaxed);
        recorder.last[1].store(own.longest.get(), Relaxed);
        recorder.last[2].store(own.lists.get(), Relaxed);
        self.line(own, What::Done, Line { to: now, ..Line::default() });
    }

    /// The render thread signals a recorder's start event: the first of a
    /// batch opens it, in presented frame `frame`.
    #[inline(always)]
    pub(super) fn asked(&self, now: u64, frame: u64) {
        let render = &self.render;
        if render.asked.get() == 0 {
            let batch = render.batch.load(Relaxed) + 1;
            render.batch.store(batch, Relaxed);
            render.traced.store(if trace::traced(frame) { batch } else { 0 }, Relaxed);
            self.render_line(What::Open, Line { n: frame, to: now, ..Line::default() });
            render.began.store(now, Relaxed);
            let ended = render.ended.load(Relaxed);
            if ended != 0 {
                render.totals[R_BETWEEN].add(1);
                render.totals[R_BETWEEN_TICKS].add(now.saturating_sub(ended));
            }
        }
        render.asked.add(1);
    }

    /// The render thread's wait for the event of one list of the batch.
    #[inline(always)]
    pub(super) fn list_waited(&self, from: u64, now: u64) {
        self.render_line(What::ListWait, Line { n: self.render.totals[R_LIST_WAITS].get(), from, to: now, ..Line::default() });
        self.render.totals[R_LIST_WAITS].add(1);
        self.render.totals[R_LIST_WAIT_TICKS].add(now.saturating_sub(from));
    }

    /// The render thread's wait for one recorder's done event; the last one
    /// closes the batch, and every recorder has stored its part by then.
    /// Answers the batch's start when this wait closed it.
    #[inline(always)]
    pub(super) fn recorder_waited(&self, from: u64, now: u64) -> Option<u64> {
        let render = &self.render;
        self.render_line(What::RecorderWait, Line { n: render.answered.get(), from, to: now, ..Line::default() });
        render.totals[R_RECORDER_WAITS].add(1);
        render.totals[R_RECORDER_WAIT_TICKS].add(now.saturating_sub(from));
        render.answered.add(1);
        let asked = render.asked.get();
        if asked == 0 || render.answered.get() < asked {
            return None;
        }
        let (mut ticks, mut longest, mut lists) = (0u64, 0u64, 0u64);
        for recorder in &self.recorders[..self.taken.load(Relaxed).min(RECORDERS)] {
            ticks += recorder.last[0].load(Relaxed);
            longest = longest.max(recorder.last[1].load(Relaxed));
            lists += recorder.last[2].load(Relaxed);
        }
        let span = now.saturating_sub(render.began.load(Relaxed));
        // No order of the lists ends the batch sooner than its longest list,
        // or than its lists shared evenly among the recorders.
        let floor = longest.max(ticks / asked);
        render.totals[R_BATCHES].add(1);
        render.totals[R_SPAN].add(span);
        render.totals[R_FLOOR].add(floor);
        render.totals[R_OVER].add(span.saturating_sub(floor));
        render.totals[R_LISTS].add(lists);
        render.totals[R_LIST_TICKS].add(ticks);
        render.span_longest.see(span);
        render.list_longest.see(longest);
        render.spans[step(span)].add(1);
        render.asked.0.store(0, Relaxed);
        render.answered.0.store(0, Relaxed);
        render.ended.store(now, Relaxed);
        self.render_line(What::Close, Line { to: now, ..Line::default() });
        render.traced.store(0, Relaxed);
        Some(render.began.load(Relaxed))
    }

    /// The rows of the second that ends now: what was added since the rows
    /// before. `frames` is the running count of presented frames.
    pub(super) fn rows(&self, second: u64, frames: u64, ticks_per_us: f64, before: &mut Before, out: &mut String) {
        before.at = 0;
        let us = |ticks: u64| (ticks as f64 / ticks_per_us).round() as u64;
        let mut row = |group: &str, name: std::fmt::Arguments<'_>, count: u64, ticks: u64, longest: u64| {
            if count != 0 || ticks != 0 {
                let _ = writeln!(out, "{second}\t{group}\t{name}\t{count}\t{}\t{}", us(ticks), us(longest));
            }
        };
        row("frames", format_args!("presented"), before.since(frames), 0, 0);
        for kind in 0..KINDS {
            let (mut count, mut ticks, mut longest) = (0, 0, 0);
            for recorder in &self.recorders {
                count += before.since(recorder.kinds[kind][0].get());
                ticks += before.since(recorder.kinds[kind][1].get());
                longest = longest.max(recorder.kind_longest[kind].take());
            }
            row("list", format_args!("{kind}"), count, ticks, longest);
        }
        let mut gaps = [0u64; STEPS];
        for (index, recorder) in self.recorders.iter().enumerate() {
            let t: [u64; 7] = std::array::from_fn(|i| before.since(recorder.totals[i].get()));
            row("recorder", format_args!("{index} lists"), t[LISTS], t[LIST_TICKS], 0);
            row("recorder", format_args!("{index} own-waits"), t[WAITS], t[WAIT_TICKS], 0);
            // In a batch and neither in a list nor in a list's own wait: at the ring.
            row("recorder", format_args!("{index} at-ring"), t[BATCHES], t[SPAN_TICKS].saturating_sub(t[LIST_TICKS] + t[WAIT_TICKS]), 0);
            row("recorder", format_args!("{index} between-batches"), t[BATCHES], t[GAP_TICKS], recorder.gap_longest.take());
            for (sum, gap) in gaps.iter_mut().zip(&recorder.gaps) {
                *sum += before.since(gap.get());
            }
        }
        let render = &self.render;
        let t: [u64; 12] = std::array::from_fn(|i| before.since(render.totals[i].get()));
        row("batch", format_args!("span"), t[R_BATCHES], t[R_SPAN], render.span_longest.take());
        row("batch", format_args!("lists"), t[R_LISTS], t[R_LIST_TICKS], render.list_longest.take());
        row("batch", format_args!("floor"), t[R_BATCHES], t[R_FLOOR], 0);
        row("batch", format_args!("over-floor"), t[R_BATCHES], t[R_OVER], 0);
        row("render", format_args!("waits-list"), t[R_LIST_WAITS], t[R_LIST_WAIT_TICKS], 0);
        row("render", format_args!("waits-recorder"), t[R_RECORDER_WAITS], t[R_RECORDER_WAIT_TICKS], 0);
        row("render", format_args!("between-batches"), t[R_BETWEEN], t[R_BETWEEN_TICKS], 0);
        for (kind, (sums, longest)) in render.serial.iter().zip(&render.serial_longest).enumerate() {
            let count = before.since(sums[0].get());
            row("serial", format_args!("{kind}"), count, before.since(sums[1].get()), longest.take());
            row("serial-close", format_args!("{kind}"), count, before.since(sums[2].get()), 0);
        }
        // By length: `count` lengths below the name's microseconds, not below half of it.
        for (index, (gap, span)) in gaps.iter().zip(&render.spans).enumerate() {
            let below = us(1u64 << index);
            row("between-batches-below-us", format_args!("{below}"), *gap, 0, 0);
            row("batch-span-below-us", format_args!("{below}"), before.since(span.get()), 0, 0);
        }
    }
}

/// The running totals at the rows before.
#[derive(Default)]
pub(super) struct Before {
    was: Vec<u64>,
    at: usize,
}

impl Before {
    fn since(&mut self, now: u64) -> u64 {
        if self.at == self.was.len() {
            self.was.push(0);
        }
        let more = now.wrapping_sub(self.was[self.at]);
        self.was[self.at] = now;
        self.at += 1;
        more
    }
}
