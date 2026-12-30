//! The batch's label segments: one execute per segment of units (one unit
//! per part of each list), cut right before a unit with a wait the queue
//! does not meet and right after a unit that writes a label another queue
//! waits on; any other signal at the end of its segment. Device-free.

use enginehook_core::timeline::Met;
use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;

use super::submission::{each_unit, label_segments, segment_labels, segments, Submitted, MIN_OVERLAP_WORK};
use super::*;
use crate::console::labels::{compute_queue, LabelSet, LabelSync, LabelWaiters, ListLabels, WaitAnswer, DIRECT_QUEUE, LABELS};

/// A plan's fence reader that sees no label completed yet.
const NO_FENCE: &dyn Fn(u8, u64) -> bool = &|_, _| false;

/// What one queue already runs after, as the timeline knows it of its queues.
struct QueueCover {
    queue: u8,
    values: [std::cell::Cell<u64>; LABELS],
}

impl QueueCover {
    fn new() -> Self {
        Self::for_queue(DIRECT_QUEUE)
    }
    fn for_queue(queue: u8) -> Self {
        Self { queue, values: [const { std::cell::Cell::new(0) }; LABELS] }
    }
    fn queue(&self) -> u8 {
        self.queue
    }
    fn covers(&self, label: u8, value: u64) -> bool {
        self.values[usize::from(label)].get() >= value
    }
    fn raise(&self, label: u8, value: u64) {
        let held = &self.values[usize::from(label)];
        held.set(held.get().max(value));
    }
}

/// The product's plan on a queue that runs after `cover`, with the values
/// `done` says the GPU completed.
fn plan_segments(
    lists: &[&mut dyn Submitted],
    cover: &QueueCover,
    waiters: &LabelWaiters,
    done: &dyn Fn(u8, u64) -> bool,
) -> Result<u128> {
    submission::plan_segments(lists, cover.queue, waiters, &mut |label, value| {
        Ok(if cover.covers(label, value) {
            Met::Behind
        } else if done(label, value) {
            cover.raise(label, value);
            Met::Completed
        } else {
            Met::Open
        })
    })
}

/// The product's plan where nothing completed and `written` names the values
/// some submission already made writes.
fn plan_written(lists: &[&mut dyn Submitted], cover: &QueueCover, waiters: &LabelWaiters, written: &dyn Fn(u8, u64) -> bool) -> u128 {
    submission::plan_segments(lists, cover.queue, waiters, &mut |label, value| {
        Ok(if cover.covers(label, value) {
            Met::Behind
        } else if written(label, value) {
            Met::Open
        } else {
            Met::Unwritten
        })
    })
    .unwrap()
}

/// The calls of one queue.
trait SegmentHost {
    fn wait(&mut self, label: u8, value: u64);
    fn execute(&mut self, units: std::ops::Range<usize>);
    fn signal(&mut self, label: u8, value: u64);
}

/// The calls the timeline makes for a planned batch: per segment the waits
/// `cover` does not hold, the execute, the writes.
fn issue_segments(lists: &[&mut dyn Submitted], count: usize, splits: u128, cover: &QueueCover, host: &mut dyn SegmentHost) {
    for units in segments(splits, count) {
        let (mut waits, mut writes) = (Vec::new(), Vec::new());
        segment_labels(lists, units.clone(), &mut waits, &mut writes).unwrap();
        for (label, value) in waits {
            if !cover.covers(label, value) {
                cover.raise(label, value);
                host.wait(label, value);
            }
        }
        host.execute(units);
        for (label, value) in writes {
            cover.raise(label, value);
            host.signal(label, value);
        }
    }
}

/// A list stand-in that only carries label sets, one per part.
/// The flag: it holds host commands.
struct Labelled(std::sync::Mutex<ListLabels>, bool);

impl Labelled {
    /// `record` gets the current part and a cut: `cut` ends the part as the
    /// console list does at a late wait.
    fn new(record: impl FnOnce(&mut ListLabels)) -> Self {
        let mut labels = ListLabels::new();
        record(&mut labels);
        Labelled(std::sync::Mutex::new(labels), true)
    }
}

impl Submitted for Labelled {
    fn faulted(&self) -> bool {
        false
    }
    fn sealed(&self) -> bool {
        false
    }
    fn parts(&self) -> usize {
        self.0.lock().unwrap().ended.len() + 1
    }
    fn handle(&self, _: usize) -> Result<ID3D12CommandList> {
        Err(submission::named("console-list-native-missing"))
    }
    fn close_for_submission(&mut self) -> Result<()> {
        Ok(())
    }
    fn ready(&self) -> Result<()> {
        Ok(())
    }
    fn submitted_value(&self) -> u64 {
        0
    }
    fn mark_submitted(&mut self, _: u64) {}
    fn read_labels(
        &self,
        part: usize,
        read: &mut dyn FnMut(&crate::console::labels::LabelSync) -> std::result::Result<(), &'static str>,
    ) -> std::result::Result<(), &'static str> {
        let labels = self.0.lock().unwrap();
        read(labels.part(part).unwrap_or(&crate::console::labels::LabelSync::EMPTY))
    }
    fn clear_labels(&self) {
        self.0.lock().unwrap().clear();
    }
    fn work(&self, part: usize) -> u32 {
        self.0.lock().unwrap().part_work(part)
    }
    fn has_commands(&self, _: usize) -> bool {
        self.1
    }
}

#[test]
fn segments_cover_the_batch_in_order() {
    assert_eq!(segments(0, 3).collect::<Vec<_>>(), vec![0..3]);
    assert_eq!(segments(0b100, 4).collect::<Vec<_>>(), vec![0..2, 2..4]);
    assert_eq!(segments(0b1010, 4).collect::<Vec<_>>(), vec![0..1, 1..3, 3..4]);
    assert_eq!(segments(0, 0).count(), 0);
    // Past the former 32-bit mask: a batch of more than 32 units.
    assert_eq!(segments(1 << 40, 41).collect::<Vec<_>>(), vec![0..40, 40..41]);
}

/// The engine's fork/join in one batch: compute list A writes the join label,
/// list B waits on the next fork label. B's wait must follow A's signal, so B
/// starts a new execute; a list that only writes or only waits first does not.
#[test]
fn a_wait_after_an_earlier_write_of_the_batch_starts_a_new_execute() {
    let mut first = Labelled::new(|labels| {
        assert_eq!(labels.current.record_wait(13, 0x452), Ok(WaitAnswer::Pending));
        labels.current.record_write(14, 0x452).unwrap();
    });
    let mut second = Labelled::new(|labels| {
        labels.current.record_wait(15, 0x452).unwrap();
    });
    let mut third = Labelled::new(|labels| {
        labels.current.record_write(16, 0x452).unwrap();
    });
    let mut fourth = Labelled::new(|labels| {
        labels.current.record_wait(17, 0x452).unwrap();
    });
    let lists: [&mut dyn Submitted; 4] = [&mut first, &mut second, &mut third, &mut fourth];
    let splits = label_segments(&lists).unwrap();
    assert_eq!(splits, 0b1010);
    assert_eq!(segments(splits, 4).collect::<Vec<_>>(), vec![0..1, 1..3, 3..4]);
}

