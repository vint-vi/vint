//! The one scheduler of the pipeline work of a process that runs the title:
//! what is made next, on which thread, how many at once, at which priority.
//!
//! Who makes pipelines: the title's threads, each the one it asked for, and the
//! worker pool ([`crate::workers`]), what waits in the queue here.
//!
//! - **Queue.** Two classes ([`Class`]). `Now`: a create waits for it, or a draw
//!   was left out for it. `Soon`: a draw or a bind wants it and goes on without.
//!   Among the `Soon` ones those the driver has go before those it must compile,
//!   and a compile leaves one of the pool's threads free where there are two.
//! - **Who waits, works.** A thread that needs an answer another thread is making
//!   runs the `Now` work that is queued before it sleeps ([`Scheduler::help`]).
//!   Only one that makes nothing itself does: what it runs could wait for its
//!   own answer. When it sleeps, the thread it waits for runs at its priority
//!   ([`lane`]).
//! - **Places.** Every translation and driver compile of the title's threads and
//!   of the pool holds one of [`limit_for`] places. A `Soon` compile takes none
//!   while someone waits for one.
//! - **Priority.** Every thread keeps its own, the title's and the pool's (below
//!   the frame's), but for a short task and for one a draw is left out for: they
//!   run at normal priority. One that another thread waits for runs at least at
//!   that thread's.
//!
//! The preparation has no title beside it and sizes its own threads: they take no
//! place ([`sized_apart`], [`super::compiling::Compile::walk`]).
//!
//! A task is moved in the queue under one lock, held for a few words; none is held
//! while a task runs.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, PoisonError};

use enginehook_telemetry::{count, counters, hitch};

pub(in crate::pipeline) mod lane;

counters! {
    // Queued work a thread did that would have slept.
    pub HELPED = "pipeline/scheduler-helped";
    // Threads that got the priority of one that waits for their answer.
    pub RAISED = "pipeline/scheduler-raised";
    // The pool had no room for a job of ours: what is queued waits for the next
    // one asked, or for a thread that helps.
    pub NO_ROOM = "pipeline/scheduler-no-room";
}

/// The seam a pool that could not start stops under.
const SEAM: &str = "pipeline/scheduler";

/// Who waits for a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Class {
    /// A create waits for it, or (`draw`) draws are left out without it.
    Now { draw: bool },
    /// Wanted, and what wants it goes on without. `compiles`: the driver has no
    /// code for it.
    Soon { compiles: bool },
}

impl Class {
    /// Its place in [`State::waiting`]; the first goes first.
    const fn row(self) -> usize {
        match self {
            Class::Now { .. } => 0,
            Class::Soon { compiles: false } => 1,
            Class::Soon { compiles: true } => 2,
        }
    }
}

/// One piece of queued work.
struct Task {
    /// Names it for [`Scheduler::urge`] and [`Scheduler::withdraw`]: a pipeline
    /// key or an address.
    id: u128,
    class: Class,
    run: Box<dyn FnOnce() + Send>,
}

#[derive(Default)]
struct State {
    waiting: [VecDeque<Task>; 3],
    /// Pool jobs of ours, posted or running.
    workers: usize,
    /// `Soon` compiles running on them.
    compiling: usize,
    /// Places held.
    held: usize,
    /// Threads someone waits for that wait for a place.
    pressed: usize,
}

/// See the module text. The process has one ([`shared`]); tests make their own.
pub(in crate::pipeline) struct Scheduler {
    state: Mutex<State>,
    /// A place is free, or a thread that waits for one became pressed.
    freed: Condvar,
    limit: usize,
    /// Pool threads it may use at once.
    workers: fn() -> usize,
}

/// Translations and driver compiles at once on `logical` processors: all but
/// two, which stay for the frame.
pub(in crate::pipeline) const fn limit_for(logical: usize) -> usize {
    if logical > 3 { logical - 2 } else { 1 }
}

/// Pool threads for a pool that runs background work on `background`: one stays
/// free for other work, where there are two.
const fn share_of(background: usize) -> usize {
    if background > 2 { background - 1 } else { 1 }
}

/// The process's scheduler.
pub(in crate::pipeline) fn shared() -> &'static Scheduler {
    static SHARED: LazyLock<Scheduler> = LazyLock::new(|| {
        let logical = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        Scheduler::new(limit_for(logical), || share_of(crate::workers::background_limit(pool().workers())))
    });
    &SHARED
}

fn pool() -> &'static crate::workers::Pool {
    crate::workers::shared().unwrap_or_else(|refusal| enginehook_contract::refusal::stop(SEAM, refusal))
}

thread_local! {
    static APART: Cell<bool> = const { Cell::new(false) };
}

/// The calling thread takes no place from now on: it is one of the
/// preparation's, which sizes itself and runs without the title.
pub(in crate::pipeline) fn sized_apart() {
    APART.set(true);
}

