//! The model checker: random programs on the five engine queues, handed by the
//! [`Timeline`] to a model of the host's queues and compared with the title's
//! labels (a word per label, the highest value written, `>=`).
//!
//! Checked on every program, in a random interleaving of submissions, updates,
//! uploads, presents and GPU progress:
//! - **I1**: every wait handed names a value its clock was handed before;
//! - nothing starts before the writes it waits for, before what its queue took
//!   in front of it, or before the uploads visible when it was handed; the
//!   same for a title signal;
//! - after every step exactly those items are handed that would have finished
//!   with the title's labels: none early, none kept back;
//! - the host's queues always run dry;
//! - what stays is held, and the report is right on whether anything submitted
//!   can still let it go.
//!
//! A failing program is cut down and printed. The seeds are fixed.

use enginehook_contract::plan::LoadLane;

use super::stamp::{clock_of, point_at, queue_at, UPLOAD_DIRECT};
use super::*;

/// One submission or event of a program, in the title's order.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    /// An item on a queue (index).
    Item(usize, Unit),
    /// The CPU's update signal.
    Update(u64),
    /// An upload on a clock (index), visible or streamed. Those of the direct
    /// route run on the direct queue, between the title's items.
    Upload(usize, bool),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Work,
    /// Lists with no command.
    Bare,
    TitleSignal,
    Present,
}

#[derive(Clone, Debug, PartialEq)]
struct Unit {
    kind: Kind,
    waits: Vec<(u8, u64)>,
    update: u64,
    writes: Vec<(u8, u64)>,
    ends: bool,
}

impl Unit {
    fn new(kind: Kind) -> Self {
        Self { kind, waits: Vec::new(), update: 0, writes: Vec::new(), ends: false }
    }
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 32) % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

/// The title's semantics: how far each queue gets when the items `done` allows
/// are over.
#[derive(Clone)]
struct Reference {
    at: [usize; ENGINE_QUEUES],
    labels: [u64; LABELS],
}

impl Reference {
    fn new() -> Self {
        Self { at: [0; ENGINE_QUEUES], labels: [0; LABELS] }
    }

    fn meets(&self, unit: &Unit, update: u64) -> bool {
        unit.update <= update && unit.waits.iter().all(|&(l, v)| self.labels[usize::from(l)] >= v)
    }

    /// Goes as far as it can. An item is over when its waits are met and
    /// `done(queue, index)`.
    fn advance(&mut self, queues: &[Vec<Unit>; ENGINE_QUEUES], update: u64, done: &dyn Fn(usize, usize) -> bool) {
        loop {
            let mut moved = false;
            for (q, units) in queues.iter().enumerate() {
                while let Some(unit) = units.get(self.at[q]).filter(|unit| self.meets(unit, update) && done(q, self.at[q])) {
                    for &(l, v) in &unit.writes {
                        let word = &mut self.labels[usize::from(l)];
                        *word = (*word).max(v);
                    }
                    self.at[q] += 1;
                    moved = true;
                }
            }
            if !moved {
                return;
            }
        }
    }
}

enum Op {
    Wait(usize, u64),
    /// The item with this index in its queue.
    Run(usize),
    Signal(u64),
    /// An upload of another clock than the queue's own.
    Upload(usize, u64),
}

/// A fault put in the host's side, to see that the checker finds it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    /// Waits on this clock are lost.
    LoseWaits(usize),
    /// A wait names the next value of its clock.
    WaitAhead,
    /// The pump is not run after this queue's items.
    NoPump(usize),
}

/// The model of the host: per clock its queue of calls and its fence.
struct Model {
    ops: [VecDeque<Op>; CLOCKS],
    issued: [u64; CLOCKS],
    completed: [u64; CLOCKS],
    running: [Option<usize>; ENGINE_QUEUES],
    /// Items over on the GPU, per queue.
    over: [Vec<bool>; ENGINE_QUEUES],
    /// Uploads visible when an item was handed.
    uploads: [Vec<[u64; CLOCKS]>; ENGINE_QUEUES],
    visible: [u64; CLOCKS],
    fault: Fault,
    waits: usize,
}

