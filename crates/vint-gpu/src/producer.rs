//! Optional bench-only trace from title command recording to host sends.
//! No handles or addresses leave this module. A fresh random hash key is
//! chosen per process. All writes use a bounded channel with a drop count.
pub(crate) mod heap;
pub(crate) mod record;
use crate::object::This;
use std::cell::Cell;
use std::hash::{BuildHasher, RandomState};
use std::io::{BufWriter, Write};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::System::{
    Threading::{GetCurrentThread, GetCurrentThreadId},
    WindowsProgramming::QueryThreadCycleTime,
};

static DROPS: AtomicU64 = AtomicU64::new(0);
static SERIAL: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static CALL: Cell<u64> = const { Cell::new(0) };
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static JOIN: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
    static IN_STATE: Cell<u64> = const { Cell::new(0) };
}

struct Row {
    at: u64,
    tid: u32,
    kind: &'static str,
    key: u64,
    value: u64,
    detail: u64,
}
struct Capture {
    tx: mpsc::SyncSender<Row>,
    key: RandomState,
}
impl Capture {
    fn tag(&self, key: usize) -> u64 {
        self.key.hash_one(key)
    }
    fn emit(&self, kind: &'static str, key: u64, value: u64, detail: u64) {
        self.emit_at(now(), kind, key, value, detail);
    }
    fn emit_at(&self, at: u64, kind: &'static str, key: u64, value: u64, detail: u64) {
        let row = Row {
            at,
            // SAFETY: no arguments.
            tid: unsafe { GetCurrentThreadId() },
            kind,
            key,
            value,
            detail,
        };
        if self.tx.try_send(row).is_err() && DROPS.fetch_add(1, Relaxed) == 0 {
            tracing::warn!("producer trace dropped records");
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

fn cycles() -> u64 {
    let mut n = 0;
    // SAFETY: current-thread pseudo handle and a writable u64.
    if unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut n) } != 0 {
        n
    } else {
        0
    }
}

fn write(file: std::fs::File, rx: mpsc::Receiver<Row>) -> std::io::Result<()> {
    let mut out = BufWriter::with_capacity(256 * 1024, file);
    writeln!(out, "vint-producer-v1")?;
    let mut last = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Row {
                at,
                tid,
                kind,
                key,
                value,
                detail,
            }) => {
                writeln!(out, "{at}\t{tid}\t{kind}\t{key}\t{value}\t{detail}")?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return out.flush(),
        }
        if last.elapsed() >= Duration::from_millis(250) {
            writeln!(out, "{}\t0\tH\t{}\t0\t0", now(), DROPS.load(Relaxed))?;
            out.flush()?;
            last = Instant::now();
        }
    }
}

fn start() -> std::io::Result<Capture> {
    let path = format!("producer-{}.tsv", std::process::id());
    let file = std::fs::File::create_new(&path)?;
    let (tx, rx) = mpsc::sync_channel(65536);
    std::thread::Builder::new()
        .name("vint-producer-log".into())
        .spawn(move || {
            if let Err(e) = write(file, rx) {
                tracing::warn!(%e, "producer trace write failed");
            }
        })?;
    record::init();
    tracing::info!(%path, "producer trace enabled");
    Ok(Capture {
        tx,
        key: RandomState::new(),
    })
}

fn capture() -> Option<&'static Capture> {
    static TRACE: OnceLock<Option<Capture>> = OnceLock::new();
    TRACE
        .get_or_init(|| {
            if !crate::cardzones::profiling()
                || !std::env::var_os("VINT_PRODUCER_PROFILE").is_some_and(|s| s == "1")
            {
                return None;
            }
            start()
                .map_err(|e| tracing::warn!(%e, "producer trace unavailable"))
                .ok()
        })
        .as_ref()
}

/// Cumulative elapsed TSC ticks inside list state callbacks on this thread.
/// No per-callback trace traffic. The reader takes differences at R and C.
#[inline]
pub(crate) fn in_state(ticks: u64) {
    IN_STATE.set(IN_STATE.get().wrapping_add(ticks));
}

fn state_ticks() -> u64 {
    IN_STATE.get()
}

