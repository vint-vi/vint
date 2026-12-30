use std::collections::HashMap;
use std::ffi::{CStr, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::{Duration, Instant};

use super::{AsyncBlock, HRESULT, Provider, Queue, lock, queue};

static ON: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("ENGINEHOOK_ASYNC_LOG").is_some_and(|v| v == "1"));
static LATE_MS: LazyLock<u64> = LazyLock::new(|| {
    std::env::var("ENGINEHOOK_ASYNC_LOG_MS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(5000)
});
static NEXT: AtomicU64 = AtomicU64::new(1);

struct Watched {
    pub(super) what: String,
    pub(super) queue: String,
    pub(super) begun: Instant,
    pub(super) completed: Option<Instant>,
    pub(super) late: bool,
}

static WATCHED: LazyLock<Mutex<HashMap<u64, Watched>>> = LazyLock::new(Default::default);
static ROUTINES: LazyLock<Mutex<HashMap<usize, u64>>> = LazyLock::new(Default::default);

fn title(address: usize) -> String {
    match crate::runtime::main_image() {
        Some(base) if address >= base => format!("{address:#x} (title+{:#x})", address - base),
        _ => format!("{address:#x}"),
    }
}

fn describe(handle: *const Queue) -> String {
    let whose = if handle.is_null() { "process" } else { "own" };
    match queue(handle) {
        Some(q) => format!(
            "{whose} queue {:#x}, work {:?} {:#x}, completion {:?} {:#x}",
            Arc::as_ptr(&q) as usize,
            q.ports[0].mode,
            Arc::as_ptr(&q.ports[0]) as usize,
            q.ports[1].mode,
            Arc::as_ptr(&q.ports[1]) as usize,
        ),
        None => format!("{whose} queue none"),
    }
}

pub(super) fn begun(
    block: *mut AsyncBlock,
    identity: *const c_void,
    name: *const u8,
    provider: Provider,
) -> u64 {
    if !*ON {
        return 0;
    }
    static WATCHER: Once = Once::new();
    WATCHER.call_once(|| {
        std::thread::spawn(watch);
    });
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut what = format!(
        "block {:#x} identity {} provider {}",
        block as usize,
        title(identity as usize),
        title(provider as usize)
    );
    if !name.is_null() {
        let name = unsafe { CStr::from_ptr(name.cast()) };
        what += &format!(" {}", name.to_string_lossy());
    }
    let queue = describe(unsafe { (*block).queue });
    tracing::info!("async {id} begins: {what} on {queue}");
    lock(&WATCHED).insert(
        id,
        Watched {
            what,
            queue,
            begun: Instant::now(),
            completed: None,
            late: false,
        },
    );
    id
}

pub(super) fn completed(
    id: u64,
    block: *mut AsyncBlock,
    handle: *const Queue,
    result: HRESULT,
    routine: bool,
) {
    if id == 0 {
        return;
    }
    let mut watched = lock(&WATCHED);
    let Some(w) = watched.get_mut(&id) else {
        return;
    };
    let ms = w.begun.elapsed().as_millis();
    if routine {
        w.completed = Some(Instant::now());
        w.late = false;
        lock(&ROUTINES).insert(block as usize, id);
        tracing::info!(
            "async {id} completes {:#010x} after {ms} ms, routine to {}",
            result as u32,
            describe(handle)
        );
    } else {
        watched.remove(&id);
        tracing::info!("async {id} completes {:#010x} after {ms} ms, no routine", result as u32);
    }
}

pub(super) fn routine_runs(block: *mut AsyncBlock) -> u64 {
    if !*ON {
        return 0;
    }
    lock(&ROUTINES).remove(&(block as usize)).unwrap_or(0)
}

pub(super) fn routine_ran(id: u64) {
    if id == 0 {
        return;
    }
    let Some(w) = lock(&WATCHED).remove(&id) else {
        return;
    };
    let waited = w.completed.map_or(0, |c| c.elapsed().as_millis());
    tracing::info!(
        "async {id} routine done {waited} ms after completing, {} ms after begin",
        w.begun.elapsed().as_millis()
    );
}

fn watch() {
    let late = Duration::from_millis(*LATE_MS);
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let mut watched = lock(&WATCHED);
        let waiting = watched.values().filter(|w| w.completed.is_some()).count();
        let pending = watched.len() - waiting;
        for (id, w) in watched.iter_mut().filter(|(_, w)| !w.late) {
            let since = w.completed.unwrap_or(w.begun).elapsed();
            if since < late {
                continue;
            }
            w.late = true;
            let state = if w.completed.is_some() { "routine not run" } else { "still pending" };
            tracing::warn!(
                "async {id} {state} after {} ms: {} on {} ({pending} pending, {waiting} routines waiting)",
                since.as_millis(),
                w.what,
                w.queue
            );
        }
    }
}