fn broken(what: std::fmt::Arguments<'_>) -> Refused {
    Refused { name: "model", detail: what.to_string() }
}

impl Host for Model {
    type Work = usize;

    fn wait(&mut self, queue: QueueId, point: Point) -> Result<(), Refused> {
        let ((clock, value), (q, _)) = (clock_of(point).unwrap(), clock_of(Point::Queue(queue, 0)).unwrap());
        let value = if self.fault == Fault::WaitAhead { value + 1 } else { value };
        if value > self.issued[clock] {
            return Err(broken(format_args!("I1: {queue} waits {point:?}, issued {}", self.issued[clock])));
        }
        if clock == q || (clock, q) == (UPLOAD_DIRECT, DIRECT) {
            return Err(broken(format_args!("{queue} waits for itself")));
        }
        self.waits += 1;
        if self.fault != Fault::LoseWaits(clock) {
            self.ops[q].push_back(Op::Wait(clock, value));
        }
        Ok(())
    }

    fn run(&mut self, queue: QueueId, work: usize) -> Result<(), Refused> {
        let q = clock_of(Point::Queue(queue, 0)).unwrap().0;
        self.uploads[q][work] = self.visible;
        self.ops[q].push_back(Op::Run(work));
        Ok(())
    }

    fn signal(&mut self, queue: QueueId, value: u64) -> Result<(), Refused> {
        let q = clock_of(Point::Queue(queue, 0)).unwrap().0;
        if value <= self.issued[q] {
            return Err(broken(format_args!("{queue} signals {value} after {}", self.issued[q])));
        }
        self.issued[q] = value;
        self.ops[q].push_back(Op::Signal(value));
        Ok(())
    }

    fn completed(&mut self, point: Point) -> Result<u64, Refused> {
        Ok(self.completed[clock_of(point).unwrap().0])
    }
}

struct Run<'p> {
    steps: &'p [Step],
    /// Submitted so far, per queue.
    queues: [Vec<Unit>; ENGINE_QUEUES],
    timeline: Timeline<usize>,
    model: Model,
    update: u64,
    /// The title's labels as the GPU has them now.
    gpu: Reference,
    /// What would have finished of everything submitted.
    ideal: Reference,
    /// The present being made, an item of the direct queue; and those made.
    presenting: Option<usize>,
    presented: [Vec<bool>; ENGINE_QUEUES],
}

#[derive(Default)]
struct Outcome {
    items: usize,
    held: usize,
    ends_held: bool,
    waits: usize,
}

