//! The one CPU worker pool of the host: every job the frame path hands off
//! (DirectStorage decode, large texture detiles) runs on this set of
//! below-normal-priority threads, so the title's own threads always run
//! first and our helpers never oversubscribe the spare cores with separate
//! pools. `enginehook prewarm` (title closed) starts it with the conversion's
//! threads ([`start_shared_offline`]) for the converted-asset cache.
//!
//! - **Size** (host fact, once at the first use): logical processors minus
//!   the ones the title keeps busy ([`TITLE_BUSY`]), within
//!   `[MIN_WORKERS, MAX_WORKERS]` ([`worker_count`]). Idle threads sleep on
//!   one condition variable; a post wakes one, a batch wakes all.
//! - **Priorities**: one injector queue per [`Priority`]. *Waited* work
//!   (someone blocks on it: a streaming decode, a detile batch) always goes
//!   first. *Background* work (nothing waits for it)
//!   runs only when no waited job is queued, on at most
//!   [`background_limit`] threads at once, so a waited job always finds a
//!   free thread or a caller that helps.
//! - **Placement**: the play pool's threads take their ideal processor on
//!   the spare tail of the title's processor order ([`place_current`]), the
//!   SMT siblings the title's frame threads never ask for. A hint, not a
//!   mask: the OS still runs them anywhere idle. On a host with fast and slow
//!   cores that tail is the slow ones: the pool is wide and below normal
//!   priority, and who waits for a job runs jobs too, on its own core.
//! - **Callers help**: a thread that waits for waited work runs queued
//!   waited jobs itself ([`Pool::help`], [`Pool::run_batch`]) instead of
//!   sleeping behind a starved pool thread.
//! - **No per-job allocation**: a single job is moved by value into an
//!   inline slot ([`INLINE_BYTES`]) of a queue that keeps its capacity; a
//!   batch lives on its caller's stack.
//!
//! A job never unwinds: each one reports its own failure by name. An unwind
//! that escapes a job stops the product (`workers-job-panicked`); a batch
//! job's unwind is the caller's named refusal.

// VINT, 2026-12-30. Archive lanes are enabled only for a Direct play pool.
#[path = "workers_direct.rs"]
mod direct;
pub use direct::configure_direct;
pub(crate) use direct::TEXTURE_BYTES;
#[cfg(test)]
pub(crate) use direct::archive_test_pool;

use std::cell::Cell;
use std::collections::VecDeque;
use std::mem::{MaybeUninit, align_of, size_of};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::{JoinHandle, Thread};
use std::time::Instant;

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

counters! {
    // Jobs posted per priority; units: that queue's depth after the post
    // (units / events = the mean depth a post sees).
    pub WAITED_POSTED = "workers/waited-posted";
    pub BACKGROUND_POSTED = "workers/background-posted";
    // Jobs started per priority; units: nanoseconds from post to start.
    pub WAITED_STARTED = "workers/waited-wait-ns";
    pub BACKGROUND_STARTED = "workers/background-wait-ns";
    // Waited jobs (single jobs or batches joined) run by a waiting caller.
    pub HELPED = "workers/helped";
    // Background posts refused because the queue was at its room.
    pub BACKGROUND_FULL = "workers/background-full";
}

/// Seam named by a stop of the pool itself.
pub const SEAM: &str = "host/workers";
/// A pool thread could not be created.
pub const SPAWN_FAILED: Refusal = Refusal::new("workers-spawn-failed");
/// A single job unwound (a defect: it must report its own failure).
pub const JOB_PANICKED: Refusal = Refusal::new("workers-job-panicked");

/// Logical processors the title keeps busy while streaming hardest (run,
/// driving fast in the city: 9-10 cores summed over the title's threads and
/// ours, sampled per second).
pub const TITLE_BUSY: usize = 10;
pub const MIN_WORKERS: usize = 2;
/// Also the number of per-worker decode counters (`dstorage/decode-w0..7`).
pub const MAX_WORKERS: usize = 8;
/// Most threads running background jobs at once.
pub const MAX_BACKGROUND: usize = 3;
/// Bytes of one single job, moved by value into its queue slot.
pub const INLINE_BYTES: usize = 96;
/// Waited entries the queue holds without growing: every DirectStorage
/// queue's read ring full (32 queues x 63 reads), plus batches.
const WAITED_ROOM: usize = 2048;
/// Background jobs queued at most ([`Pool::post_background`] refuses more).
pub const BACKGROUND_ROOM: usize = 256;