fn list_stamp() -> (u64, u64) {
    // SAFETY: query this thread only. Reserve zero for unavailable data in
    // older traces. The processor number is local to its processor group.
    let saved = unsafe { GetLastError() };
    let counter = cycles();
    // SAFETY: no arguments, no external state changed.
    let cpu = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcessorNumber() };
    // SAFETY: restore the caller's thread-local error.
    unsafe { SetLastError(saved) };
    (counter, u64::from(cpu) + 1)
}

pub(crate) fn list(this: This, close: bool) {
    if let Some(c) = capture() {
        ACTIVE.set(true);
        let (counter, processor) = list_stamp();
        let at = now();
        let tag = c.tag(this as usize);
        if crate::prof::on() {
            let ticks = crate::prof::tsc();
            record::list(c, tag, at, close, || {
                crate::list::host_list(this).map_or(256, crate::cardzones::recorded_phase)
            });
            c.emit_at(at, "D", tag, ticks, state_ticks());
        }
        c.emit_at(at, if close { "C" } else { "R" }, tag, counter, processor);
    }
}

/// Trace the existing main-thread graph join. Record the call site as a
/// per-run tag and the two pools' observed counts, never their addresses.
/// The wake policy is independent of this trace. In particular, the queued
/// snapshot comes from before asking the sleeping workers to wake.
pub fn joining(
    site: usize,
    world: bool,
    unfinished: u32,
    nodes: u32,
    pools: [Option<(u32, u32, u32)>; 2],
) {
    let Some(c) = capture() else { return };
    let key = c.tag(site);
    let state = u64::from(pack_pool(pools[0]))
        | (u64::from(pack_pool(pools[1])) << 32)
        | (u64::from(world) << 63);
    let tasks = u64::from(unfinished) | (u64::from(nodes) << 32);
    c.emit("J", key, state, tasks);
    JOIN.set(Some((key, cycles())));
}

// Seven bits each for the worker counts and sixteen for queued jobs.
// No valid pool has zero workers. Missing remains distinct from empty.
fn pack_pool(pool: Option<(u32, u32, u32)>) -> u32 {
    pool.map_or(0, |(workers, busy, queued)| {
        workers.min(127) | (busy.min(127) << 7) | (queued.min(65535) << 14)
    })
}

/// Only the matching thread has a live join. Capture the cost separately
/// from wait time. Thread cycles are not a calibrated wall clock.
pub fn joined() {
    if let Some((key, start)) = JOIN.take()
        && let Some(c) = capture()
    {
        let delta = if start != 0 {
            cycles().saturating_sub(start)
        } else {
            0
        };
        c.emit("j", key, delta, 0);
    }
}

/// Export a completed card-clock observation outside the clock lock.
/// Reconstruct the end timestamp from the same elapsed time as the counter.
pub(crate) fn idle(queue: usize, since: Instant, us: u64, working: u64) {
    if us != 0
        && let Some(c) = capture()
    {
        let end = now().saturating_sub((since.elapsed().as_micros() as u64).saturating_sub(us));
        c.emit_at(end, "I", queue as u64, working, us);
    }
}

pub(crate) struct Execute {
    capture: &'static Capture,
    serial: u64,
    previous: u64,
}

pub(crate) fn execute(lists: &[This]) -> Option<Execute> {
    let c = capture()?;
    ACTIVE.set(true);
    let serial = SERIAL.fetch_add(1, Relaxed);
    let previous = CALL.replace(serial);
    c.emit("Q", serial, lists.len() as u64, cycles());
    for (i, &list) in lists.iter().enumerate() {
        c.emit("M", serial, c.tag(list as usize), i as u64);
    }
    Some(Execute {
        capture: c,
        serial,
        previous,
    })
}

impl Drop for Execute {
    fn drop(&mut self) {
        self.capture.emit("X", self.serial, 0, cycles());
        CALL.set(self.previous);
    }
}

pub(crate) fn send(queue: usize, sid: u64) {
    if let Some(c) = capture() {
        c.emit("B", CALL.get(), sid, queue as u64);
    }
}

pub(crate) fn release(by: usize, n: usize, forced: bool) {
    if let Some(c) = capture() {
        c.emit(
            "L",
            CALL.get(),
            n as u64,
            (by as u64) * 2 + u64::from(forced),
        );
    }
}