impl Run<'_> {
    fn new(steps: &[Step], fault: Fault) -> Run<'_> {
        Run {
            steps,
            queues: Default::default(),
            timeline: Timeline::new(),
            model: Model {
                ops: Default::default(),
                issued: [0; CLOCKS],
                completed: [0; CLOCKS],
                running: [None; ENGINE_QUEUES],
                over: Default::default(),
                uploads: Default::default(),
                visible: [0; CLOCKS],
                fault,
                waits: 0,
            },
            update: 0,
            gpu: Reference::new(),
            ideal: Reference::new(),
            presenting: None,
            presented: Default::default(),
        }
    }

    fn submit(&mut self, step: &Step) -> Result<(), String> {
        match step {
            Step::Update(value) => {
                self.update = self.update.max(*value);
                self.timeline.update_signalled(*value);
            }
            Step::Upload(clock, visible) => {
                let value = self.model.issued[*clock] + 1;
                self.model.issued[*clock] = value;
                let on = (*clock == UPLOAD_DIRECT).then_some(DIRECT);
                self.model.ops[on.unwrap_or(*clock)].push_back(Op::Upload(*clock, value));
                if *visible {
                    self.model.visible[*clock] = value;
                }
                self.timeline.upload_issued(point_at(*clock, value), *visible, on.map(queue_at)).map_err(|why| why.detail)?;
            }
            Step::Item(q, unit) => {
                let index = self.queues[*q].len();
                self.queues[*q].push(unit.clone());
                self.model.over[*q].push(!matches!(unit.kind, Kind::Work));
                self.model.uploads[*q].push([0; CLOCKS]);
                self.presented[*q].push(unit.kind != Kind::Present);
                let mut waits = self.timeline.list();
                waits.extend(&unit.waits);
                let item = Item {
                    waits,
                    update: unit.update,
                    work: (unit.kind != Kind::Bare).then_some(index),
                    gpu: unit.kind == Kind::Work,
                    writes: unit.writes.clone(),
                    ends: unit.ends,
                    outside: unit.kind == Kind::Present,
                };
                self.timeline.push(queue_at(*q), item).map_err(|why| format!("{}: {}", why.name, why.detail))?;
                if self.model.fault == Fault::NoPump(*q) {
                    return Ok(());
                }
            }
        }
        self.pump()
    }

    fn pump(&mut self) -> Result<(), String> {
        match self.timeline.pump(&mut self.model) {
            Ok(None) => Ok(()),
            Ok(Some(index)) => {
                if self.presenting.replace(index).is_some() {
                    return Err("two presents at a time".into());
                }
                Ok(())
            }
            Err(why) => Err(format!("{}: {}", why.name, why.detail)),
        }
    }

    /// The caller of the present comes back.
    fn presented(&mut self) -> Result<(), String> {
        let Some(index) = self.presenting.take() else { return Ok(()) };
        self.presented[DIRECT][index] = true;
        self.timeline.outside_done();
        self.pump()
    }

    /// What is handed is exactly what would have finished by now.
    fn check_handed(&mut self) -> Result<(), String> {
        let presented = &self.presented;
        self.ideal.advance(&self.queues, self.update, &|q, i| presented[q][i]);
        for q in 0..ENGINE_QUEUES {
            let taken = usize::from(self.presenting.is_some() && q == DIRECT);
            let handed = self.queues[q].len() - self.timeline.queues[q].fifo.len() - taken;
            if handed != self.ideal.at[q] {
                return Err(format!("{}: {handed} items handed, {} would have finished", queue_at(q), self.ideal.at[q]));
            }
        }
        Ok(())
    }

    /// One call of clock `c`'s queue goes on, if it can.
    fn gpu_step(&mut self, c: usize) -> Result<bool, String> {
        if let Some(index) = self.model.running.get_mut(c).and_then(Option::take) {
            self.model.over[c][index] = true;
            return Ok(true);
        }
        match self.model.ops[c].front() {
            None => return Ok(false),
            Some(&Op::Wait(clock, value)) if self.model.completed[clock] < value => return Ok(false),
            Some(Op::Wait(..)) => {}
            Some(&Op::Signal(value)) => self.model.completed[c] = value,
            Some(&Op::Upload(clock, value)) => self.model.completed[clock] = value,
            Some(&Op::Run(index)) => {
                self.start(c, index)?;
                if self.queues[c][index].kind == Kind::Work {
                    self.model.running[c] = Some(index);
                }
            }
        }
        self.model.ops[c].pop_front();
        Ok(true)
    }

    /// The item starts now: everything in front of it on its queue is over,
    /// its waits are met by work that is over, its uploads are done.
    fn start(&mut self, q: usize, index: usize) -> Result<(), String> {
        let (over, presented) = (&self.model.over, &self.presented);
        self.gpu.advance(&self.queues, self.update, &|q, i| over[q][i] && presented[q][i]);
        let (unit, name) = (&self.queues[q][index], queue_at(q));
        let reached = if over[q][index] { index + 1 } else { index };
        if self.gpu.at[q] < reached || !self.gpu.meets(unit, self.update) {
            return Err(format!("{name}: item {index} {} starts before what it waits for", show(unit)));
        }
        let late = (0..CLOCKS).find(|&c| self.model.uploads[q][index][c] > self.model.completed[c]);
        late.map_or(Ok(()), |clock| Err(format!("{name}: item {index} starts before upload {:?}", point_at(clock, 0))))
    }

    /// The report against the program: a chain that ends in a value nobody
    /// submitted is one, a locked queue is one nothing submitted can free.
    fn check_held(&self) -> Result<(), String> {
        // The oracle: without the waits for what nobody submitted, exactly the
        // queues that are not locked go on.
        let queued = |label: u8, value: u64| {
            let writes = |unit: &Unit| unit.writes.iter().any(|&(l, v)| l == label && v >= value);
            (0..ENGINE_QUEUES).any(|q| self.queues[q][self.ideal.at[q]..].iter().any(writes))
        };
        let mut given = self.queues.clone();
        for (units, at) in given.iter_mut().zip(self.ideal.at) {
            for unit in &mut units[at..] {
                unit.waits.retain(|&(l, v)| v <= self.ideal.labels[usize::from(l)] || queued(l, v));
            }
        }
        let mut freed = self.ideal.clone();
        let before = freed.at;
        freed.advance(&given, u64::MAX, &|_, _| true);
        let chains = self.timeline.held();
        for q in 0..ENGINE_QUEUES {
            let held = before[q] < self.queues[q].len();
            let chain = chains.iter().find(|chain| chain.links[0].queue == queue_at(q));
            if held != chain.is_some() || held != self.timeline.holds(queue_at(q)).unwrap() {
                return Err(format!("{}: held {held}, reported {chain:?}", queue_at(q)));
            }
            let Some(chain) = chain else { continue };
            let locked = freed.at[q] == before[q];
            if locked != self.timeline.locked(queue_at(q)) || locked != matches!(chain.end, End::Cycle(_)) {
                return Err(format!("{}: locked {locked}, reported {chain:?}", queue_at(q)));
            }
            let last = chain.links.last().map(|held| held.wanted);
            let right = match (chain.end, last) {
                (End::NotSubmitted, Some(Wanted::Label(l, v))) => !queued(l, v),
                (End::Update, Some(Wanted::Update(v))) => v > self.update,
                (End::Cycle(queue), _) => chain.links.iter().any(|held| held.queue == queue),
                _ => false,
            };
            if !right {
                return Err(format!("{}: wrong end, {chain:?}", queue_at(q)));
            }
        }
        if chains.is_empty() != self.timeline.held_text().is_empty() {
            return Err("held heads and no text".into());
        }
        Ok(())
    }
}

