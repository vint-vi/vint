use super::*;

pub(super) type Job = Box<dyn FnOnce() + Send>;

pub(super) enum Pooled {
    Task(Task),
    Job(Job),
}

impl Pooled {
    pub(super) fn run(self) {
        match self {
            Pooled::Task(task) => task.run(false),
            Pooled::Job(job) => job(),
        }
    }
}

pub(super) const STALL: Duration = Duration::from_millis(50);

/// Shared worker pool for task-queue work and short jobs. It grows only when
/// queued work waits and no worker took anything for `STALL`: title tasks may
/// block on each other, so a fixed pool could deadlock, while an eager one
/// would spawn a thread per task. Idle workers park on `ready` and are
/// reused: a later burst wakes them instead of creating threads again.
pub(super) struct Pool {
    pub(super) state: Mutex<PoolState>,
    pub(super) ready: Condvar,
    pub(super) cap: usize,
}

pub(super) struct PoolState {
    pub(super) tasks: VecDeque<Pooled>,
    pub(super) idle: usize,
    pub(super) workers: usize,
    pub(super) taken: u64,
    pub(super) watching: bool,
}

pub(super) static POOL: Pool = Pool::new(0);

impl Pool {
    pub(super) const fn new(cap: usize) -> Pool {
        Pool {
            state: Mutex::new(PoolState {
                tasks: VecDeque::new(),
                idle: 0,
                workers: 0,
                taken: 0,
                watching: false,
            }),
            ready: Condvar::new(),
            cap,
        }
    }

    pub(super) fn cap(&self) -> usize {
        static CORES: LazyLock<usize> =
            LazyLock::new(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
        if self.cap > 0 {
            self.cap
        } else {
            (*CORES * 2).max(4)
        }
    }

    pub(super) fn submit(&'static self, work: Pooled) {
        let mut state = lock(&self.state);
        state.tasks.push_back(work);
        if state.tasks.len() <= state.idle {
            self.ready.notify_one();
        } else if state.workers < self.cap() {
            self.start(&mut state);
        } else {
            self.watch(&mut state);
        }
    }

    pub(super) fn start(&'static self, state: &mut PoolState) {
        state.workers += 1;
        let started = std::thread::Builder::new().name("eh-xasync".into()).spawn(move || self.work());
        if let Err(error) = started {
            state.workers -= 1;
            tracing::warn!(%error, "a task-queue pool thread could not start; queued work waits for a running one");
        }
    }

    pub(super) fn watch(&'static self, state: &mut PoolState) {
        if !state.watching {
            state.watching = true;
            let seen = state.taken;
            TIMER.after(STALL, Box::new(move || self.check(seen)));
        }
    }

    pub(super) fn check(&'static self, seen: u64) {
        let mut state = lock(&self.state);
        state.watching = false;
        if state.tasks.len() <= state.idle {
            return;
        }
        if state.taken == seen {
            self.start(&mut state);
        }
        self.watch(&mut state);
    }

    pub(super) fn work(&self) {
        let mut state = lock(&self.state);
        loop {
            while state.tasks.is_empty() {
                state.idle += 1;
                state = self.ready.wait(state).unwrap_or_else(|e| poisoned("pool", e));
                state.idle -= 1;
            }
            let work = state.tasks.pop_front();
            state.taken += 1;
            drop(state);
            if let Some(work) = work {
                work.run();
            }
            state = lock(&self.state);
        }
    }

    /// Moves this queue's pooled tasks into `out`, in order, leaving every other
    /// task and job queued. Works in place: no second deque is built.
    pub(super) fn take_tasks(&self, queue: &Arc<Queue>, out: &mut Vec<Task>) {
        let mut state = lock(&self.state);
        for _ in 0..state.tasks.len() {
            match state.tasks.pop_front() {
                Some(Pooled::Task(task)) if task.of(queue) => out.push(task),
                Some(other) => state.tasks.push_back(other),
                None => break,
            }
        }
    }
}
