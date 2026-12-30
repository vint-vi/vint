//! What one thread makes that others may wait for, and its priority meanwhile.
//!
//! A thread that makes an answer holds its lane ([`hold`]) until the answer is
//! there. A thread that must sleep for it raises the lane to its own priority
//! ([`Lane::raise_to_mine`]): a compile on a thread below the one that needs it
//! would hold both back. The thread has its priority again when it holds nothing.
//!
//! In a build that compiles on threads made for it ([`super::super::compile_stack`])
//! a compile under way keeps the priority it began with.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use enginehook_telemetry::count;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, GetThreadPriority, OpenThread, SetThreadPriority, THREAD_PRIORITY,
    THREAD_PRIORITY_NORMAL, THREAD_QUERY_INFORMATION, THREAD_SET_INFORMATION,
};
use windows::core::Owned;

/// A thread another one can raise.
struct Thread(Option<Owned<HANDLE>>);

// SAFETY: a thread handle may be used and closed by any thread.
unsafe impl Send for Thread {}
// SAFETY: as above; the two calls on it are thread-safe.
unsafe impl Sync for Thread {}

impl Thread {
    /// Without a handle its priority stays as it is: a scheduling hint is lost.
    fn this() -> Self {
        // SAFETY: reads the calling thread's id and opens it; the handle is owned.
        Self(unsafe { OpenThread(THREAD_SET_INFORMATION | THREAD_QUERY_INFORMATION, false, GetCurrentThreadId()).ok().map(|handle| Owned::new(handle)) })
    }

    fn priority(&self) -> Option<i32> {
        // SAFETY: the handle is open for queries.
        self.0.as_ref().map(|thread| unsafe { GetThreadPriority(**thread) })
    }

    fn set(&self, priority: i32) {
        if let Some(thread) = &self.0 {
            // SAFETY: the handle is open for this; a failure leaves the priority.
            let _ = unsafe { SetThreadPriority(**thread, THREAD_PRIORITY(priority)) };
        }
    }
}

#[derive(Default)]
struct State {
    /// Answers the thread makes now.
    holds: u32,
    /// Its own priority, while it has another's.
    own: Option<i32>,
}

/// One thread's.
pub(in crate::pipeline) struct Lane {
    thread: Thread,
    state: Mutex<State>,
    /// It makes something nobody waits for.
    quiet: AtomicBool,
}

thread_local! {
    static MINE: Arc<Lane> = Arc::new(Lane { thread: Thread::this(), state: Mutex::default(), quiet: AtomicBool::new(false) });
}

/// The calling thread's.
pub(in crate::pipeline) fn mine() -> Arc<Lane> {
    MINE.with(Arc::clone)
}

/// The calling thread makes an answer until the guard goes.
pub(in crate::pipeline) fn hold() -> Held {
    let lane = mine();
    lane.lock().holds += 1;
    Held(lane)
}

/// Whether the calling thread makes an answer now.
pub(in crate::pipeline) fn busy() -> bool {
    MINE.with(|lane| lane.lock().holds != 0)
}

/// One answer being made ([`hold`]).
pub(in crate::pipeline) struct Held(Arc<Lane>);

impl std::ops::Deref for Held {
    type Target = Arc<Lane>;

    fn deref(&self) -> &Arc<Lane> {
        &self.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.holds -= 1;
        if state.holds == 0 {
            self.0.quiet.store(false, Relaxed);
            if let Some(own) = state.own.take() {
                self.0.thread.set(own);
            }
        }
    }
}

impl Lane {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Nobody waits for what the thread makes.
    pub(super) fn quiet(&self) {
        self.quiet.store(true, Relaxed);
    }

    pub(super) fn is_quiet(&self) -> bool {
        self.quiet.load(Relaxed)
    }

    /// The calling thread waits for what this one makes.
    pub(in crate::pipeline) fn raise_to_mine(&self) {
        // SAFETY: the calling thread's pseudo handle.
        let mine = unsafe { GetThreadPriority(GetCurrentThread()) };
        if self.raise(mine.min(THREAD_PRIORITY_NORMAL.0)) {
            count!(super::RAISED);
        }
    }

    /// A draw is left out until what this one makes is there.
    pub(in crate::pipeline) fn raise_for_draw(&self) {
        if self.raise_to_normal() {
            count!(super::RAISED);
        }
    }

    /// True when it runs higher now.
    pub(super) fn raise_to_normal(&self) -> bool {
        self.raise(THREAD_PRIORITY_NORMAL.0)
    }

    /// At least `priority` until it holds nothing; nothing when it already does.
    fn raise(&self, priority: i32) -> bool {
        let raised = {
            let mut state = self.lock();
            if state.holds == 0 {
                return false;
            }
            let now = self.thread.priority();
            let raised = now.is_some_and(|now| now < priority);
            if raised {
                state.own = state.own.or(now);
                self.thread.set(priority);
            }
            raised
        };
        if self.quiet.swap(false, Relaxed) {
            super::shared().pressed();
        }
        raised
    }
}