/// Runs a program; the interleaving comes from `seed`.
fn check(steps: &[Step], seed: u64, fault: Fault) -> Result<Outcome, String> {
    let mut rng = Rng(seed | 1);
    let mut run = Run::new(steps, fault);
    let mut outcome = Outcome::default();
    // How much the GPU does between two submissions.
    let pace = rng.below(4) * 3;
    for step in run.steps {
        run.submit(step)?;
        run.check_handed()?;
        if (0..ENGINE_QUEUES).any(|q| run.timeline.holds(queue_at(q)) == Ok(true)) {
            outcome.held += 1;
        }
        for _ in 0..pace {
            let clock = rng.below(CLOCKS);
            run.gpu_step(clock)?;
        }
        if rng.one_in(3) {
            run.presented()?;
            run.check_handed()?;
        }
    }
    while run.presenting.is_some() {
        run.presented()?;
        run.check_handed()?;
    }
    loop {
        let from = rng.below(CLOCKS);
        let mut moved = false;
        for at in 0..CLOCKS {
            moved |= run.gpu_step((from + at) % CLOCKS)?;
        }
        if !moved {
            break;
        }
    }
    if let Some(c) = (0..CLOCKS).find(|&c| !run.model.ops[c].is_empty()) {
        return Err(format!("the host's queue {:?} stands for good", point_at(c, 0)));
    }
    run.check_held()?;
    outcome.ends_held = (0..ENGINE_QUEUES).any(|q| run.timeline.holds(queue_at(q)) == Ok(true));
    outcome.items = run.queues.iter().map(Vec::len).sum();
    outcome.waits = run.model.waits;
    Ok(outcome)
}