/// The live stop's shape: a direct list writes label 6, then waits late on
/// label 13 (another queue's producer, which itself waits on label 6). The
/// list was cut at the wait: part 0 executes and signals 6, then the queue
/// waits on 13 and part 1 executes. The earlier list's write has no other
/// waiter: it joins part 0's execute and is signalled with it.
#[test]
fn a_cut_list_executes_its_parts_with_the_late_wait_between() {
    let mut before = Labelled::new(|labels| labels.current.record_write(2, 0x3F7).unwrap());
    let mut cut = Labelled::new(|labels| {
        labels.current.record_write(6, 0x3F7).unwrap();
        assert_eq!(labels.current.record_wait(13, 0x3F7), Ok(WaitAnswer::Late));
        labels.end_part();
        assert_eq!(labels.current.record_wait(13, 0x3F7), Ok(WaitAnswer::Pending));
    });
    let mut after = Labelled::new(|_| {});
    let lists: [&mut dyn Submitted; 3] = [&mut before, &mut cut, &mut after];
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), NO_FENCE).unwrap();
    // Units: 0 = before, 1 = cut part 0, 2 = cut part 1, 3 = after.
    assert_eq!(splits, 0b100);
    assert_eq!(
        issued(&lists, splits, &cover),
        vec!["execute 0..2", "signal 2=0x3f7", "signal 6=0x3f7", "wait 13>=0x3f7", "execute 2..4"]
    );
    // With a waiter on 2 elsewhere, 2's signal precedes part 0.
    let (waiters, cover) = (LabelWaiters::new(), QueueCover::new());
    waiters.record(2, 0x3F6, compute_queue(0));
    let splits = plan_segments(&lists, &cover, &waiters, NO_FENCE).unwrap();
    assert_eq!(splits, 0b110);
    assert_eq!(
        issued(&lists, splits, &cover),
        vec!["execute 0..1", "signal 2=0x3f7", "execute 1..2", "signal 6=0x3f7", "wait 13>=0x3f7", "execute 2..4"]
    );
}

/// The calls as text.
struct Recorder(Vec<String>);

impl SegmentHost for Recorder {
    fn wait(&mut self, label: u8, value: u64) {
        self.0.push(format!("wait {label}>={value:#x}"));
    }
    fn execute(&mut self, units: std::ops::Range<usize>) {
        self.0.push(format!("execute {units:?}"));
    }
    fn signal(&mut self, label: u8, value: u64) {
        self.0.push(format!("signal {label}={value:#x}"));
    }
}

/// The host calls of a planned batch, in issue order.
fn issued(lists: &[&mut dyn Submitted], splits: u128, cover: &QueueCover) -> Vec<String> {
    let count = lists.iter().map(|list| list.parts()).sum();
    let mut host = Recorder(Vec::new());
    issue_segments(lists, count, splits, cover, &mut host);
    host.0
}

/// The batch's lists as the submission's slice.
fn as_lists(lists: &mut [Labelled]) -> Vec<&mut dyn Submitted> {
    lists.iter_mut().map(|list| list as &mut dyn Submitted).collect()
}

/// The measured stall: independent lists, then one that waits on another
/// queue's label. Its wait sits right before it; the earlier lists execute
/// without it (the former plan waited before all of them).
#[test]
fn a_wait_is_issued_right_before_the_unit_that_needs_it() {
    let mut all: Vec<Labelled> = (0..4).map(|_| Labelled::new(|_| {})).collect();
    all.push(Labelled::new(|labels| {
        labels.current.record_wait(20, 9).unwrap();
    }));
    all.push(Labelled::new(|_| {}));
    let lists = as_lists(&mut all);
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), NO_FENCE).unwrap();
    assert_eq!(splits, 1 << 4);
    assert_eq!(issued(&lists, splits, &cover), vec!["execute 0..4", "wait 20>=0x9", "execute 4..6"]);
}

/// A write another queue waits on is signalled right after its unit,
/// before later independent units: the consumer starts without them. A
/// waiter of this queue itself, or one too old, does not cut.
#[test]
fn a_signal_is_issued_right_after_the_unit_that_wrote_it() {
    let mut all = vec![Labelled::new(|labels| labels.current.record_write(21, 4).unwrap())];
    all.extend((0..3).map(|_| Labelled::new(|_| {})));
    let lists = as_lists(&mut all);
    let waiters = LabelWaiters::new();
    waiters.record(21, 3, compute_queue(1));
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &waiters, NO_FENCE).unwrap();
    assert_eq!(splits, 0b10);
    assert_eq!(issued(&lists, splits, &cover), vec!["execute 0..1", "signal 21=0x4", "execute 1..4"]);
    // The waiter is this queue itself: no cut.
    let own = QueueCover::for_queue(compute_queue(1));
    assert_eq!(plan_segments(&lists, &own, &waiters, NO_FENCE).unwrap(), 0);
    // The other queue last waited too long ago: no cut.
    let mut later = vec![Labelled::new(|labels| labels.current.record_write(21, 40).unwrap()), Labelled::new(|_| {})];
    let later = as_lists(&mut later);
    let old = LabelWaiters::new();
    old.record(21, 40 - crate::console::labels::WAITER_RECENT - 1, compute_queue(1));
    assert_eq!(plan_segments(&later, &QueueCover::new(), &old, NO_FENCE).unwrap(), 0);
    old.record(21, 40 - crate::console::labels::WAITER_RECENT, compute_queue(1));
    assert_eq!(plan_segments(&later, &QueueCover::new(), &old, NO_FENCE).unwrap(), 0b10);
}

/// A batch of lists that all write labels nobody else waits on is one
/// execute, its signals after it, in unit order.
#[test]
fn writes_with_no_foreign_waiter_issue_one_execute() {
    let mut all: Vec<Labelled> = (0..8u8).map(|i| Labelled::new(move |labels| labels.current.record_write(90 + i, 5).unwrap())).collect();
    let lists = as_lists(&mut all);
    let cover = QueueCover::new();
    // A waiter on one of them from this same queue changes nothing.
    let waiters = LabelWaiters::new();
    waiters.record(93, 5, cover.queue());
    let splits = plan_segments(&lists, &cover, &waiters, NO_FENCE).unwrap();
    assert_eq!(splits, 0);
    let mut want = vec!["execute 0..8".to_string()];
    want.extend((0..8).map(|i| format!("signal {}=0x5", 90 + i)));
    assert_eq!(issued(&lists, splits, &cover), want);
}

