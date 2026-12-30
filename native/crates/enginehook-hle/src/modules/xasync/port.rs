use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Manual,
    ThreadPool,
    Serialized,
    Immediate,
}

impl Mode {
    pub(super) fn from_raw(mode: u32) -> Option<Mode> {
        [
            Mode::Manual,
            Mode::ThreadPool,
            Mode::Serialized,
            Mode::Immediate,
        ]
        .get(mode as usize)
        .copied()
    }
}

thread_local! {
    pub(super) static RUNNING: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone)]
pub(super) struct Task {
    pub(super) context: usize,
    pub(super) callback: usize,
    pub(super) queue: Weak<Queue>,
}

impl Task {
    pub(super) fn new(context: *mut c_void, callback: Callback) -> Task {
        Task {
            context: context as usize,
            callback: callback as usize,
            queue: Weak::new(),
        }
    }

    pub(super) fn run(self, canceled: bool) {
        let callback: Callback = unsafe { std::mem::transmute(self.callback) };
        RUNNING.with_borrow_mut(|r| r.push(self.queue.as_ptr() as usize));
        callback(self.context as *mut c_void, canceled);
        RUNNING.with_borrow_mut(|r| r.pop());
        if let Some(queue) = self.queue.upgrade() {
            queue.ran();
        }
    }

    pub(super) fn of(&self, queue: &Arc<Queue>) -> bool {
        std::ptr::eq(self.queue.as_ptr(), Arc::as_ptr(queue))
    }
}

pub(super) struct Port {
    pub(super) mode: Mode,
    pub(super) tasks: Mutex<VecDeque<Task>>,
    pub(super) ready: Condvar,
}

impl Port {
    pub(super) fn new(mode: Mode) -> Arc<Port> {
        let port = Arc::new(Port {
            mode,
            tasks: Mutex::default(),
            ready: Condvar::new(),
        });
        if mode == Mode::Serialized {
            let worker = port.clone();
            std::thread::spawn(move || {
                loop {
                    match worker.take(1000, || false) {
                        Some(task) => task.run(false),
                        None if Arc::strong_count(&worker) == 1 => break,
                        None => {}
                    }
                }
            });
        }
        port
    }

    pub(super) fn submit(&self, task: Task) {
        match self.mode {
            Mode::Immediate => task.run(false),
            Mode::ThreadPool => POOL.submit(Pooled::Task(task)),
            Mode::Manual | Mode::Serialized => {
                lock(&self.tasks).push_back(task);
                self.ready.notify_one();
            }
        }
    }

    pub(super) fn take(&self, timeout_ms: u32, ended: impl Fn() -> bool) -> Option<Task> {
        let waiting = |t: &mut VecDeque<Task>| t.is_empty() && !ended();
        let tasks = lock(&self.tasks);
        let mut tasks = if timeout_ms == INFINITE {
            self.ready
                .wait_while(tasks, waiting)
                .unwrap_or_else(|e| poisoned("xasync", e))
        } else {
            let timeout = Duration::from_millis(timeout_ms.into());
            self.ready
                .wait_timeout_while(tasks, timeout, waiting)
                .unwrap_or_else(|e| poisoned("xasync", e))
                .0
        };
        tasks.pop_front()
    }
}