/// Pool threads for a host with `logical` processors (pure).
pub fn worker_count(logical: usize) -> usize {
    logical.saturating_sub(TITLE_BUSY).clamp(MIN_WORKERS, MAX_WORKERS)
}

/// Threads that may run background jobs at once in a pool of `workers`
/// (pure): half of them, at least one, at most [`MAX_BACKGROUND`].
pub fn background_limit(workers: usize) -> usize {
    (workers / 2).clamp(1, MAX_BACKGROUND)
}

/// The two classes of work, in the order they run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Someone blocks until it finished.
    Waited,
    /// Nothing waits for it; it yields to every waited job.
    Background,
    /// A game thread waits synchronously.
    Urgent,
    /// Direct only. Retain its byte charge until the job returns.
    Texture(u32),
}

/// One unit of work, moved into the pool by value and run once.
pub trait Job: Send + 'static {
    /// Runs the job; it reports its own result (it must not unwind).
    fn run(self);
}

#[repr(C, align(16))]
struct Inline([MaybeUninit<u8>; INLINE_BYTES]);

/// A single job in its inline slot.
struct Once {
    call: unsafe fn(*mut Inline),
    payload: Inline,
    posted: Option<Instant>,
}

// SAFETY: the payload holds a `Job` (`Send`), moved out once by `call`.
unsafe impl Send for Once {}

impl Once {
    fn new<J: Job>(job: J) -> Once {
        const { assert!(size_of::<J>() <= INLINE_BYTES && align_of::<J>() <= 16, "job larger than its inline slot") };
        /// # Safety
        /// `payload` holds a `J` written by `new::<J>`, read here once.
        unsafe fn call<J: Job>(payload: *mut Inline) {
            // SAFETY: the caller's contract.
            unsafe { payload.cast::<J>().read() }.run();
        }
        let mut payload = Inline([MaybeUninit::uninit(); INLINE_BYTES]);
        // SAFETY: the slot is large and aligned enough (asserted above).
        unsafe { (&raw mut payload).cast::<J>().write(job) };
        Once { call: call::<J>, payload, posted: stamp() }
    }

    fn run(mut self) {
        // SAFETY: `payload` was written by `new` with the `J` of `call`, and
        // `self` is consumed: the job is read exactly once.
        unsafe { (self.call)(&raw mut self.payload) }
    }
}

fn stamp() -> Option<Instant> {
    enginehook_telemetry::enabled().then(Instant::now)
}

/// One posted batch: `jobs` indexes claimed by any thread, run by
/// `run(ctx, index)`. Lives on its caller's stack ([`Pool::run_batch`]).
struct Batch {
    jobs: usize,
    next: AtomicUsize,
    /// Pool or helping threads currently holding this batch.
    holders: AtomicUsize,
    /// Jobs run by threads other than the caller.
    helped: AtomicUsize,
    failed: OnceLock<Refusal>,
    panicked: Refusal,
    run: unsafe fn(*const (), usize) -> Result<(), Refusal>,
    ctx: *const (),
    caller: Thread,
}

// SAFETY: `ctx` names the caller's `Sync` closure, alive until the caller saw
// `holders` 0 after taking the batch out of the queue (`run_batch`).
unsafe impl Sync for Batch {}

