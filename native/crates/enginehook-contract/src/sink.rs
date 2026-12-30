//! The one place a stop is written: synchronously, to stderr and the run log,
//! flushed before the process ends.
//!
//! Ordinary lines go through `tracing` and the host's asynchronous writer. A
//! `STRICT STOP` cannot: the process aborts right after it, and a line still
//! in the writer's queue is lost (it used to reach one of stderr or the log
//! file, depending on which write won the race). The host registers its
//! synchronous writer here once ([`set_urgent`]); a stop and the panic hook
//! write through [`urgent`]. Without a registered writer (unit tests, tools)
//! the text goes to stderr.
//!
//! A backend that can say more about a host failure at the moment of the stop
//! (the D3D12 debug layer's messages) registers a detail source
//! ([`set_host_detail`]); [`urgent_stop`] appends its lines after the stop
//! line. Nothing here runs on a success path.
//!
//! The resource owner registers a memory report ([`set_memory_report`]): at a
//! stop it says which booked resource each address field of the stop line
//! falls in, and the crash handler asks it the same for the faulting address
//! and the registers.
//!
//! A store that keeps unwritten state behind a background writer (the title's
//! saves, the asset and shader caches) registers a flush ([`add_store_flush`]). The stop path
//! and the clean end of the process run them ([`flush_stores`]) under one
//! time budget: a stop aborts, so no destructor would write that state.

use std::sync::{Mutex, OnceLock, TryLockError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Writes `text` (one or more lines, newline-terminated) to every log
/// destination and returns only after it is flushed.
pub type Urgent = fn(&str);

/// Appends the backend's own detail about the failure to `out`, one line per
/// item, newline-terminated. Called once, at the stop.
pub type HostDetail = fn(&mut String);

static URGENT: OnceLock<Urgent> = OnceLock::new();
static DETAIL: OnceLock<HostDetail> = OnceLock::new();
static LOST_DEVICE: OnceLock<HostDetail> = OnceLock::new();

/// Appends the resource owner's report on `addresses` (each with the name
/// that found it: a stop field, a register) to `out`, one line per item,
/// newline-terminated. Must not block: a lock it needs is tried, never waited.
pub type MemoryReport = fn(addresses: &[(&str, u64)], out: &mut String);

static MEMORY: OnceLock<MemoryReport> = OnceLock::new();

/// Registers the memory report. The first registration wins.
pub fn set_memory_report(report: MemoryReport) {
    let _ = MEMORY.set(report);
}

/// Runs the registered memory report into `out`, each line prefixed with
/// `lead`; nothing without one. A panic inside the report is caught and named
/// (this runs on a stop or inside the crash handler).
#[cold]
pub fn memory_report(lead: &str, addresses: &[(&str, u64)], out: &mut String) {
    let Some(report) = MEMORY.get() else { return };
    let mut text = String::new();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| report(addresses, &mut text)));
    if caught.is_err() {
        text.push_str("memory report panicked\n");
    }
    for item in text.lines().filter(|l| !l.is_empty()) {
        out.push_str(lead);
        out.push_str(item);
        out.push('\n');
    }
}

/// The facts of the start line (`flavour`, `commit`, `gpu`, ..), in the order
/// they became known.
static START: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());

/// Records one fact of the start line: what a bug report needs about the
/// build and the machine's GPU. The host logs [`start_facts`] once; every
/// stop repeats it. Never a path, a user or a machine name. A name given
/// again replaces its value.
pub fn add_start_fact(name: &'static str, value: impl Into<String>) {
    let mut facts = START.lock().unwrap_or_else(|e| e.into_inner());
    let value = value.into();
    match facts.iter_mut().find(|(n, _)| *n == name) {
        Some(fact) => fact.1 = value,
        None => facts.push((name, value)),
    }
}

/// The recorded facts as `name=value name=value ..`; empty without one, and
/// when another thread holds them (a stop never waits for a lock).
pub fn start_facts() -> String {
    let facts = match START.try_lock() {
        Ok(facts) => facts,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return String::new(),
    };
    facts.iter().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join(" ")
}