/// Consecutive waiting units that write nothing share one execute, their
/// waits issued together before it; a waiting unit after independent work
/// or after a write still cuts.
#[test]
fn consecutive_waits_merge() {
    let wait = |label: u8| Labelled::new(move |labels| {
        labels.current.record_wait(label, 1).unwrap();
    });
    let mut all = vec![wait(100), wait(101), wait(102), Labelled::new(|_| {}), wait(103), wait(104)];
    all.push(Labelled::new(|labels| labels.current.record_write(105, 1).unwrap()));
    all.push(wait(106));
    let lists = as_lists(&mut all);
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), NO_FENCE).unwrap();
    assert_eq!(splits, (1 << 4) | (1 << 7));
    assert_eq!(
        issued(&lists, splits, &cover),
        vec![
            "wait 100>=0x1", "wait 101>=0x1", "wait 102>=0x1", "execute 0..4",
            "wait 103>=0x1", "wait 104>=0x1", "execute 4..7", "signal 105=0x1",
            "wait 106>=0x1", "execute 7..8",
        ]
    );
}

/// A wait the queue already meets cuts nothing: one the queue waited for or
/// signalled before the batch, or one an earlier unit of the same batch
/// signals or waits for.
#[test]
fn a_met_wait_cuts_nothing() {
    let cover = QueueCover::new();
    cover.raise(30, 7);
    let mut first = Labelled::new(|labels| {
        labels.current.record_wait(30, 7).unwrap();
    });
    let mut waits = Labelled::new(|labels| {
        labels.current.record_wait(31, 2).unwrap();
    });
    let mut again = Labelled::new(|labels| {
        labels.current.record_wait(31, 1).unwrap();
    });
    let mut writes = Labelled::new(|labels| labels.current.record_write(32, 3).unwrap());
    let mut reads = Labelled::new(|labels| {
        labels.current.record_wait(32, 3).unwrap();
    });
    let lists: [&mut dyn Submitted; 5] = [&mut first, &mut waits, &mut again, &mut writes, &mut reads];
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), NO_FENCE).unwrap();
    // 1: the wait on 31; 4: the wait on 32, met only by the segment's own
    // pending write: its signal and the execute boundary go first.
    assert_eq!(splits, 0b10010);
    assert_eq!(
        issued(&lists, splits, &cover),
        vec!["execute 0..1", "wait 31>=0x2", "execute 1..4", "signal 32=0x3", "execute 4..5"]
    );
}

/// One queue op of the two-queue model.
#[derive(Clone, Copy, Debug)]
enum Op {
    Wait(u8, u64),
    Run(usize),
    Signal(u8, u64),
}

/// The calls as ops, each execute expanded into its units.
struct Ops(Vec<Op>);

impl SegmentHost for Ops {
    fn wait(&mut self, label: u8, value: u64) {
        self.0.push(Op::Wait(label, value));
    }
    fn execute(&mut self, units: std::ops::Range<usize>) {
        self.0.extend(units.map(Op::Run));
    }
    fn signal(&mut self, label: u8, value: u64) {
        self.0.push(Op::Signal(label, value));
    }
}

/// The ops one batch issues on a fresh queue `queue` under `splits`.
fn ops_on(lists: &[&mut dyn Submitted], splits: u128, queue: u8) -> Vec<Op> {
    let cover = QueueCover::for_queue(queue);
    let count = lists.iter().map(|list| list.parts()).sum();
    let mut host = Ops(Vec::new());
    issue_segments(lists, count, splits, &cover, &mut host);
    host.0
}

/// The ops one batch issues on a fresh direct queue under `splits`.
fn ops(lists: &[&mut dyn Submitted], splits: u128) -> Vec<Op> {
    ops_on(lists, splits, DIRECT_QUEUE)
}

/// The plan of a fresh queue `queue` against `waiters`.
fn plan_on(lists: &[&mut dyn Submitted], queue: u8, waiters: &LabelWaiters) -> u128 {
    plan_segments(lists, &QueueCover::for_queue(queue), waiters, NO_FENCE).unwrap()
}

/// One execute per unit: the unit order itself, the reference schedule.
fn per_unit(lists: &[&mut dyn Submitted]) -> u128 {
    let count: usize = lists.iter().map(|list| list.parts()).sum();
    (0..count).fold(0, |splits, unit| splits | (1 << unit))
}

/// The former whole-segment plan: cut only before a waiting unit once the
/// segment wrote (every wait before the segment, every signal after it).
fn former_segments(lists: &[&mut dyn Submitted]) -> u128 {
    let mut splits = 0u128;
    let mut segment_writes = false;
    each_unit(lists, 0..submission::SUBMIT_UNITS, &mut |unit, list, part| {
        list.read_labels(part, &mut |sync| {
            if sync.waits_any() && segment_writes {
                splits |= 1 << unit;
                segment_writes = false;
            }
            segment_writes |= !sync.writes.is_empty();
            Ok(())
        })
        .map_err(submission::named)
    })
    .unwrap();
    splits
}

/// Two GPU queues: each runs one unit per tick; a wait passes once its fence
/// reached the value at the start of the tick, a signal lands as the unit
/// before it ends.
/// Answers each queue's unit start ticks, or `None` on a deadlock. Each
/// unit's own waits are checked against the fences when it starts.
fn run_two_queues(queues: [(&[Op], &[&mut dyn Submitted]); 2]) -> Option<[Vec<usize>; 2]> {
    run_two_queues_from([0; 128], queues)
}