impl Batch {
    /// Claims and runs jobs until none is left or one failed.
    fn drain(&self) -> usize {
        let mut ran = 0;
        while self.failed.get().is_none() {
            let index = self.next.fetch_add(1, Ordering::Relaxed);
            if index >= self.jobs {
                break;
            }
            // SAFETY: `ctx` matches `run` (`run_batch`), alive (see `Sync`).
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe { (self.run)(self.ctx, index) }));
            if let Err(why) = result.unwrap_or(Err(self.panicked)) {
                let _ = self.failed.set(why);
                // No thread claims the jobs left.
                self.next.store(self.jobs, Ordering::Relaxed);
            }
            ran += 1;
        }
        ran
    }

    fn exhausted(&self) -> bool {
        self.next.load(Ordering::Relaxed) >= self.jobs
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Posted(*const Batch);

enum Entry {
    Once(Once),
    Batch(Posted),
}

// SAFETY: a batch pointer is only dereferenced while the batch is queued or
// held (see `Batch`'s `Sync`); `Once` is `Send`.
unsafe impl Send for Entry {}

enum Taken {
    Once(Once, Priority),
    Batch(Posted),
}

struct State {
    direct: Option<direct::Schedule>,
    waited: VecDeque<Entry>,
    background: VecDeque<Once>,
    background_running: usize,
    shutdown: bool,
}

impl State {
    /// The next waited work: a single job (taken out) or the front batch
    /// (held, left queued while it has jobs). Exhausted batches are dropped.
    fn take_waited(&mut self) -> Option<Taken> {
        loop {
            let posted = match self.waited.front()? {
                Entry::Batch(posted) => *posted,
                Entry::Once(_) => {
                    let Some(Entry::Once(once)) = self.waited.pop_front() else { unreachable!("front is a single job") };
                    return Some(Taken::Once(once, Priority::Waited));
                }
            };
            // SAFETY: a queued batch is alive (its caller takes it out under
            // this lock before it waits for the holders).
            let batch = unsafe { &*posted.0 };
            if batch.exhausted() {
                self.waited.pop_front();
                continue;
            }
            batch.holders.fetch_add(1, Ordering::Relaxed);
            return Some(Taken::Batch(posted));
        }
    }
}

struct Inner {
    state: Mutex<State>,
    ready: Condvar,
    space: Condvar,
    background_limit: usize,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A worker pool. The product uses the one [`shared`] pool; tests build
/// their own and [`shutdown`](Pool::shutdown) it.
pub struct Pool {
    inner: Arc<Inner>,
    workers: usize,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

thread_local! {
    static INDEX: Cell<Option<usize>> = const { Cell::new(None) };
}

/// The calling thread's index in its pool, `None` off the pool (a caller
/// that helps).
pub fn worker_index() -> Option<usize> {
    INDEX.get()
}

static SHARED: OnceLock<Result<Pool, Refusal>> = OnceLock::new();

/// The host's one pool, started on the first call. A spawn failure is kept
/// and answered by name on every later call.
pub fn shared() -> Result<&'static Pool, Refusal> {
    let pool = SHARED.get_or_init(|| {
        let logical = std::thread::available_parallelism().map_or(MIN_WORKERS, std::num::NonZeroUsize::get);
        let workers = worker_count(logical);
        Pool::start_placed(workers, background_limit(workers), "enginehook-worker", true, None)
    });
    pool.as_ref().map_err(|e| *e)
}

pub use enginehook_host::cpus::Work;

/// Gives the calling thread its ideal processor on the spare tail of the
/// title's processor order (`enginehook_host::cpus::Placement`): for our
/// long-lived frame-path threads (this pool, the DirectStorage queue
/// workers). A scheduling hint only; answers the processor chosen.
pub fn place_current(work: Work) -> Option<u8> {
    enginehook_host::cpus::place_current(work)
}

/// The shared pool was already started (at its play width) when an offline
/// command asked for it with the conversion's threads.
pub const SHARED_STARTED: Refusal = Refusal::new("workers-shared-started");

/// Hands the user's number of conversion threads to the rule every phase
/// asks ([`enginehook_host::conversion_threads`]); `None`: automatic.
pub fn choose_conversion_threads(threads: Option<usize>) {
    enginehook_host::conversion_threads::choose(threads);
}

/// Pool threads for an offline command that converts on `threads` (pure): the
/// caller helps its own batches, so it is one of them. At least one, for
/// background work, which no caller helps with.
pub fn offline_worker_count(threads: usize) -> usize {
    threads.saturating_sub(1).max(1)
}

/// Starts the host's one pool for an offline command with the title closed
/// (`enginehook prewarm`), after the settings are loaded:
/// [`offline_worker_count`] of the conversion's threads, every one of which
/// may run background work. Must come before any [`shared`] call of the
/// process, else [`SHARED_STARTED`].
pub fn start_shared_offline() -> Result<&'static Pool, Refusal> {
    let mut fresh = false;
    let pool = SHARED.get_or_init(|| {
        fresh = true;
        use enginehook_host::conversion_threads::{Phase, now};
        let workers = offline_worker_count(now(Phase::Own));
        Pool::start(workers, workers, "enginehook-worker")
    });
    if !fresh {
        return Err(SHARED_STARTED);
    }
    pool.as_ref().map_err(|e| *e)
}

impl Pool {
    /// Starts `workers` threads named `name-<index>`, of which at most
    /// `background_limit` run background jobs at once.
    pub fn start(workers: usize, background_limit: usize, name: &str) -> Result<Pool, Refusal> {
        Pool::start_placed(workers, background_limit, name, false, None)
    }

    /// [`Pool::start`]; with `placed`, each thread takes its ideal processor
    /// on the spare tail ([`place_current`]). The offline pool is not placed:
    /// with the title closed every processor is free.
    fn start_placed(workers: usize, background_limit: usize, name: &str, placed: bool, direct: Option<usize>) -> Result<Pool, Refusal> {
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                direct: direct.map(|cores| direct::Schedule::new(workers, cores)),
                waited: VecDeque::with_capacity(WAITED_ROOM),
                background: VecDeque::with_capacity(BACKGROUND_ROOM),
                background_running: 0,
                shutdown: false,
            }),
            ready: Condvar::new(),
            space: Condvar::new(),
            background_limit: background_limit.max(1),
        });
        let pool = Pool { inner, workers, threads: Mutex::new(Vec::with_capacity(workers)) };
        for index in 0..workers {
            let inner = Arc::clone(&pool.inner);
            match crate::pipeline::prepare::compile_stack::sized(std::thread::Builder::new().name(format!("{name}-{index}"))).spawn(move || work(&inner, index, placed, direct.is_some())) {
                Ok(handle) => pool.threads.lock().unwrap_or_else(|e| e.into_inner()).push(handle),
                Err(_) => {
                    pool.shutdown();
                    return Err(SPAWN_FAILED);
                }
            }
        }
        Ok(pool)
    }

    /// Pool threads.
    pub fn workers(&self) -> usize {
        self.workers
    }

    /// Hands a waited `job` to the pool.
    pub fn post<J: Job>(&self, job: J) {
        let once = Once::new(job);
        let mut state = self.inner.lock();
        state.waited.push_back(Entry::Once(once));
        count!(WAITED_POSTED, state.waited.len());
        drop(state);
        self.inner.ready.notify_one();
    }

    /// Hands a background `job` to the pool, or gives it back when
    /// [`BACKGROUND_ROOM`] jobs are already queued (the caller decides).
    pub fn post_background<J: Job>(&self, job: J) -> Result<(), J> {
        let mut state = self.inner.lock();
        if state.background.len() >= BACKGROUND_ROOM {
            count!(BACKGROUND_FULL);
            return Err(job);
        }
        state.background.push_back(Once::new(job));
        count!(BACKGROUND_POSTED, state.background.len());
        drop(state);
        self.inner.ready.notify_one();
        Ok(())
    }

    /// Runs one queued waited job (or joins the front batch) on the calling
    /// thread: for a thread about to wait on waited work. Answers whether it
    /// ran anything; background work is never run here.
    pub fn help(&self) -> bool {
        let taken = self.inner.lock().take_waited();
        match taken {
            Some(taken) => {
                count!(HELPED);
                run(taken);
                true
            }
            None => false,
        }
    }

    /// Runs `run(0..jobs)` on the pool and the calling thread (waited
    /// priority); answers when every job finished, with the first refusal a
    /// job answered (`panicked` for one that unwound), else the number of
    /// jobs other threads ran.
    pub fn run_batch<F: Fn(usize) -> Result<(), Refusal> + Sync>(&self, jobs: usize, run: &F, panicked: Refusal) -> Result<usize, Refusal> {
        /// # Safety
        /// `ctx` is the `&F` `run_batch` posted, alive until it returns.
        unsafe fn call<F: Fn(usize) -> Result<(), Refusal> + Sync>(ctx: *const (), index: usize) -> Result<(), Refusal> {
            // SAFETY: the caller's contract.
            unsafe { (*ctx.cast::<F>())(index) }
        }
        let batch = Batch {
            jobs,
            next: AtomicUsize::new(0),
            holders: AtomicUsize::new(0),
            helped: AtomicUsize::new(0),
            failed: OnceLock::new(),
            panicked,
            run: call::<F>,
            ctx: std::ptr::from_ref(run).cast(),
            caller: std::thread::current(),
        };
        let posted = Posted(&raw const batch);
        {
            let mut state = self.inner.lock();
            state.waited.push_back(Entry::Batch(posted));
            count!(WAITED_POSTED, state.waited.len());
        }
        self.inner.ready.notify_all();
        batch.drain();
        // No thread takes the batch any more; wait for those holding it.
        {
            let mut state = self.inner.lock();
            if let Some(at) = state.waited.iter().position(|e| matches!(e, Entry::Batch(p) if *p == posted)) {
                state.waited.remove(at);
            }
        }
        {
            use enginehook_telemetry::hitch::{On, waiting};
            let _waiting = waiting(On::Thread, "workers/batch", posted.0 as usize);
            while batch.holders.load(Ordering::Acquire) != 0 {
                std::thread::park();
            }
        }
        match batch.failed.get() {
            Some(why) => Err(*why),
            None => Ok(batch.helped.load(Ordering::Relaxed)),
        }
    }

    /// Runs every job still queued, then ends the threads (tests; the
    /// shared pool lives as long as the process).
    pub fn shutdown(&self) {
        self.inner.lock().shutdown = true;
        self.inner.ready.notify_all();
        let threads = std::mem::take(&mut *self.threads.lock().unwrap_or_else(|e| e.into_inner()));
        for thread in threads {
            let _ = thread.join();
        }
    }
}