/// One recorded fact.
pub fn start_fact(name: &str) -> Option<String> {
    let facts = START.lock().unwrap_or_else(|e| e.into_inner());
    facts.iter().find(|(n, _)| *n == name).map(|(_, value)| value.clone())
}

/// Registers the host's synchronous writer. The first registration wins.
pub fn set_urgent(writer: Urgent) {
    let _ = URGENT.set(writer);
}

/// What one registered store flush did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flushed {
    /// Everything the store held is on disk.
    Done,
    /// The caller is the store's own writer thread: waiting for it would
    /// never end, so nothing was asked.
    Skipped,
    /// The deadline passed, the flush refused or it panicked.
    Failed,
}

/// Makes a store's pending state durable and returns by `deadline`. It must
/// only hand the work to the store's writer and wait for it with a bound; it
/// may be called from any thread, the writer's included (then: `Skipped`).
pub type StoreFlush = Box<dyn Fn(Instant) -> Flushed + Send + Sync>;

/// The most stores one process registers.
pub const STORE_FLUSH_MOST: usize = 8;
/// The whole budget of the flushes at a stop.
pub const STOP_FLUSH_BUDGET: Duration = Duration::from_secs(2);
/// The whole budget of the flushes at the clean end of the title.
pub const END_FLUSH_BUDGET: Duration = Duration::from_secs(10);

/// The registered store flushes. Registration and the run take no lock: a
/// stop can come from any thread at any point.
pub struct StoreFlushes {
    slots: [OnceLock<(&'static str, StoreFlush)>; STORE_FLUSH_MOST],
    running: AtomicBool,
}

/// What [`flush_stores`] did, per store in registration order.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FlushReport {
    pub stores: Vec<(&'static str, Flushed)>,
    /// Another thread was still flushing when the budget ended.
    pub busy: bool,
}

impl std::fmt::Display for FlushReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.busy {
            return f.write_str("busy");
        }
        for (at, (name, did)) in self.stores.iter().enumerate() {
            let did = match did {
                Flushed::Done => "done",
                Flushed::Skipped => "skipped-on-writer",
                Flushed::Failed => "failed",
            };
            write!(f, "{}{name}={did}", if at == 0 { "" } else { " " })?;
        }
        Ok(())
    }
}

impl Default for StoreFlushes {
    fn default() -> Self {
        Self::new()
    }
}

impl StoreFlushes {
    pub const fn new() -> Self {
        Self { slots: [const { OnceLock::new() }; STORE_FLUSH_MOST], running: AtomicBool::new(false) }
    }

    /// Registers `flush` under `name`; `false` when the table is full.
    pub fn add(&self, name: &'static str, flush: StoreFlush) -> bool {
        let mut entry = (name, flush);
        for slot in &self.slots {
            match slot.set(entry) {
                Ok(()) => return true,
                Err(back) => entry = back,
            }
        }
        false
    }

    /// Runs every registered flush once, all within `budget`. A flush that
    /// would start after the budget is not called (`Failed`). Two threads
    /// stopping at once: the second waits for the first (within its own
    /// budget) before its own turn, so its abort cannot cut the first one's
    /// write short.
    #[cold]
    pub fn run(&self, budget: Duration) -> FlushReport {
        let deadline = Instant::now() + budget;
        let mut report = FlushReport::default();
        while self.running.swap(true, Ordering::AcqRel) {
            if Instant::now() >= deadline {
                report.busy = true;
                return report;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        for slot in &self.slots {
            let Some((name, flush)) = slot.get() else { break };
            let did = if Instant::now() >= deadline {
                Flushed::Failed
            } else {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| flush(deadline))).unwrap_or(Flushed::Failed)
            };
            report.stores.push((*name, did));
        }
        self.running.store(false, Ordering::Release);
        report
    }
}

static STORES: StoreFlushes = StoreFlushes::new();

