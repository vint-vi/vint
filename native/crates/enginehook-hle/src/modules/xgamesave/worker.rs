//! The save worker: one long-lived thread that commits async updates, so the
//! title's `submit_async` returns at once. The title holds its savegame lock
//! across that call; file work done inside it stalls every job that waits on
//! the lock. Reads and deletes that follow a pending submit wait for its commit
//! (`settle`), so they see the data the title wrote. The commit itself stages
//! a new version folder and renames it into place (`store::commit`).
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Condvar, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use enginehook_contract::sink::Flushed;

use super::*;
use xasync::ProviderData;

struct Job {
    update: Update,
    block: usize,
}

/// Pending commits per container folder, with the condvar readers wait on.
static PENDING: Mutex<Option<HashMap<PathBuf, usize>>> = Mutex::new(None);
static SETTLED: Condvar = Condvar::new();
static QUEUE: OnceLock<Option<Sender<Job>>> = OnceLock::new();

thread_local! {
    /// This thread is the save worker.
    static WORKER: Cell<bool> = const { Cell::new(false) };
}

fn pending() -> std::sync::MutexGuard<'static, Option<HashMap<PathBuf, usize>>> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner())
}

fn sender() -> Option<&'static Sender<Job>> {
    QUEUE
        .get_or_init(|| {
            let (tx, rx) = channel();
            let spawned = std::thread::Builder::new()
                .name("save-worker".into())
                .spawn(move || run(rx));
            spawned.ok().map(|_| tx)
        })
        .as_ref()
}

fn run(jobs: Receiver<Job>) {
    WORKER.set(true);
    // `recv` parks the thread while no save is queued.
    for Job { update, block } in jobs {
        // A panic must not end the worker with the container still marked
        // pending: every later read and save of it would wait for ever.
        let hr = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| update.commit())).unwrap_or_else(|_| {
            tracing::error!("game save worker: a commit panicked; the save before it stays");
            NO_ACCESS
        });
        // Readers wake before the title is told, so a read it issues from the
        // completion callback never races the commit.
        done(&update.dir);
        xasync::XAsyncComplete(block as *mut AsyncBlock, hr, 0);
    }
}

fn begin(dir: &Path) {
    *pending().get_or_insert_with(HashMap::new).entry(dir.to_owned()).or_insert(0) += 1;
}

fn done(dir: &Path) {
    let mut guard = pending();
    if let Some(map) = guard.as_mut()
        && let Some(n) = map.get_mut(dir)
    {
        *n -= 1;
        if *n == 0 {
            map.remove(dir);
        }
    }
    drop(guard);
    SETTLED.notify_all();
}

/// Blocks until no submit is pending under `path` (a container folder or a
/// provider root). Call it before taking the saves lock: the worker needs it.
pub(super) fn settle(path: &Path) {
    let mut guard = pending();
    while guard
        .as_ref()
        .is_some_and(|map| map.keys().any(|dir| dir.starts_with(path)))
    {
        guard = SETTLED.wait(guard).unwrap_or_else(|e| e.into_inner());
    }
}

/// Waits at most `limit` for every submitted save to be on the disk; `false`
/// when one is not.
pub(super) fn settle_all(limit: Duration) -> bool {
    let (_guard, waited) = SETTLED.wait_timeout_while(pending(), limit, |map| busy(map)).unwrap_or_else(|e| e.into_inner());
    !waited.timed_out()
}

fn busy(map: &Option<HashMap<PathBuf, usize>>) -> bool {
    map.as_ref().is_some_and(|map| !map.is_empty())
}

/// The saves' part of the stop path ([`enginehook_contract::sink`]): waits
/// until every submitted save is on the disk, at most until `deadline`.
///
/// A stop can come on any thread and under any lock, so nothing here blocks:
/// [`PENDING`] is only tried, also the caller may hold it. A commit that needs
/// a lock the stopping thread holds ends at the deadline. On the worker itself
/// nobody is left to write: no wait.
pub(super) fn flush(deadline: Instant) -> Flushed {
    if WORKER.get() {
        return Flushed::Skipped;
    }
    loop {
        let waits = match PENDING.try_lock() {
            Ok(map) => busy(&map),
            Err(TryLockError::Poisoned(map)) => busy(&map.into_inner()),
            Err(TryLockError::WouldBlock) => true,
        };
        if !waits {
            return Flushed::Done;
        }
        if Instant::now() >= deadline {
            return Flushed::Failed;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;

type Slot = Mutex<Option<Update>>;

extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
    let data = unsafe { &*data };
    let slot = data.context.cast::<Slot>();
    match op {
        xasync::OP_BEGIN => {
            let update = unsafe { &*slot }.lock().unwrap_or_else(|e| e.into_inner()).take();
            let Some(update) = update else {
                return E_INVALIDARG;
            };
            let dir = update.dir.clone();
            begin(&dir);
            let queued = sender().is_some_and(|tx| {
                tx.send(Job {
                    update,
                    block: data.block as usize,
                })
                .is_ok()
            });
            if !queued {
                tracing::warn!("game save worker is not running, the submit is refused");
                done(&dir);
                return NO_ACCESS;
            }
        }
        xasync::OP_CLEANUP => drop(unsafe { Box::from_raw(slot) }),
        _ => {}
    }
    S_OK
}

/// Queues the update for the worker and returns without touching the disk.
/// The async block completes with the commit's result.
pub(super) fn submit(update: Update, block: *mut AsyncBlock) -> HRESULT {
    let context = Box::into_raw(Box::new(Mutex::new(Some(update))));
    let hr = xasync::XAsyncBegin(
        block,
        context.cast(),
        (&raw const SUBMIT).cast(),
        std::ptr::null(),
        Some(provider),
    );
    if hr < 0 {
        drop(unsafe { Box::from_raw(context) });
    }
    hr
}