pub(crate) fn fence(signal: bool, key: usize, value: u64) {
    if let Some(c) = capture() {
        c.emit(
            if signal { "S" } else { "F" },
            c.tag(key),
            value,
            CALL.get(),
        );
    }
}

pub(crate) fn slept(ms: u32, elapsed: Duration) {
    if ACTIVE.get()
        && elapsed >= Duration::from_micros(20)
        && let Some(c) = capture()
    {
        c.emit("P", 0, u64::from(ms), elapsed.as_micros() as u64);
    }
}

/// Only on title threads that have recorded or submitted commands. Preserve
/// the original timeout, spin policy, alertability and return value.
pub fn wait(key: usize, timeout: u32) -> Option<Wait> {
    if timeout == 0 || (!ACTIVE.get() && JOIN.get().is_none()) {
        return None;
    }
    let capture = capture()?;
    Some(Wait {
        capture,
        key,
        timeout,
        started: Instant::now(),
    })
}

pub struct Wait {
    capture: &'static Capture,
    key: usize,
    timeout: u32,
    started: Instant,
}
impl Drop for Wait {
    fn drop(&mut self) {
        // SAFETY: preserve a failed wait's thread-local error across logging.
        let saved = unsafe { GetLastError() };
        let us = self.started.elapsed().as_micros() as u64;
        if us >= 20 {
            self.capture
                .emit("W", self.capture.tag(self.key), u64::from(self.timeout), us);
        }
        // SAFETY: the error belongs to this same thread.
        unsafe { SetLastError(saved) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn producer_recording_ticks_are_non_destructive_and_thread_local() {
        let before = state_ticks();
        in_state(23);
        std::thread::spawn(|| {
            assert_eq!(state_ticks(), 0);
            in_state(17);
            assert_eq!(state_ticks(), 17);
        })
        .join()
        .unwrap();
        let reset = state_ticks();
        assert_eq!(reset - before, 23);
        in_state(530);
        in_state(42);
        assert_eq!(state_ticks() - reset, 572);
    }

    #[test]
    fn producer_list_stamp_preserves_error_and_distinguishes_missing_fields() {
        // SAFETY: the value belongs only to this test thread.
        unsafe { SetLastError(123) };
        let first = list_stamp();
        let second = list_stamp();
        // SAFETY: reads our own last-error slot.
        assert_eq!(unsafe { GetLastError() }, 123);
        assert!(first.0 > 0 && second.0 >= first.0);
        assert!(first.1 > 0 && second.1 > 0);
    }

    #[test]
    fn producer_pool_fields_keep_missing_busy_and_queue_distinct() {
        assert_eq!(pack_pool(None), 0);
        assert_eq!(pack_pool(Some((8, 0, 0))), 8);
        let packed = pack_pool(Some((64, 63, 32768)));
        assert_eq!(packed & 127, 64);
        assert_eq!((packed >> 7) & 127, 63);
        assert_eq!(packed >> 14, 32768);
        assert!(pack_pool(Some((u32::MAX, u32::MAX, u32::MAX))) < 1 << 30);
    }

    #[test]
    fn producer_ticket_restored_and_ids_hashed_with_the_same_key() {
        let (tx, rx) = mpsc::sync_channel(4);
        let c = Box::leak(Box::new(Capture {
            tx,
            key: RandomState::new(),
        }));
        CALL.set(45);
        let guard = Execute {
            capture: c,
            serial: 45,
            previous: 28,
        };
        c.emit("M", 45, c.tag(1), 0);
        drop(guard);
        assert_eq!(CALL.replace(0), 28);
        assert_eq!(rx.recv().unwrap().value, c.tag(1));
        let exit = rx.recv().unwrap();
        assert_eq!((exit.kind, exit.key), ("X", 45));
    }

    #[test]
    fn producer_ignores_polls_and_unrelated_threads() {
        ACTIVE.set(false);
        assert!(wait(12, u32::MAX).is_none());
        ACTIVE.set(true);
        assert!(wait(12, 0).is_none());
        ACTIVE.set(false);
    }
}