/// Any program: waits and writes anywhere, the values of one queue's writes of
/// a label rising.
fn any_program(rng: &mut Rng) -> Vec<Step> {
    let labels = 1 + rng.below(5);
    let queues = 2 + rng.below(ENGINE_QUEUES - 1);
    let mut last = [[0u64; ENGINE_QUEUES]; 8];
    let mut newest = [0u64; 8];
    let mut update = 0;
    let mut steps = Vec::new();
    for _ in 0..4 + rng.below(28) {
        if rng.one_in(8) {
            steps.push(if rng.one_in(2) {
                update += 1;
                Step::Update(update)
            } else {
                Step::Upload(ENGINE_QUEUES + rng.below(2 + LoadLane::COUNT), rng.one_in(2))
            });
            continue;
        }
        let q = rng.below(queues);
        let kinds = [Kind::Work, Kind::Work, Kind::Work, Kind::Bare, Kind::Bare, Kind::TitleSignal, Kind::Present];
        let kind = kinds[rng.below(if q == DIRECT { 7 } else { 6 })];
        let mut unit = Unit::new(kind);
        for _ in 0..[0, 1, 1, 2][rng.below(4)] {
            let label = rng.below(labels);
            // Now and then a value nobody has written yet.
            let ahead = u64::from(rng.one_in(6));
            unit.waits.push((label as u8, (newest[label] + ahead).saturating_sub(rng.below(2) as u64)));
        }
        if rng.one_in(8) {
            unit.update = update + u64::from(rng.one_in(4));
        }
        if matches!(kind, Kind::Work | Kind::Bare) {
            for _ in 0..rng.below(3) {
                let label = rng.below(labels);
                let value = (newest[label] + 1).saturating_sub(rng.below(3) as u64).max(last[label][q]).max(1);
                last[label][q] = value;
                newest[label] = newest[label].max(value);
                unit.writes.push((label as u8, value));
            }
            unit.ends = rng.one_in(3);
        }
        steps.push(Step::Item(q, unit));
    }
    steps
}

/// Frames as the title makes them: the direct queue forks passes to compute
/// queues taken in turn and joins them later, then signals and presents. The
/// queues' submissions are merged at random, so waits come before signals and
/// a label's writers of two frames before one another.
fn title_program(rng: &mut Rng) -> Vec<Step> {
    let mut queues: [VecDeque<Step>; ENGINE_QUEUES] = Default::default();
    let (mut turn, forks) = (rng.below(4), 1 + rng.below(3));
    for frame in 1..=2 + rng.below(3) as u64 {
        let mut item = |q: usize, kind, waits: Vec<(u8, u64)>, writes: Vec<(u8, u64)>, ends| {
            queues[q].push_back(Step::Item(q, Unit { kind, waits, update: 0, writes, ends }));
        };
        for fork in 0..forks as u8 {
            let (out, back) = (2 * fork, 2 * fork + 1);
            item(0, Kind::Work, vec![], vec![(out, frame)], rng.one_in(2));
            let kind = if rng.one_in(3) { Kind::Bare } else { Kind::Work };
            item(1 + turn, kind, vec![(out, frame)], vec![(back, frame)], true);
            item(1 + turn, Kind::TitleSignal, vec![], vec![], false);
            turn = (turn + 1) % 4;
        }
        for fork in 0..forks as u8 {
            item(0, Kind::Work, vec![(2 * fork + 1, frame)], vec![], rng.one_in(2));
        }
        item(0, Kind::Work, vec![], vec![], true);
        item(0, Kind::TitleSignal, vec![], vec![], false);
        item(0, Kind::Present, vec![], vec![], false);
    }
    let mut steps = Vec::new();
    while queues.iter().any(|queue| !queue.is_empty()) {
        let q = rng.below(ENGINE_QUEUES);
        for _ in 0..1 + rng.below(4) {
            steps.extend(queues[q].pop_front());
        }
    }
    steps
}

fn show(unit: &Unit) -> String {
    let labels = |list: &[(u8, u64)], sign| list.iter().map(|(l, v)| format!(" L{l}{sign}{v}")).collect::<String>();
    let update = if unit.update == 0 { String::new() } else { format!(" update>={}", unit.update) };
    let ends = if unit.ends { " end" } else { "" };
    format!("[{:?} waits{}{update}; writes{}{ends}]", unit.kind, labels(&unit.waits, ">="), labels(&unit.writes, "="))
}