/// [`run_two_queues`] from fences already completed at `fences`.
fn run_two_queues_from(mut fences: [u64; 128], queues: [(&[Op], &[&mut dyn Submitted]); 2]) -> Option<[Vec<usize>; 2]> {
    let mut heads = [0usize; 2];
    let mut starts: [Vec<usize>; 2] = [Vec::new(), Vec::new()];
    let mut tick = 0;
    while heads.iter().zip(&queues).any(|(head, (ops, _))| *head < ops.len()) {
        let seen = fences;
        let mut progressed = false;
        for (q, (ops, lists)) in queues.iter().enumerate() {
            while let Some(op) = ops.get(heads[q]).copied() {
                match op {
                    Op::Wait(label, value) if seen[usize::from(label)] >= value => {}
                    Op::Wait(..) => break,
                    Op::Signal(label, value) => {
                        fences[usize::from(label)] = fences[usize::from(label)].max(value);
                    }
                    Op::Run(unit) => {
                        each_unit(lists, unit..unit + 1, &mut |_, list, part| {
                            list.read_labels(part, &mut |sync| {
                                for (label, value) in sync.waits.entries() {
                                    assert!(seen[usize::from(label)] >= value, "unit {unit} of queue {q} ran before its wait");
                                }
                                Ok(())
                            })
                            .map_err(submission::named)
                        })
                        .unwrap();
                        starts[q].push(tick);
                        heads[q] += 1;
                        progressed = true;
                        // The signals right after the unit land as it ends:
                        // the other queue sees them from the next tick.
                        while let Some(Op::Signal(label, value)) = ops.get(heads[q]).copied() {
                            fences[usize::from(label)] = fences[usize::from(label)].max(value);
                            heads[q] += 1;
                        }
                        break;
                    }
                }
                heads[q] += 1;
                progressed = true;
            }
        }
        if !progressed {
            return None;
        }
        tick += 1;
    }
    Some(starts)
}

/// The engine's fork/join across a direct and a compute queue with waits
/// and signals interleaved: direct forks (writes 40), runs independent
/// work, then joins on compute's 41 and writes 42; compute waits on 40,
/// writes 41, then waits late on direct's 42. The first frame plans with no
/// known waiter (every signal deferred to its segment's end) and completes;
/// the next frame knows compute waits on 40 and cuts there. Both plans
/// complete in order; the warm plan overlaps the queues where the former one
/// ran compute only after direct's independent work.
#[test]
fn two_queues_overlap_with_the_exact_plan() {
    let direct = || {
        let mut lists = vec![Labelled::new(|labels| labels.current.record_write(40, 1).unwrap())];
        lists.extend((0..4).map(|_| Labelled::new(|_| {})));
        lists.push(Labelled::new(|labels| {
            labels.current.record_wait(41, 1).unwrap();
            labels.current.record_write(42, 1).unwrap();
        }));
        lists
    };
    let compute = || {
        vec![
            Labelled::new(|labels| {
                labels.current.record_wait(40, 1).unwrap();
                labels.current.record_write(41, 1).unwrap();
                assert_eq!(labels.current.record_wait(42, 1), Ok(WaitAnswer::Late));
                labels.end_part();
                labels.current.record_wait(42, 1).unwrap();
            }),
            Labelled::new(|_| {}),
        ]
    };
    let (dq, cq) = (DIRECT_QUEUE, compute_queue(0));
    let waiters = LabelWaiters::new();
    let run = |exact: bool| {
        let (mut d, mut c) = (direct(), compute());
        let (d, c) = (as_lists(&mut d), as_lists(&mut c));
        let unused = LabelWaiters::new();
        let w = if exact { &waiters } else { &unused };
        let (ds, cs) = if exact { (plan_on(&d, dq, w), plan_on(&c, cq, w)) } else { (former_segments(&d), former_segments(&c)) };
        let (dp, cp) = (ops_on(&d, ds, dq), ops_on(&c, cs, cq));
        run_two_queues([(&dp, &d), (&cp, &c)]).expect("the plan deadlocked")
    };
    let former = run(false);
    let cold = run(true);
    assert!(waiters.foreign(40, 1, dq) && waiters.foreign(41, 1, cq) && waiters.foreign(42, 1, dq));
    let exact = run(true);
    let end = |starts: &[Vec<usize>; 2]| starts.iter().flatten().max().copied().unwrap();
    assert!(end(&cold) <= end(&former), "cold {cold:?}, former {former:?}");
    // Compute's first unit (it waits on the fork) starts while direct still
    // runs its independent lists, not after them.
    assert_eq!(exact[1][0], 1, "exact {exact:?}, former {former:?}");
    assert!(former[1][0] >= 5, "exact {exact:?}, former {former:?}");
    assert!(end(&exact) < end(&former), "exact {exact:?}, former {former:?}");
}

/// Any interleaving of waits and writes on one queue whose labels another
/// queue waits on: every wait the plan issues comes right before its unit
/// (no other unit between), every signal right after its unit. With no
/// such waiter a signal may follow later units but never a wait.
#[test]
fn the_plan_orders_every_wait_and_signal_at_its_unit() {
    // Units cycle: wait only, write only, wait then write, empty.
    let mut all: Vec<Labelled> = (0..12u8)
        .map(|i| {
            Labelled::new(move |labels| match i % 4 {
                0 => {
                    labels.current.record_wait(50 + i, 1).unwrap();
                }
                1 => labels.current.record_write(50 + i, 1).unwrap(),
                2 => {
                    labels.current.record_wait(50 + i, 1).unwrap();
                    labels.current.record_write(70 + i, 1).unwrap();
                }
                _ => {}
            })
        })
        .collect();
    let lists = as_lists(&mut all);
    let waiters = LabelWaiters::new();
    for label in 50..82 {
        waiters.record(label, 1, compute_queue(2));
    }
    let ops = ops(&lists, plan_on(&lists, DIRECT_QUEUE, &waiters));
    let position = |want: &dyn Fn(&Op) -> bool| ops.iter().position(want).unwrap();
    for i in 0..12usize {
        let run = position(&|op| matches!(op, Op::Run(u) if *u == i));
        if i % 4 == 0 || i % 4 == 2 {
            let label = 50 + i as u8;
            let wait = position(&|op| matches!(op, Op::Wait(l, _) if *l == label));
            assert!(wait < run && !ops[wait..run].iter().any(|op| matches!(op, Op::Run(_))), "{ops:?}");
        }
        if i % 4 == 1 || i % 4 == 2 {
            let written = if i % 4 == 1 { 50 + i as u8 } else { 70 + i as u8 };
            let signal = position(&|op| matches!(op, Op::Signal(l, _) if *l == written));
            assert!(signal > run && !ops[run + 1..signal].iter().any(|op| matches!(op, Op::Run(_))), "{ops:?}");
        }
    }
}

