use super::*;

pub(super) type Due = BTreeMap<(Instant, u64), Job>;

pub(super) struct Timer {
    pub(super) state: Mutex<(Due, bool)>,
    pub(super) ready: Condvar,
}

pub(super) static TIMER: Timer = Timer {
    state: Mutex::new((BTreeMap::new(), false)),
    ready: Condvar::new(),
};

impl Timer {
    pub(super) fn after(&'static self, delay: Duration, job: Job) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let now = Instant::now();
        let due = now.checked_add(delay).unwrap_or(now);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut state = lock(&self.state);
        state.0.insert((due, id), job);
        if state.1 {
            self.ready.notify_one();
        } else {
            state.1 = true;
            std::thread::spawn(move || self.run());
        }
    }

    pub(super) fn run(&self) {
        let mut state = lock(&self.state);
        loop {
            let now = Instant::now();
            state = match state.0.first_key_value().map(|(&(due, _), _)| due) {
                None => self.ready.wait(state).unwrap_or_else(|e| poisoned("xasync", e)),
                Some(due) if due > now => {
                    self.ready
                        .wait_timeout(state, due - now)
                        .unwrap_or_else(|e| poisoned("xasync", e))
                        .0
                }
                Some(_) => {
                    let job = state.0.pop_first().map(|(_, job)| job);
                    drop(state);
                    if let Some(job) = job {
                        job();
                    }
                    lock(&self.state)
                }
            };
        }
    }
}