fn print(steps: &[Step]) -> String {
    let line = |step: &Step| match step {
        Step::Item(q, unit) => format!("  {}: {}\n", queue_at(*q), show(unit)),
        Step::Update(value) => format!("  cpu: update {value}\n"),
        Step::Upload(clock, visible) => format!("  {:?}: upload, visible {visible}\n", point_at(*clock, 0)),
    };
    steps.iter().map(line).collect()
}

/// The smallest program near `steps` that still fails, and how it fails.
fn cut_down(steps: &[Step], seed: u64, fault: Fault) -> (Vec<Step>, String) {
    let fails = |steps: &[Step]| (0..16).find_map(|n| check(steps, seed.wrapping_add(n * 2), fault).err());
    let mut steps = steps.to_vec();
    let mut why = fails(&steps).unwrap_or_default();
    loop {
        let mut smaller = Vec::new();
        for at in 0..steps.len() {
            let mut without = steps.clone();
            without.remove(at);
            smaller.push(without);
            if let Step::Item(q, unit) = &steps[at] {
                let mut with = |unit| {
                    let mut next = steps.clone();
                    next[at] = Step::Item(*q, unit);
                    smaller.push(next);
                };
                for n in 0..unit.waits.len() {
                    let mut unit = unit.clone();
                    unit.waits.remove(n);
                    with(unit);
                }
                for n in 0..unit.writes.len() {
                    let mut unit = unit.clone();
                    unit.writes.remove(n);
                    with(unit);
                }
                if unit.ends {
                    with(Unit { ends: false, ..unit.clone() });
                }
            }
        }
        let Some((next, how)) = smaller.into_iter().find_map(|next| fails(&next).map(|how| (next, how))) else {
            return (steps, why);
        };
        (steps, why) = (next, how);
    }
}

/// Runs `count` programs; the outcomes summed, or the first failure cut down.
fn sweep(count: u64, fault: Fault, program: fn(&mut Rng) -> Vec<Step>) -> Result<[usize; 4], (Vec<Step>, String)> {
    let mut sum = [0; 4];
    for n in 1..=count {
        let seed = n.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let steps = program(&mut Rng(seed));
        match check(&steps, seed, fault) {
            Ok(outcome) => {
                let of = [outcome.items, outcome.held, usize::from(outcome.ends_held), outcome.waits];
                sum.iter_mut().zip(of).for_each(|(sum, n)| *sum += n);
            }
            Err(_) => return Err(cut_down(&steps, seed, fault)),
        }
    }
    Ok(sum)
}

const PROGRAMS: u64 = 40_000;

#[test]
fn any_program_is_handed_as_the_titles_labels_would_let_it_run() {
    let [items, held, ends_held, waits] = sweep(PROGRAMS, Fault::None, any_program).unwrap_or_else(|(steps, why)| panic!("{why}\n{}", print(&steps)));
    println!("{PROGRAMS} programs, {items} items, {held} steps with a held head, {ends_held} end held, {waits} waits");
    // The programs reach what they are for.
    let programs = PROGRAMS as usize;
    assert!(held > programs && waits > programs && (programs / 10..programs * 3 / 4).contains(&ends_held));
}

#[test]
fn frames_of_the_title_always_finish() {
    let [items, held, ends_held, waits] = sweep(PROGRAMS / 2, Fault::None, title_program).unwrap_or_else(|(steps, why)| panic!("{why}\n{}", print(&steps)));
    println!("{} programs, {items} items, {held} steps with a held head, {waits} waits", PROGRAMS / 2);
    assert!(ends_held == 0 && held > 0 && waits > 0);
}

/// Each fault on the host's side is found, and the program printed is small.
#[test]
fn the_checker_finds_a_fault_and_cuts_the_program_down() {
    let faults = [Fault::LoseWaits(0), Fault::LoseWaits(2), Fault::LoseWaits(5), Fault::WaitAhead, Fault::NoPump(1)];
    for fault in faults {
        let (steps, why) = sweep(PROGRAMS, fault, any_program).expect_err("a fault not found");
        println!("{fault:?}: {why}\n{}", print(&steps));
        assert!(steps.len() <= 3, "{fault:?}: {why}\n{}", print(&steps));
    }
}