/// Units past a list's parts are visited in batch order, a range in the
/// middle included.
#[test]
fn each_unit_walks_the_parts_in_order() {
    let mut one = Labelled::new(|_| {});
    let mut three = Labelled::new(|labels| {
        labels.end_part();
        labels.end_part();
    });
    let mut two = Labelled::new(|labels| labels.end_part());
    let lists: [&mut dyn Submitted; 3] = [&mut one, &mut three, &mut two];
    let mut seen = Vec::new();
    each_unit(&lists, 2..5, &mut |unit, list, part| {
        seen.push((unit, list.parts(), part));
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, vec![(2, 3, 1), (3, 3, 2), (4, 2, 0)]);
}

/// The sets stay on the list for the execute and are emptied after it.
#[test]
fn the_labels_are_cleared_once_issued() {
    let list = Labelled::new(|labels| {
        labels.current.record_write(3, 1).unwrap();
        labels.end_part();
    });
    list.clear_labels();
    assert_eq!(list.parts(), 1);
    list.read_labels(0, &mut |sync| {
        assert!(sync.is_empty());
        Ok(())
    })
    .unwrap();
}

/// The ops' order rules against the unit order, for any plan: each unit's
/// uncovered waits come before it, each signal after its unit, and no
/// signal crosses a wait issued after its unit.
fn assert_ordered(ops: &[Op], lists: &[&mut dyn Submitted]) {
    let run_at = |unit: usize| ops.iter().position(|op| matches!(op, Op::Run(u) if *u == unit)).unwrap();
    each_unit(lists, 0..submission::SUBMIT_UNITS, &mut |unit, list, part| {
        let run = run_at(unit);
        list.read_labels(part, &mut |sync| {
            for (label, value) in sync.writes.entries() {
                let signal = ops.iter().position(|op| matches!(op, Op::Signal(l, v) if *l == label && *v == value)).unwrap();
                assert!(signal > run, "signal before its unit: {ops:?}");
                assert!(!ops[run..signal].iter().any(|op| matches!(op, Op::Wait(..))), "signal past a wait: {ops:?}");
            }
            Ok(())
        })
        .map_err(submission::named)
    })
    .unwrap();
}

/// The same interleaving with no foreign waiter: fewer executes, and the
/// signals only move past units that wait on nothing.
#[test]
fn deferred_signals_never_cross_a_wait() {
    let mut all: Vec<Labelled> = (0..12u8)
        .map(|i| {
            Labelled::new(move |labels| match i % 4 {
                0 => {
                    labels.current.record_wait(110 + i, 1).unwrap();
                }
                1 => labels.current.record_write(110 + i, 1).unwrap(),
                2 => {
                    labels.current.record_wait(110 + i, 1).unwrap();
                    labels.current.record_write(125 - i / 4, 1).unwrap();
                }
                _ => {}
            })
        })
        .collect();
    let lists = as_lists(&mut all);
    let splits = plan_on(&lists, DIRECT_QUEUE, &LabelWaiters::new());
    // Cuts only before the waiting units 2, 4, 6, 8, 10 (0 starts the batch).
    assert_eq!(splits, (1 << 2) | (1 << 4) | (1 << 6) | (1 << 8) | (1 << 10));
    assert_ordered(&ops(&lists, splits), &lists);
}

/// A late cut against a producer on another queue that waits on the cut
/// list's own earlier write, cold (no known waiter) and warm: both complete,
/// and the warm plan starts the producer no later.
#[test]
fn a_late_cut_completes_against_its_producer() {
    let direct = || {
        vec![
            Labelled::new(|labels| labels.current.record_write(60, 1).unwrap()),
            Labelled::new(|labels| {
                labels.current.record_write(61, 1).unwrap();
                assert_eq!(labels.current.record_wait(62, 1), Ok(WaitAnswer::Late));
                labels.end_part();
                labels.current.record_wait(62, 1).unwrap();
            }),
            Labelled::new(|_| {}),
        ]
    };
    let compute = || {
        vec![Labelled::new(|labels| {
            labels.current.record_wait(61, 1).unwrap();
            labels.current.record_write(62, 1).unwrap();
        })]
    };
    let (dq, cq) = (DIRECT_QUEUE, compute_queue(3));
    let waiters = LabelWaiters::new();
    let mut starts = Vec::new();
    for _ in 0..2 {
        let (mut d, mut c) = (direct(), compute());
        let (d, c) = (as_lists(&mut d), as_lists(&mut c));
        let (dp, cp) = (ops_on(&d, plan_on(&d, dq, &waiters), dq), ops_on(&c, plan_on(&c, cq, &waiters), cq));
        assert_ordered(&dp, &d);
        starts.push(run_two_queues([(&dp, &d), (&cp, &c)]).expect("the late cut deadlocked"));
    }
    assert!(starts[1][1][0] <= starts[0][1][0], "{starts:?}");
}

/// A small deterministic generator (xorshift).
struct Rng(u64);

impl Rng {
    fn next(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }
}

/// One generated queue program: per unit, its waits then its writes (each
/// label written by at most one unit of either queue, value 1).
fn generated(rng: &mut Rng, units: usize, owner: &mut [Option<(usize, usize)>; 8], queue: usize) -> Vec<Labelled> {
    (0..units)
        .map(|unit| {
            let mut sync = LabelSync::EMPTY;
            for _ in 0..rng.next(3) {
                if rng.next(2) == 0 {
                    sync.waits.add(100 + rng.next(8) as u8, 1).unwrap();
                } else {
                    let label = rng.next(8) as usize;
                    if owner[label].is_none() {
                        owner[label] = Some((queue, unit));
                        sync.writes.add(100 + label as u8, 1).unwrap();
                    }
                }
            }
            // Light or heavy work, so the plans also join waits past light
            // units (`MIN_OVERLAP_WORK`) and move a heavier one (`HEAVY_LEAD`).
            let work = [0, 0, 3, 8, 40, 90, 400][rng.next(7) as usize];
            Labelled::new(move |labels| {
                labels.current = sync;
                labels.end_work(work);
            })
        })
        .collect()
}

/// Every cut of `splits` has a `Wait` or `Signal` between the executes it
/// separates: two adjacent executes with no sync between could be one
/// `ExecuteCommandLists`, so the plan never makes such a cut (the
/// coalescing).
fn assert_no_bare_cut(ops: &[Op], splits: u128) {
    for (at, pair) in ops.windows(2).enumerate() {
        if let [Op::Run(before), Op::Run(after)] = pair {
            assert!(splits & (1 << after) == 0, "bare cut before unit {after} (after {before}, op {at}): {ops:?}");
        }
    }
}

/// Direct and compute programs with random waits and writes, interleaved:
/// whenever the unit order (one execute per unit) completes, the plan
/// completes too, cold and warm, and keeps every order rule.
#[test]
fn plans_never_deadlock_where_the_unit_order_completes() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (dq, cq) = (DIRECT_QUEUE, compute_queue(0));
    let mut checked = 0;
    for _ in 0..6000 {
        let mut owner = [None; 8];
        let (du, cu) = (1 + rng.next(7) as usize, 1 + rng.next(7) as usize);
        let mut d = generated(&mut rng, du, &mut owner, 0);
        let mut c = generated(&mut rng, cu, &mut owner, 1);
        let (d, c) = (as_lists(&mut d), as_lists(&mut c));
        let reference = (ops_on(&d, per_unit(&d), dq), ops_on(&c, per_unit(&c), cq));
        if run_two_queues([(&reference.0, &d), (&reference.1, &c)]).is_none() {
            continue;
        }
        checked += 1;
        let waiters = LabelWaiters::new();
        for _ in 0..2 {
            let (ds, cs) = (plan_on(&d, dq, &waiters), plan_on(&c, cq, &waiters));
            let (dp, cp) = (ops_on(&d, ds, dq), ops_on(&c, cs, cq));
            assert_no_bare_cut(&dp, ds);
            assert_no_bare_cut(&cp, cs);
            assert_ordered(&dp, &d);
            assert_ordered(&cp, &c);
            assert!(run_two_queues([(&dp, &d), (&cp, &c)]).is_some(), "deadlock: {dp:?} / {cp:?}");
        }
        // Some labels' fences completed before the batch (an earlier
        // submission): the plan skips their waits and still completes,
        // with no more executes than without the completions.
        let mut fences = [0u64; 128];
        let completed = rng.next(256);
        for bit in 0..8 {
            if completed & (1 << bit) != 0 {
                fences[100 + bit] = 1;
            }
        }
        let done = move |label: u8, value: u64| fences[usize::from(label)] >= value;
        let plan = |lists: &[&mut dyn Submitted], queue: u8, fence: &dyn Fn(u8, u64) -> bool| {
            let cover = QueueCover::for_queue(queue);
            let splits = plan_segments(lists, &cover, &waiters, fence).unwrap();
            let count = lists.iter().map(|list| list.parts()).sum();
            let mut host = Ops(Vec::new());
            issue_segments(lists, count, splits, &cover, &mut host);
            (splits, host.0)
        };
        let ((ds, dp), (cs, cp)) = (plan(&d, dq, &done), plan(&c, cq, &done));
        let ((ds0, _), (cs0, _)) = (plan(&d, dq, NO_FENCE), plan(&c, cq, NO_FENCE));
        assert!(ds.count_ones() <= ds0.count_ones() && cs.count_ones() <= cs0.count_ones());
        for op in dp.iter().chain(&cp) {
            if let Op::Wait(label, value) = op {
                assert!(!done(*label, *value), "a completed wait was issued: {dp:?} / {cp:?}");
            }
        }
        assert_no_bare_cut(&dp, ds);
        assert_no_bare_cut(&cp, cs);
        assert_ordered(&dp, &d);
        assert_ordered(&cp, &c);
        assert!(run_two_queues_from(fences, [(&dp, &d), (&cp, &c)]).is_some(), "deadlock: {dp:?} / {cp:?}");
    }
    assert!(checked > 300, "{checked}");
}