/// Registers a store's flush for the stop path and the clean end of the
/// process. `false` when [`STORE_FLUSH_MOST`] stores are already registered.
pub fn add_store_flush(name: &'static str, flush: impl Fn(Instant) -> Flushed + Send + Sync + 'static) -> bool {
    STORES.add(name, Box::new(flush))
}

/// Runs the registered store flushes within `budget`
/// ([`StoreFlushes::run`]). Called before a stop's abort and at the end of
/// the title.
#[cold]
pub fn flush_stores(budget: Duration) -> FlushReport {
    STORES.run(budget)
}

/// Registers the backend's failure-detail source. The first registration wins.
pub fn set_host_detail(detail: HostDetail) {
    let _ = DETAIL.set(detail);
}

/// Registers the backend's report on a lost device, for a crash of the title's
/// own: it appends nothing while the device lives. The first registration wins.
pub fn set_lost_device_detail(detail: HostDetail) {
    let _ = LOST_DEVICE.set(detail);
}

/// What the backend says of a lost device; empty while it lives. The title
/// ends itself with a breakpoint when a fence reads as removed, which is a
/// crash and no stop of ours: the crash report asks here.
#[cold]
pub fn lost_device_detail() -> String {
    let mut out = String::new();
    if let Some(detail) = LOST_DEVICE.get() {
        detail(&mut out);
    }
    out
}

/// Writes `text` synchronously through the registered writer, or to stderr.
/// Either way without its personal data ([`crate::privacy`]).
#[cold]
pub fn urgent(text: &str) {
    match URGENT.get() {
        Some(writer) => writer(text),
        None => {
            use std::io::Write;
            let text = crate::privacy::scrub(text);
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(text.as_bytes());
            let _ = err.flush();
        }
    }
}

/// The category tag every stop line carries before its unchanged text
/// (`[stop] STRICT STOP seam=...`): `grep "STRICT STOP"` and
/// `grep "\\[stop\\]"` both find it (module [`crate::category`]).
pub const STOP_TAG: &str = "[stop] ";

/// Prefixes every line of `text` with `tag` (`"[stop] "`), for the stop and
/// crash text written through [`urgent`].
#[cold]
pub fn tagged(tag: &str, text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 16 + tag.len());
    for line in text.lines() {
        out.push_str(tag);
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Writes a stop line followed by the backend's detail lines, if any.
#[cold]
pub fn urgent_stop(line: &str) {
    urgent_stop_naming(line, &[]);
}

/// [`urgent_stop`] plus the memory report on the stop's address fields.
#[cold]
pub fn urgent_stop_naming(line: &str, addresses: &[(&str, u64)]) {
    let mut text = stop_line(line);
    stop_context(addresses, &mut text);
    urgent(&text);
}

/// The stop line and the start facts alone, before a report that may not
/// return ([`crate::refusal::stop_reporting`]).
#[cold]
pub fn urgent_stop_line(line: &str) {
    urgent(&stop_line(line));
}

/// What [`urgent_stop_naming`] writes after the stop line.
#[cold]
pub fn urgent_stop_context(addresses: &[(&str, u64)]) {
    let mut text = String::new();
    stop_context(addresses, &mut text);
    if !text.is_empty() {
        urgent(&text);
    }
}

fn stop_line(line: &str) -> String {
    let mut text = String::with_capacity(line.len() + 8);
    text.push_str(STOP_TAG);
    text.push_str(line);
    text.push('\n');
    let start = start_facts();
    if !start.is_empty() {
        text.push_str("[stop] STRICT STOP start ");
        text.push_str(&start);
        text.push('\n');
    }
    text
}

fn stop_context(addresses: &[(&str, u64)], text: &mut String) {
    if let Some(detail) = DETAIL.get() {
        let mut more = String::new();
        detail(&mut more);
        for item in more.lines().filter(|l| !l.is_empty()) {
            text.push_str("[stop] STRICT STOP detail ");
            text.push_str(item);
            text.push('\n');
        }
    }
    memory_report("[stop] STRICT STOP book ", addresses, text);
}

#[cfg(test)]
#[path = "sink_tests.rs"]
mod tests;
