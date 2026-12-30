//! Our audio worker threads.
//!
//! The console's Opus decoder (`xapu.dll`) and DSP (`chad.dll`) work beside
//! the title's CPU: the title queues a packet or a block and comes back for
//! its result one tick later. Decoding and convolving on the title's own
//! audio thread made that thread the one core that stayed full (a sibling port
//! measured decoding at about a third of it, xperf on a cutscene), so the
//! work runs here instead.
//!
//! A pool is a fixed set of threads, each with its own FIFO. Work is keyed
//! (an APU stream, a DSP stream): one key always goes to the same thread, so
//! its jobs run in the order they were queued, and a job never waits for a
//! lock another thread holds.
//!
//! Sizing follows Vodka (`apu/workers.rs`): a quarter
//! of the logical processors for Opus, at most four (fewer crackled on an
//! 8C/16T machine), and one or two threads for convolution.

use std::sync::mpsc::{Sender, channel};

pub(crate) struct Workers<J> {
    queues: Vec<Sender<J>>,
}

fn logical_processors() -> usize {
    std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get)
}

/// Opus decoding threads: four on 16 logical processors, two on eight.
pub(crate) fn opus_threads() -> usize {
    (logical_processors() / 4).clamp(1, 4)
}

/// Convolution threads: a second one only on large machines.
pub(crate) fn convolution_threads() -> usize {
    (logical_processors() / 16).clamp(1, 2)
}

impl<J: Send + 'static> Workers<J> {
    /// Starts `count` threads that run `run` on each job, in queue order.
    /// The threads live as long as the pool's queues do: the pools are
    /// process-wide statics, so for the whole process.
    pub(crate) fn spawn(name: &'static str, count: usize, run: fn(J)) -> Self {
        let queues = (0..count.max(1))
            .map(|i| {
                let (tx, rx) = channel::<J>();
                std::thread::Builder::new()
                    .name(format!("enginehook-{name}-{i}"))
                    .spawn(move || {
                        raise_priority();
                        while let Ok(job) = rx.recv() {
                            run(job);
                        }
                    })
                    .expect("audio worker thread");
                tx
            })
            .collect();
        Self { queues }
    }

    /// Queues `job` on the thread that owns `key`.
    pub(crate) fn send(&self, key: usize, job: J) {
        // A worker only stops when its queue is dropped; `run` catches the
        // job's own panics, so the thread is always there to receive.
        self.queues[key % self.queues.len()]
            .send(job)
            .unwrap_or_else(|_| panic!("audio worker for key {key} has exited"));
    }

    pub(crate) fn threads(&self) -> usize {
        self.queues.len()
    }
}

/// Audio runs above the title's ordinary threads, like the hardware beside it,
/// and prefers the processors the title's frame threads leave free, so its
/// preemption lands beside them instead of on a Subrender worker's sibling.
/// Its results are due one tick later: never a slow core by choice.
fn raise_priority() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
        };
        // SAFETY: our own thread's pseudo handle.
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
        enginehook_host::cpus::place_current(enginehook_host::cpus::Work::Waited);
    }
}