/// The measured extra cut: independent units, then one that waits on a
/// label whose fence already completed the value. No `Wait`, no cut: one
/// execute, and the queue's cover holds the value for the next batch.
#[test]
fn a_completed_wait_cuts_nothing_and_issues_no_wait() {
    let mut all: Vec<Labelled> = (0..3).map(|_| Labelled::new(|_| {})).collect();
    all.push(Labelled::new(|labels| {
        labels.current.record_wait(20, 9).unwrap();
        labels.current.record_wait(21, 9).unwrap();
    }));
    let lists = as_lists(&mut all);
    // Only 20 completed: 21 still cuts and waits.
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), &|label, value| label == 20 && value <= 9).unwrap();
    assert_eq!(splits, 1 << 3);
    assert_eq!(issued(&lists, splits, &cover), vec!["execute 0..3", "wait 21>=0x9", "execute 3..4"]);
    // Both completed: one execute, no wait, both covered afterwards.
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), &|_, value| value <= 9).unwrap();
    assert_eq!(splits, 0);
    assert!(cover.covers(20, 9) && cover.covers(21, 9) && !cover.covers(21, 10));
    assert_eq!(issued(&lists, splits, &cover), vec!["execute 0..4"]);
    // A higher value than the fence completed is still waited for.
    let cover = QueueCover::new();
    assert_eq!(plan_segments(&lists, &cover, &LabelWaiters::new(), &|_, value| value <= 8).unwrap(), 1 << 3);
}

/// Units with work `work`, then one that waits on label 20.
fn light_batch(work: [u32; 3]) -> Vec<Labelled> {
    let mut all: Vec<Labelled> = work.iter().map(|&w| Labelled::new(move |labels| labels.end_work(w))).collect();
    all.push(Labelled::new(|labels| {
        labels.current.record_wait(20, 9).unwrap();
        labels.end_work(50);
    }));
    all
}

/// Independent units holding less work than an execute boundary is worth:
/// the waiting unit joins them, its wait issued before the segment.
#[test]
fn a_wait_after_light_units_joins_their_execute() {
    let mut all = light_batch([2, 0, 5]);
    let lists = as_lists(&mut all);
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), NO_FENCE).unwrap();
    assert_eq!(splits, 0);
    assert_eq!(issued(&lists, splits, &cover), vec!["wait 20>=0x9", "execute 0..4"]);
}

/// At the overlap minimum the cut is kept: the units run before the wait.
#[test]
fn a_wait_after_heavy_units_still_cuts() {
    let mut all = light_batch([2, 1, MIN_OVERLAP_WORK - 3]);
    let lists = as_lists(&mut all);
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), NO_FENCE).unwrap();
    assert_eq!(splits, 1 << 3);
    assert_eq!(issued(&lists, splits, &cover), vec!["execute 0..3", "wait 20>=0x9", "execute 3..4"]);
    // An unrecorded work count reads as heavy.
    let mut all = light_batch([0, 0, 0]);
    all[1] = Labelled::new(|_| {});
    let lists = as_lists(&mut all);
    assert_eq!(label_segments(&lists).unwrap(), 1 << 3);
}

/// A light unit that wrote a label still cuts before a later wait: a signal
/// never moves past a wait.
#[test]
fn a_light_writer_still_cuts_before_a_wait() {
    let mut all = light_batch([0, 0, 0]);
    all[1] = Labelled::new(|labels| {
        labels.current.record_write(30, 1).unwrap();
        labels.end_work(0);
    });
    let lists = as_lists(&mut all);
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), NO_FENCE).unwrap();
    assert_eq!(splits, 1 << 3);
    assert_eq!(
        issued(&lists, splits, &cover),
        vec!["execute 0..3", "signal 30=0x1", "wait 20>=0x9", "execute 3..4"]
    );
}