/// The right to translate or to compile; gives the place back when dropped.
pub(in crate::pipeline) struct Place(Option<&'static Scheduler>);

impl Drop for Place {
    fn drop(&mut self) {
        let Some(scheduler) = self.0 else { return };
        scheduler.lock().held -= 1;
        hitch::released(std::ptr::from_ref(scheduler) as usize);
        scheduler.freed.notify_all();
    }
}

impl Scheduler {
    pub(in crate::pipeline) const fn new(limit: usize, workers: fn() -> usize) -> Self {
        let state = State { waiting: [const { VecDeque::new() }; 3], workers: 0, compiling: 0, held: 0, pressed: 0 };
        Self { state: Mutex::new(state), freed: Condvar::new(), limit, workers }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues `run` under `id`, behind the others of its class.
    pub(in crate::pipeline) fn post(&'static self, id: u128, class: Class, run: impl FnOnce() + Send + 'static) {
        let task = Task { id, class, run: Box::new(run) };
        self.change(|state| state.waiting[class.row()].push_back(task));
    }

    /// Puts the task `id`, which draws are left out for, before all others; false
    /// when it does not wait here (it runs, or it ended).
    pub(in crate::pipeline) fn urge(&'static self, id: u128) -> bool {
        self.change(|state| {
            let found = state.waiting.iter_mut().find_map(|row| row.iter().position(|task| task.id == id).and_then(|at| row.remove(at)));
            let Some(task) = found else { return false };
            state.waiting[NOW].push_front(Task { class: Class::Now { draw: true }, ..task });
            true
        })
    }

    /// Takes a `Now` task out: who waits for it makes it.
    pub(in crate::pipeline) fn withdraw(&self, id: u128) {
        self.lock().waiting[NOW].retain(|task| task.id != id);
    }

    /// Changes what waits, and has the pool start on it if one more may.
    fn change<R>(&'static self, change: impl FnOnce(&mut State) -> R) -> R {
        let most = (self.workers)();
        let mut state = self.lock();
        let answer = change(&mut state);
        let start = state.workers < most && state.next(most).is_some();
        state.workers += usize::from(start);
        drop(state);
        if start && pool().post_background(Worker(self)).is_err() {
            count!(NO_ROOM);
            self.lock().workers -= 1;
        }
        answer
    }

    /// Runs one `Now` task on the calling thread, which is about to sleep for an
    /// answer; false when there is none, or when the thread makes an answer
    /// itself (see the module text).
    pub(in crate::pipeline) fn help(&self) -> bool {
        if lane::busy() {
            return false;
        }
        let task = self.lock().waiting[NOW].pop_front();
        let Some(task) = task else { return false };
        count!(HELPED);
        self.run(task);
        true
    }

    fn run(&self, task: Task) {
        let held = lane::hold();
        match task.class {
            Class::Now { draw: false } => {}
            Class::Now { draw: true } | Class::Soon { compiles: false } => _ = held.raise_to_normal(),
            Class::Soon { compiles: true } => held.quiet(),
        }
        (task.run)();
    }

    /// Waits for a place. Never called by a thread that holds one.
    pub(in crate::pipeline) fn place(&'static self) -> Place {
        if APART.get() {
            return Place(None);
        }
        let lane = lane::mine();
        let mut state = self.lock();
        if !state.free(self.limit, lane.is_quiet()) {
            let _waiting = hitch::waiting(hitch::On::Thread, "pipeline/place", std::ptr::from_ref(self) as usize);
            let mut pressed = false;
            while !state.free(self.limit, lane.is_quiet()) {
                if !pressed && !lane.is_quiet() {
                    pressed = true;
                    state.pressed += 1;
                }
                state = self.freed.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
            if pressed {
                state.pressed -= 1;
                // The last of them: a quiet one may go on where there is room.
                if state.pressed == 0 {
                    self.freed.notify_all();
                }
            }
        }
        state.held += 1;
        Place(Some(self))
    }

    /// Someone waits now for a thread that may be waiting for a place.
    fn pressed(&self) {
        // Under the lock: a thread between its test and its wait is not missed.
        drop(self.lock());
        self.freed.notify_all();
    }

    /// The pool's job: runs what waits until nothing does. After a task that may
    /// have compiled it lets the pool's other background work go first.
    fn work(&'static self) {
        let most = (self.workers)();
        loop {
            let task = {
                let mut state = self.lock();
                let Some(row) = state.next(most) else {
                    // Under the lock: a post that still counts this job has its
                    // task taken by it.
                    state.workers -= 1;
                    return;
                };
                state.compiling += usize::from(row == COMPILES);
                state.waiting[row].pop_front()
            };
            let Some(task) = task else { continue };
            let row = task.class.row();
            self.run(task);
            if row == COMPILES {
                self.lock().compiling -= 1;
            }
            if row != SHORT && pool().post_background(Worker(self)).is_ok() {
                return;
            }
        }
    }
}

const NOW: usize = Class::Now { draw: false }.row();
const SHORT: usize = Class::Soon { compiles: false }.row();
const COMPILES: usize = Class::Soon { compiles: true }.row();

impl State {
    /// The row a pool job takes from next, of a scheduler that may use `most`.
    fn next(&self, most: usize) -> Option<usize> {
        let quiet = most.saturating_sub(1).max(1);
        (0..self.waiting.len()).find(|&row| !self.waiting[row].is_empty() && (row != COMPILES || self.compiling < quiet))
    }

    fn free(&self, limit: usize, quiet: bool) -> bool {
        self.held < limit && !(quiet && self.pressed != 0)
    }
}

/// A job of the pool's.
struct Worker(&'static Scheduler);

impl crate::workers::Job for Worker {
    fn run(self) {
        self.0.work();
    }
}

#[cfg(test)]
#[path = "tests/scheduler.rs"]
mod tests;