fn work(inner: &Inner, index: usize, placed: bool, direct: bool) {
    below_normal();
    if placed {
        if direct {
            let _ = enginehook_host::cpus::place_decode(index);
        } else {
            place_current(Work::Background);
        }
    }
    INDEX.set(Some(index));
    loop {
        let taken = {
            let mut state = inner.lock();
            loop {
                if let Some(taken) = state.next(inner) {
                    break taken;
                }
                if state.shutdown && state.waited.is_empty() && state.background.is_empty() && state.direct.as_ref().is_none_or(direct::Schedule::empty) {
                    return;
                }
                state = inner.ready.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        let priority = match &taken {
            Taken::Once(_, priority) => *priority,
            Taken::Batch(_) => Priority::Waited,
        };
        run(taken);
        if direct || priority == Priority::Background {
            inner.finished(priority);
        }
    }
}

fn run(taken: Taken) {
    match taken {
        Taken::Once(once, priority) => {
            let _posted = once.posted;
            match priority {
                Priority::Waited | Priority::Urgent | Priority::Texture(_) => count!(WAITED_STARTED, _posted.map_or(0, |at| at.elapsed().as_nanos())),
                Priority::Background => count!(BACKGROUND_STARTED, _posted.map_or(0, |at| at.elapsed().as_nanos())),
            }
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| once.run())).is_err() {
                enginehook_contract::refusal::stop(SEAM, JOB_PANICKED);
            }
        }
        Taken::Batch(posted) => {
            // SAFETY: held: the caller waits for `holders` 0 before it returns.
            let batch = unsafe { &*posted.0 };
            let ran = batch.drain();
            batch.helped.fetch_add(ran, Ordering::Relaxed);
            let caller = batch.caller.clone();
            enginehook_telemetry::hitch::released(posted.0 as usize);
            if batch.holders.fetch_sub(1, Ordering::AcqRel) == 1 {
                caller.unpark();
            }
        }
    }
}

/// Runs the calling thread below normal priority: pool threads yield to the
/// title's threads (a job never holds a frame), the conversion's to the
/// desktop.
pub fn below_normal() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: the pseudo handle of the calling thread; a failure keeps the
    // default priority (a scheduling hint, no correctness effect).
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

#[cfg(test)]
#[path = "workers_tests.rs"]
mod tests;