/// Units of work `work`; those in `sync` also wait on or write a label.
fn worked(work: &[u32], sync: &[(usize, Option<u8>, Option<u8>)]) -> Vec<Labelled> {
    work.iter()
        .enumerate()
        .map(|(unit, &w)| {
            Labelled::new(move |labels| {
                for (_, wait, write) in sync.iter().filter(|(at, ..)| *at == unit) {
                    wait.map(|label| labels.current.record_wait(label, 9).unwrap());
                    write.map(|label| labels.current.record_write(label, 9).unwrap());
                }
                labels.end_work(w);
            })
        })
        .collect()
}

/// The measured hole: a list of barriers alone behind a wait, at the end of
/// its batch. The cut moves in front of the units before it.
#[test]
fn a_short_execute_behind_a_wait_takes_the_units_before_it() {
    let mut all = worked(&[40, 4, 10, 0, 0], &[(4, Some(20), None)]);
    let lists = as_lists(&mut all);
    let cover = QueueCover::new();
    let splits = plan_segments(&lists, &cover, &LabelWaiters::new(), NO_FENCE).unwrap();
    assert_eq!(issued(&lists, splits, &cover), vec!["execute 0..2", "wait 20>=0x9", "execute 2..5"]);
}

/// The same hole behind a signal another queue waits for: the signal moves
/// behind the next units.
#[test]
fn a_short_execute_before_a_signal_takes_the_units_after_it() {
    let mut all = worked(&[1, 0, 31, 0, 35], &[(0, None, Some(11))]);
    let lists = as_lists(&mut all);
    let (cover, waiters) = (QueueCover::new(), LabelWaiters::new());
    waiters.record(11, 8, compute_queue(0));
    let splits = plan_segments(&lists, &cover, &waiters, NO_FENCE).unwrap();
    assert_eq!(issued(&lists, splits, &cover), vec!["execute 0..3", "signal 11=0x9", "execute 3..5"]);
}

/// The cut stays where it is when a unit may not move: one that writes in
/// front of a wait, one that waits behind a signal, one too heavy or of
/// unknown work, one the neighbour cannot spare, a segment without
/// commands, and on a compute queue.
#[test]
fn a_short_execute_stays_when_no_unit_may_move() {
    let wait = (3, Some(20), None);
    let plan = |all: &mut Vec<Labelled>, queue: u8, waiters: &LabelWaiters| plan_on(&as_lists(all), queue, waiters);
    let (direct, none) = (DIRECT_QUEUE, LabelWaiters::new());
    let kept = 1 << 3;
    assert_eq!(plan(&mut worked(&[40, 40, 10, 0], &[wait]), direct, &none), 1 << 2, "the shape that moves");
    assert_eq!(plan(&mut worked(&[40, 40, 10, 0], &[wait]), compute_queue(0), &none), kept);
    assert_eq!(plan(&mut worked(&[40, 40, 10, 0], &[wait, (2, None, Some(30))]), direct, &none), kept);
    assert_eq!(plan(&mut worked(&[40, 40, 65, 0], &[wait]), direct, &none), kept, "what stays holds less than twice its work");
    assert_eq!(plan(&mut worked(&[40, 40, u32::MAX, 0], &[wait]), direct, &none), kept);
    assert_eq!(plan(&mut worked(&[0, 0, 10, 0], &[wait]), direct, &none), kept);
    assert_eq!(plan(&mut worked(&[40, 40, 10, MIN_OVERLAP_WORK], &[wait]), direct, &none), kept);
    let mut unexecuted = worked(&[40, 40, 10, 0], &[wait]);
    unexecuted[3].1 = false;
    assert_eq!(plan(&mut unexecuted, direct, &none), kept, "it causes no execute");
    let waiters = LabelWaiters::new();
    waiters.record(11, 8, compute_queue(0));
    let write = (0, None, Some(11));
    assert_eq!(plan(&mut worked(&[1, 31, 35], &[write]), direct, &waiters), 1 << 2, "the shape that moves");
    assert_eq!(plan(&mut worked(&[1, 31, 35], &[write, (1, Some(20), None)]), direct, &waiters), 1 << 1);
    assert_eq!(plan(&mut worked(&[1, 31, 4], &[write]), direct, &waiters), 1 << 1);
}

/// A list that waits on a label its own batch wrote in the segment before, with
/// another list between the two. The short writer may take the one between,
/// not the waiter: an execute never waits for what it writes itself.
#[test]
fn a_short_writer_never_takes_the_unit_that_waits_for_it() {
    let waiters = LabelWaiters::new();
    waiters.record(11, 8, compute_queue(0));
    let sync = [(0, None, Some(11)), (2, Some(11), None)];
    let plan = |work: &[u32]| plan_on(&as_lists(&mut worked(work, &sync)), DIRECT_QUEUE, &waiters);
    assert_eq!(plan(&[1, 0, 10, 20]), 1 << 1);
    assert_eq!(plan(&[1, 9, 10, 20]), 1 << 2, "the one between is enough");
}

/// One heavier unit, the last in front of the wait, moves behind it when it
/// writes nothing, what stays holds twice its work and the value waited for
/// is of a submission already made.
#[test]
fn one_heavier_unit_moves_behind_a_wait_already_written() {
    let wait = (3, Some(20), None);
    let plan = |mut all: Vec<Labelled>, queue: u8, written: bool| {
        plan_written(&as_lists(&mut all), &QueueCover::for_queue(queue), &LabelWaiters::new(), &|_, _| written)
    };
    let (moved, kept) = (1 << 2, 1 << 3);
    assert_eq!(plan(worked(&[90, 90, 90, 0], &[wait]), DIRECT_QUEUE, true), moved);
    assert_eq!(plan(worked(&[90, 90, 90, 0], &[wait]), DIRECT_QUEUE, false), kept, "nobody has written the value");
    assert_eq!(plan(worked(&[90, 90, 90, 0], &[wait]), compute_queue(0), true), kept);
    assert_eq!(plan(worked(&[90, 89, 90, 0], &[wait]), DIRECT_QUEUE, true), kept, "too little stays in front");
    assert_eq!(plan(worked(&[90, 90, 90, 0], &[wait, (2, None, Some(30))]), DIRECT_QUEUE, true), kept, "it writes");
    assert_eq!(plan(worked(&[90, u32::MAX, 90, 0], &[wait]), DIRECT_QUEUE, true), kept, "unknown work in front");
    // The light ones first, then one heavier: never two.
    let wait = (4, Some(20), None);
    assert_eq!(plan(worked(&[400, 90, 90, 2, 0], &[wait]), DIRECT_QUEUE, true), 1 << 2);
    assert_eq!(plan(worked(&[400, 90, 90, 8, 0], &[wait]), DIRECT_QUEUE, true), 1 << 3, "the light one is enough");
}

