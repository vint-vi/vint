use super::*;

pub struct Queue {
    pub(super) ports: [Arc<Port>; 2],
    pub(super) monitors: Monitors,
    pub(super) terminated: AtomicBool,
    pub(super) delayed: Mutex<BTreeMap<u64, Task>>,
    pub(super) running: Mutex<(usize, Option<(usize, usize)>)>,
    pub(super) idle: Condvar,
}

impl Queue {
    pub(super) fn new(ports: [Arc<Port>; 2]) -> Arc<Queue> {
        Arc::new(Queue {
            ports,
            monitors: Monitors::default(),
            terminated: AtomicBool::new(false),
            delayed: Mutex::default(),
            running: Mutex::default(),
            idle: Condvar::new(),
        })
    }

    pub(super) fn submit(self: &Arc<Self>, port: u32, delay_ms: u32, mut task: Task) -> HRESULT {
        static NEXT_DELAYED: AtomicU64 = AtomicU64::new(0);
        if port > COMPLETION {
            return E_INVALIDARG;
        }
        if self.terminated.load(Ordering::Acquire) {
            return E_ABORT;
        }
        task.queue = Arc::downgrade(self);
        if delay_ms == 0 {
            return self.deliver(port, task, false);
        }
        let id = NEXT_DELAYED.fetch_add(1, Ordering::Relaxed);
        {
            let mut delayed = lock(&self.delayed);
            if self.terminated.load(Ordering::Acquire) {
                return E_ABORT;
            }
            lock(&self.running).0 += 1;
            delayed.insert(id, task);
        }
        let queue = self.clone();
        let delay = Duration::from_millis(delay_ms.into());
        TIMER.after(
            delay,
            Box::new(move || {
                POOL.submit(Pooled::Job(Box::new(move || {
                    let task = lock(&queue.delayed).remove(&id);
                    if let Some(task) = task {
                        queue.deliver(port, task, true);
                    }
                })));
            }),
        );
        S_OK
    }

    /// Hands a task to its port. `counted` tasks (delayed ones) were already
    /// added to `running` at submit time, so they are not counted twice.
    pub(super) fn deliver(self: &Arc<Self>, port: u32, task: Task, counted: bool) -> HRESULT {
        let target = &self.ports[port as usize];
        let inline = {
            let mut running = lock(&self.running);
            if self.terminated.load(Ordering::Acquire) {
                drop(running);
                if counted {
                    task.run(true);
                }
                return E_ABORT;
            }
            running.0 += usize::from(!counted);
            if target.mode == Mode::Immediate {
                Some(task)
            } else {
                target.submit(task);
                None
            }
        };
        if let Some(task) = inline {
            target.submit(task);
        }
        self.monitors.notify(Arc::as_ptr(self), port);
        S_OK
    }

    /// A task finished. When the last one of a terminated queue ends, the
    /// terminate callback fires (it must see no running work).
    pub(super) fn ran(&self) {
        let terminated = {
            let mut running = lock(&self.running);
            running.0 -= 1;
            self.idle.notify_all();
            if running.0 > 0 {
                return;
            }
            running.1.take()
        };
        if let Some((context, callback)) = terminated {
            let callback: TerminatedCallback = unsafe { std::mem::transmute(callback) };
            callback(context as *mut c_void);
        }
    }
}

/// Locks, carrying on with the data of a mutex a panicking thread poisoned: the
/// async layer's state stays consistent per operation, and one dead worker must
/// not take every title call down. Logged once so a first panic is not silent.
pub(super) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| poisoned("mutex", e))
}

pub(super) fn poisoned<T>(what: &str, e: std::sync::PoisonError<T>) -> T {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::warn!(what, "xasync: a lock was poisoned by a panicking thread; continuing with its data (logged once)");
    });
    e.into_inner()
}

pub(super) static PROCESS_QUEUE: Mutex<Option<Option<Arc<Queue>>>> = Mutex::new(None);

pub(super) fn process_queue() -> Option<Arc<Queue>> {
    lock(&PROCESS_QUEUE)
        .get_or_insert_with(|| {
            Some(Queue::new([
                Port::new(Mode::ThreadPool),
                Port::new(Mode::ThreadPool),
            ]))
        })
        .clone()
}

pub(super) fn queue(handle: *const Queue) -> Option<Arc<Queue>> {
    if handle.is_null() {
        return process_queue();
    }
    unsafe {
        Arc::increment_strong_count(handle);
        Some(Arc::from_raw(handle))
    }
}