/// The measured frame: a long execute, the barriers behind the wait on 8, and
/// the next group's copy that writes 11. Apart, two tiny executes; together
/// one, with the last long list, and 11 is signalled at its end.
#[test]
fn the_next_group_and_a_heavier_list_close_the_measured_hole() {
    let waiters = LabelWaiters::new();
    waiters.record(11, 8, compute_queue(1));
    let written: &dyn Fn(u8, u64) -> bool = &|label, _| label == 8;
    let run = |mut all: Vec<Labelled>, cover: &QueueCover| {
        let lists = as_lists(&mut all);
        let splits = plan_written(&lists, cover, &waiters, written);
        issued(&lists, splits, cover)
    };
    let cover = QueueCover::new();
    let first = [500, 400, 120, 0, 0];
    assert_eq!(run(worked(&first, &[(3, Some(8), None)]), &cover), ["execute 0..2", "wait 8>=0x9", "execute 2..5"]);
    assert_eq!(run(worked(&[1], &[(0, None, Some(11))]), &cover), ["execute 0..1", "signal 11=0x9"]);
    let joined = worked(&[500, 400, 120, 0, 0, 1], &[(3, Some(8), None), (5, None, Some(11))]);
    assert_eq!(run(joined, &QueueCover::new()), ["execute 0..2", "wait 8>=0x9", "execute 2..6", "signal 11=0x9"]);
}

/// The ops of a queue's groups, submitted in turn, each planned with what was
/// written before it; `join` puts a short group with the one before it.
struct Groups<'a, 'l> {
    lists: &'a [&'l mut dyn Submitted],
    ends: Vec<usize>,
    cover: QueueCover,
    at: usize,
    ops: Vec<Op>,
    joined: usize,
}

impl Groups<'_, '_> {
    fn submit(&mut self, waiters: &LabelWaiters, written: &std::cell::RefCell<LabelSet>, join: bool) {
        let start = if self.at == 0 { 0 } else { self.ends[self.at - 1] };
        let mut end = self.ends[self.at];
        self.at += 1;
        if let (true, Some(&next)) = (join, self.ends.get(self.at)) {
            if next - end <= ahead::AHEAD_LISTS && ahead::joins(&self.lists[end..next]) {
                (self.at, self.joined, end) = (self.at + 1, self.joined + 1, next);
            }
        }
        let group = &self.lists[start..end];
        let splits = plan_written(group, &self.cover, waiters, &|label, value| written.borrow().get(label).is_some_and(|w| w >= value));
        let mut host = Ops(Vec::new());
        issue_segments(group, end - start, splits, &self.cover, &mut host);
        for op in &mut host.0 {
            match op {
                Op::Run(unit) => *unit += start,
                Op::Signal(label, value) => written.borrow_mut().add(*label, *value).unwrap(),
                Op::Wait(..) => {}
            }
        }
        self.ops.append(&mut host.0);
    }
}

/// Programs of several title groups on a direct and a compute queue, handed in
/// in a random turn: whenever the unit order completes, so do the plans of the
/// groups, with a short next group taken along and without.
#[test]
fn plans_with_the_next_group_never_deadlock() {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let (dq, cq) = (DIRECT_QUEUE, compute_queue(0));
    let (mut checked, mut joined) = (0, 0);
    for _ in 0..20000 {
        let mut owner = [None; 8];
        let (du, cu) = (2 + rng.next(9) as usize, 1 + rng.next(7) as usize);
        let mut d = generated(&mut rng, du, &mut owner, 0);
        let mut c = generated(&mut rng, cu, &mut owner, 1);
        let (d, c) = (as_lists(&mut d), as_lists(&mut c));
        let reference = (ops_on(&d, per_unit(&d), dq), ops_on(&c, per_unit(&c), cq));
        if run_two_queues([(&reference.0, &d), (&reference.1, &c)]).is_none() {
            continue;
        }
        checked += 1;
        let mut ends = |units: usize| (1..=units).filter(|&end| end == units || rng.next(3) == 0).collect::<Vec<_>>();
        let (d_ends, c_ends) = (ends(du), ends(cu));
        let turns = rng.next(u64::MAX);
        for join in [false, true] {
            let waiters = LabelWaiters::new();
            // Cold, then with the waiters of the frame before known.
            for _ in 0..2 {
                let written = std::cell::RefCell::new(LabelSet::EMPTY);
                let groups = |lists, ends: &Vec<usize>, queue| Groups { lists, ends: ends.clone(), cover: QueueCover::for_queue(queue), at: 0, ops: Vec::new(), joined: 0 };
                let (mut dg, mut cg) = (groups(&d[..], &d_ends, dq), groups(&c[..], &c_ends, cq));
                for turn in 0.. {
                    let (d_left, c_left) = (dg.at < dg.ends.len(), cg.at < cg.ends.len());
                    if !d_left && !c_left {
                        break;
                    }
                    if d_left && (!c_left || turns >> (turn % 64) & 1 == 0) {
                        dg.submit(&waiters, &written, join);
                    } else {
                        cg.submit(&waiters, &written, false);
                    }
                }
                joined += dg.joined;
                let (dp, cp) = (&dg.ops, &cg.ops);
                assert_eq!(dp.iter().filter(|op| matches!(op, Op::Run(_))).count(), du, "every unit once: {dp:?}");
                assert_ordered(dp, &d);
                assert_ordered(cp, &c);
                assert!(run_two_queues([(dp, &d), (cp, &c)]).is_some(), "deadlock, join {join}: {dp:?} / {cp:?}");
            }
        }
    }
    assert!(checked > 300 && joined > 300, "{checked} {joined}");
}

/// The parts of a cut list keep their own work: the work before the cut,
/// then the work added up to the close.
#[test]
fn each_part_records_its_own_work() {
    let mut labels = ListLabels::new();
    assert_eq!(labels.part_work(0), crate::console::labels::UNKNOWN_WORK);
    labels.end_work(5);
    labels.end_part();
    labels.end_work(12);
    labels.reset_work_base();
    assert_eq!((labels.part_work(0), labels.part_work(1)), (5, 7));
    // The pending sets are emptied after the submission; the work stays (a
    // sealed frame list is re-executed as recorded).
    labels.clear();
    assert_eq!((labels.part_work(0), labels.part_work(1)), (5, 7));
    // The next generation rewrites from the reset base.
    labels.end_work(3);
    assert_eq!(labels.part_work(0), 3);
    assert_eq!(labels.part_work(crate::console::labels::PART_WORK), crate::console::labels::UNKNOWN_WORK);
}
