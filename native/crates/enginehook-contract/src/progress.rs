//! Progress signals for the stall watchdog ([`crate::watchdog`]), and the
//! waits a stalled thread may be blocked in.
//!
//! A signal is one relaxed `fetch_add` on a process counter, at a point that
//! is real progress and rare on the frame path: a present (once a frame),
//! a book create, a PSO create, a shader translation, a title file read, a
//! load step that landed (a DirectStorage read or status, a texture-stream
//! block or finalise), the draws a command list recorded (added once per list
//! close, not per draw), a step of the conversion before play (a piece, an
//! index read, a stored chunk: [`Signal::Convert`]), a confirm press the input host saw (Enter, Space,
//! pad A or Start; an edge, not a held key: [`Signal::Input`]).
//! Long work in flight (a driver PSO compile, a translation) holds a
//! [`Busy`] guard: the watchdog never fires while one is held.
//!
//! A blocking wait of ours holds a [`Waiting`] guard: a slot in a fixed
//! table naming the thread, what it waits for, the value and how to read the
//! completed value. Taking and dropping it is a few relaxed stores on a path
//! that is about to sleep anyway. The table is read only by the stall report.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};

use crate::awake::Awake;

/// One kind of progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Signal {
    Present,
    Draws,
    Create,
    Pso,
    Shader,
    FileRead,
    Load,
    /// A step of the conversion before play that ended. Never noted in play.
    Convert,
    /// A confirm input went down (the input host, once per edge). Not
    /// work: it arms the boot stall ([`Watch::check`]).
    Input,
}

/// Number of signals.
pub const SIGNAL_COUNT: usize = 9;

/// Every signal, in report order, with its report name.
pub const SIGNALS: [(Signal, &str); SIGNAL_COUNT] = [
    (Signal::Present, "presents"),
    (Signal::Draws, "draws"),
    (Signal::Create, "creates"),
    (Signal::Pso, "psos"),
    (Signal::Shader, "shaders"),
    (Signal::FileRead, "file-reads"),
    (Signal::Load, "loads"),
    (Signal::Convert, "conversions"),
    (Signal::Input, "inputs"),
];

/// The signals that are work (not presents, draws or inputs).
const WORK: [Signal; 6] = [Signal::Create, Signal::Pso, Signal::Shader, Signal::FileRead, Signal::Load, Signal::Convert];

static COUNTS: [AtomicU64; SIGNAL_COUNT] = [const { AtomicU64::new(0) }; SIGNAL_COUNT];
static BUSY: AtomicU64 = AtomicU64::new(0);

/// Counts one event of `signal`.
#[inline]
pub fn note(signal: Signal) {
    COUNTS[signal as usize].fetch_add(1, Relaxed);
}

/// Counts `n` events of `signal` (the draws of one list).
#[inline]
pub fn add(signal: Signal, n: u64) {
    if n != 0 {
        COUNTS[signal as usize].fetch_add(n, Relaxed);
    }
}

/// Long work in flight (a PSO compile, a translation): while any guard is
/// held the process is working, whatever the counters say.
pub struct Busy(());

impl Busy {
    #[inline]
    pub fn enter() -> Self {
        BUSY.fetch_add(1, Relaxed);
        Busy(())
    }
}

impl Drop for Busy {
    #[inline]
    fn drop(&mut self) {
        BUSY.fetch_sub(1, Relaxed);
    }
}

/// The longest a device open may run before the watchdog stops it by name
/// (`device-open-stalled`). The driver walks its on-disk shader cache while
/// the device is made; on a loaded machine that takes tens of seconds.
pub const DEVICE_OPEN_LIMIT_MS: u64 = 180_000;

/// [`now_ms`] + 1 when the device open began, 0 when none is running.
static OPEN_SINCE: AtomicU64 = AtomicU64::new(0);

/// A device open in flight: it is [`Busy`] (the open is progressing, the
/// driver is reading its cache) and bounded by [`DEVICE_OPEN_LIMIT_MS`].
pub struct DeviceOpening {
    _busy: Busy,
}

impl DeviceOpening {
    pub fn enter() -> Self {
        OPEN_SINCE.store(now_ms() + 1, Relaxed);
        DeviceOpening { _busy: Busy::enter() }
    }
}

impl Drop for DeviceOpening {
    fn drop(&mut self) {
        OPEN_SINCE.store(0, Relaxed);
    }
}

/// The name every CPU wait for a DirectStorage load lists itself under
/// ([`waiting`]).
pub const STORAGE_WAIT: &str = "storage-proof";

/// The longest a storage wait may stand still (`storage-wait-stalled`). While
/// one is listed, `present-stalled` and `load-stalled` wait as long: a frame
/// held by a disk that wakes up is not a hang. Awake time ([`now_ms`]) without one load completing. A disk
/// that starts its motor answers in about 5 to 10 s and the slowest
/// enclosures in about 30, so 120 s leaves a factor of four; a sleep of the PC
/// does not count; and a slow drive with a long queue restarts it with every
/// batch it completes. These are typical drive times, not measured here.
pub const STORAGE_WAIT_LIMIT_MS: u64 = 120_000;

/// The oldest storage wait in progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageWait {
    /// [`now_ms`] when it began.
    pub since_ms: u64,
    /// What the storage fence has completed.
    pub completed: u64,
}

/// The longest one read, write or flush of the preparation may stand still
/// (`disk-work-stalled`). A hard disk behind a long queue, an SSD whose fast
/// cache is full or a scan by an antivirus holds a single call well past the
/// ordinary limit; the call still ends. Awake time ([`now_ms`]) with no such
/// call and no other work ending. A typical value, not measured here.
pub const DISK_WORK_LIMIT_MS: u64 = 600_000;

/// The longest the preparation before play may show no progress
/// (`preparation-stalled`): it works through hundreds of gigabytes on any
/// disk and CPU, and a needless stop costs the user more than a late one.
pub const PREPARATION_LIMIT_MS: u64 = 600_000;

/// [`DiskWork`] guards held.
static DISK_WORK: AtomicU64 = AtomicU64::new(0);
/// [`now_ms`] when disk work last began from none or last ended.
static DISK_MOVED: AtomicU64 = AtomicU64::new(0);

/// One blocking disk call in flight on a cache or archive file. While one is
/// held, a process where nothing else moves waits for the disk, bounded by
/// [`DISK_WORK_LIMIT_MS`]. Its end is work done ([`Signal::Convert`]).
pub struct DiskWork(());

impl DiskWork {
    #[inline]
    pub fn enter() -> Self {
        if DISK_WORK.load(Relaxed) == 0 {
            DISK_MOVED.store(now_ms(), Relaxed);
        }
        DISK_WORK.fetch_add(1, Relaxed);
        DiskWork(())
    }
}

impl Drop for DiskWork {
    #[inline]
    fn drop(&mut self) {
        // Before the count goes: the time without work starts from here.
        note(Signal::Convert);
        DISK_MOVED.store(now_ms(), Relaxed);
        DISK_WORK.fetch_sub(1, Relaxed);
    }
}

fn disk_work() -> Option<u64> {
    (DISK_WORK.load(Relaxed) != 0).then(|| DISK_MOVED.load(Relaxed))
}

/// The counters at one instant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub counts: [u64; SIGNAL_COUNT],
    /// [`Busy`] guards held.
    pub busy: u64,
    /// [`now_ms`] + 1 when a device open began, 0 when none runs.
    pub open_since: u64,
    pub storage: Option<StorageWait>,
    /// Disk work in flight ([`DiskWork`]): when it last moved.
    pub disk_since: Option<u64>,
    /// The preparation before play runs ([`crate::boot_step`]).
    pub preparing: bool,
}

impl Progress {
    pub fn get(&self, signal: Signal) -> u64 {
        self.counts[signal as usize]
    }

    /// Whether any work signal (not presents, draws or inputs) moved from `before`.
    pub fn worked_since(&self, before: &Progress) -> bool {
        WORK.iter().any(|s| self.get(*s) != before.get(*s))
    }
}

impl std::fmt::Display for Progress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (signal, name) in SIGNALS {
            write!(f, "{name}={} ", self.get(signal))?;
        }
        write!(f, "busy={} disk-work={}", self.busy, u8::from(self.disk_since.is_some()))
    }
}

pub fn snapshot() -> Progress {
    Progress { counts: std::array::from_fn(|i| COUNTS[i].load(Relaxed)), busy: BUSY.load(Relaxed), open_since: OPEN_SINCE.load(Relaxed), storage: storage_wait(), disk_since: disk_work(), preparing: crate::boot_step::active() }
}

/// Reads the completed value of a waited object (a fence), given the object
/// word the wait recorded. Called only by the watchdog thread (its sample of
/// a storage wait, the stall report), while the waiting thread is still
/// blocked on that object (so it is alive).
pub type Completed = fn(usize) -> u64;

/// Slots in the wait table. A wait that finds no free slot is simply not
/// listed (the report says how many were missed).
const WAIT_SLOTS: usize = 32;

/// [`WaitSlot::thread`] while the slot's fields are being written: the
/// report skips it, so it never pairs one wait's object with another's probe.
const FILLING: u64 = u64::MAX;

#[derive(Default)]
struct WaitSlot {
    /// OS thread id holding the slot; 0 = free, [`FILLING`] = being taken.
    thread: AtomicU64,
    /// The `&'static str` name, packed (pointer | length << 47).
    what: AtomicU64,
    target: AtomicU64,
    object: AtomicUsize,
    probe: AtomicUsize,
    since_ms: AtomicU64,
}

static WAITS: [WaitSlot; WAIT_SLOTS] = [const {
    WaitSlot {
        thread: AtomicU64::new(0),
        what: AtomicU64::new(0),
        target: AtomicU64::new(0),
        object: AtomicUsize::new(0),
        probe: AtomicUsize::new(0),
        since_ms: AtomicU64::new(0),
    }
}; WAIT_SLOTS];
static MISSED: AtomicU64 = AtomicU64::new(0);
static EPOCH: std::sync::OnceLock<Awake> = std::sync::OnceLock::new();

/// Milliseconds the PC was awake since the first call in this process (the
/// watchdog's clock: a night asleep is not a stall, see [`crate::awake`]).
pub fn now_ms() -> u64 {
    EPOCH.get_or_init(Awake::now).elapsed().as_millis() as u64
}

const PTR_BITS: u32 = 47;

fn pack_name(name: &'static str) -> u64 {
    let (ptr, len) = (name.as_ptr() as u64, name.len() as u64);
    if ptr >> PTR_BITS != 0 || len >> 16 != 0 { 0 } else { len << PTR_BITS | ptr }
}

fn unpack_name(word: u64) -> &'static str {
    let ptr = word & ((1 << PTR_BITS) - 1);
    if ptr == 0 {
        return "?";
    }
    let len = (word >> PTR_BITS) & 0xffff;
    // SAFETY: the word is stored whole, only by `pack_name`, from a
    // `&'static str`: live, valid UTF-8 for the process's life.
    unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(ptr as usize as *const u8, len as usize)) }
}

#[cfg(windows)]
fn thread_id() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    // SAFETY: no arguments, no failure.
    u64::from(unsafe { GetCurrentThreadId() })
}

#[cfg(not(windows))]
fn thread_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    thread_local!(static ID: u64 = NEXT.fetch_add(1, Relaxed));
    ID.with(|id| *id)
}

/// A blocking wait in progress (see the module text). Dropped when the wait
/// returns.
pub struct Waiting(Option<&'static WaitSlot>);

/// Lists the calling thread as waiting for `what` to reach `target` on
/// `object` (`probe` reads the object's completed value, or `None`).
#[inline]
pub fn waiting(what: &'static str, target: u64, object: usize, probe: Option<Completed>) -> Waiting {
    let me = thread_id();
    for slot in &WAITS {
        if slot.thread.compare_exchange(0, FILLING, Relaxed, Relaxed).is_ok() {
            slot.what.store(pack_name(what), Relaxed);
            slot.target.store(target, Relaxed);
            slot.object.store(object, Relaxed);
            slot.probe.store(probe.map_or(0, |p| p as usize), Relaxed);
            slot.since_ms.store(now_ms(), Relaxed);
            // Publishes the fields: a report that reads `me` reads them.
            slot.thread.store(me, Release);
            return Waiting(Some(slot));
        }
    }
    MISSED.fetch_add(1, Relaxed);
    Waiting(None)
}

/// The oldest listed wait named [`STORAGE_WAIT`]. Runs about once a second,
/// on the watchdog thread.
fn storage_wait() -> Option<StorageWait> {
    WAITS
        .iter()
        .filter_map(|slot| {
            let thread = slot.thread.load(Acquire);
            if thread == 0 || thread == FILLING || unpack_name(slot.what.load(Relaxed)) != STORAGE_WAIT {
                return None;
            }
            let since_ms = slot.since_ms.load(Relaxed);
            Some(StorageWait { since_ms, completed: slot.completed(thread).unwrap_or(0) })
        })
        .min_by_key(|wait| wait.since_ms)
}

impl WaitSlot {
    /// The completed value of the wait `thread` lists here, if it named a
    /// probe and is still the same wait.
    fn completed(&self, thread: u64) -> Option<u64> {
        let object = self.object.load(Relaxed);
        let probe = self.probe.load(Relaxed);
        // Still the same wait: the object and the probe belong together.
        if probe == 0 || self.thread.load(Acquire) != thread {
            return None;
        }
        // SAFETY: stored only from a `Completed` fn pointer.
        let probe: Completed = unsafe { std::mem::transmute::<usize, Completed>(probe) };
        Some(probe(object))
    }
}

impl Drop for Waiting {
    #[inline]
    fn drop(&mut self) {
        if let Some(slot) = self.0 {
            slot.thread.store(0, Relaxed);
        }
    }
}

/// One line per wait in progress, for the stall report. Lines are
/// newline-terminated, each prefixed with `lead`.
#[cold]
pub fn render_waits(lead: &str, out: &mut String) {
    use std::fmt::Write;
    let now = now_ms();
    let mut any = false;
    for slot in &WAITS {
        let thread = slot.thread.load(Acquire);
        if thread == 0 || thread == FILLING {
            continue;
        }
        any = true;
        let what = unpack_name(slot.what.load(Relaxed));
        let target = slot.target.load(Relaxed);
        let object = slot.object.load(Relaxed);
        let since = now.saturating_sub(slot.since_ms.load(Relaxed));
        let _ = write!(out, "{lead}thread {thread} waits for {what} value={target} object={object:#x} for {since} ms");
        if let Some(completed) = slot.completed(thread) {
            let _ = write!(out, " completed={completed} behind={}", target.saturating_sub(completed));
        }
        out.push('\n');
    }
    if !any {
        let _ = writeln!(out, "{lead}no thread is in a wait of ours");
    }
    let missed = MISSED.load(Relaxed);
    if missed != 0 {
        let _ = writeln!(out, "{lead}({missed} wait(s) found the table full and are not listed)");
    }
}

/// Why the watchdog stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stall {
    /// Frames are presented, no frame ever drew like a menu, and an input
    /// arrived that no work followed for the limit: the boot sits at a
    /// black or fixed screen. Without input it is not a stall: a title on
    /// its start screen waits for a key (the automated harness presses one
    /// periodically, so an automated boot hang still stops).
    BootStalled,
    /// No present and no work.
    PresentStalled,
    /// After a real screen: frames are presented, no load step moves, and
    /// work is still pending (a DirectStorage request or status, a texture
    /// upload): something the title waits for never lands.
    LoadStalled,
    /// No work moves, and a thread waits for a disk load while no load
    /// completed for [`STORAGE_WAIT_LIMIT_MS`]: the load never lands.
    StorageStalled,
    /// No work moves, and one disk call of the preparation has not returned
    /// for [`DISK_WORK_LIMIT_MS`].
    DiskWorkStalled,
    /// The preparation before play made no progress for
    /// [`PREPARATION_LIMIT_MS`].
    PreparationStalled,
    /// A device open ran longer than [`DEVICE_OPEN_LIMIT_MS`].
    DeviceOpenStalled,
}

impl Stall {
    pub const fn refusal(self) -> &'static str {
        match self {
            Stall::BootStalled => "boot-stalled",
            Stall::PresentStalled => "present-stalled",
            Stall::LoadStalled => "load-stalled",
            Stall::StorageStalled => "storage-wait-stalled",
            Stall::DiskWorkStalled => "disk-work-stalled",
            Stall::PreparationStalled => "preparation-stalled",
            Stall::DeviceOpenStalled => "device-open-stalled",
        }
    }

    /// How long this stall waited, given the ordinary limit.
    pub const fn limit_ms(self, ordinary: u64) -> u64 {
        match self {
            Stall::BootStalled | Stall::PresentStalled | Stall::LoadStalled => ordinary,
            Stall::StorageStalled => STORAGE_WAIT_LIMIT_MS,
            Stall::DiskWorkStalled => DISK_WORK_LIMIT_MS,
            Stall::PreparationStalled => PREPARATION_LIMIT_MS,
            Stall::DeviceOpenStalled => DEVICE_OPEN_LIMIT_MS,
        }
    }
}

/// The watchdog's decision, pure: fed a [`Progress`] about once a second.
#[derive(Clone, Debug)]
pub struct Watch {
    /// No progress for this long is a stall.
    pub limit_ms: u64,
    /// A one-second sample averaging at least this many draws per presented
    /// frame means the title reached a real screen (a menu or a scene).
    pub menu_draws: u64,
    last: Progress,
    last_work_ms: u64,
    last_present_ms: u64,
    /// The most draws per frame any sample averaged.
    pub best_draws: u64,
    /// Draws per frame in the latest sample with presents.
    pub recent_draws: u64,
    pub booted: bool,
    /// Per signal ([`SIGNALS`] order): when its count last moved.
    pub moved_ms: [u64; SIGNAL_COUNT],
    /// Pending work when the last load stall check ran (0 = none or unchecked).
    pub pending: u64,
    /// When the first input after the last work arrived (None: no input
    /// since the last work). An input in a sample with work is answered.
    pub unanswered_input_ms: Option<u64>,
    /// When a storage wait last began or its fence last moved.
    storage_moved_ms: u64,
}

impl Watch {
    pub fn new(limit_ms: u64, menu_draws: u64, now_ms: u64, first: Progress) -> Self {
        Self {
            limit_ms,
            menu_draws,
            last: first,
            last_work_ms: now_ms,
            last_present_ms: now_ms,
            best_draws: 0,
            recent_draws: 0,
            booted: false,
            moved_ms: [now_ms; SIGNAL_COUNT],
            pending: 0,
            unanswered_input_ms: None,
            storage_moved_ms: now_ms,
        }
    }

    /// Milliseconds since the last work signal / the last present.
    pub fn idle(&self, now_ms: u64) -> (u64, u64) {
        (now_ms.saturating_sub(self.last_work_ms), now_ms.saturating_sub(self.last_present_ms))
    }

    /// One sample with no pending-work source ([`Watch::check`]).
    pub fn step(&mut self, now_ms: u64, now: Progress) -> Option<Stall> {
        self.check(now_ms, now, || 0)
    }

    /// One sample. Answers the stall, if this sample makes one. `pending`
    /// counts the work in flight; it is asked only once the work signals
    /// were idle for the limit while frames are presented after boot.
    pub fn check(&mut self, now_ms: u64, now: Progress, pending: impl FnOnce() -> u64) -> Option<Stall> {
        for (i, moved) in self.moved_ms.iter_mut().enumerate() {
            if now.counts[i] != self.last.counts[i] {
                *moved = now_ms;
            }
        }
        if now.worked_since(&self.last) || now.busy != 0 {
            self.last_work_ms = now_ms;
            self.unanswered_input_ms = None;
        } else if now.get(Signal::Input) != self.last.get(Signal::Input) && self.unanswered_input_ms.is_none() {
            self.unanswered_input_ms = Some(now_ms);
        }
        let presents = now.get(Signal::Present).saturating_sub(self.last.get(Signal::Present));
        if presents != 0 {
            self.last_present_ms = now_ms;
            let draws = now.get(Signal::Draws).saturating_sub(self.last.get(Signal::Draws));
            self.recent_draws = draws / presents;
            self.best_draws = self.best_draws.max(self.recent_draws);
            if self.recent_draws >= self.menu_draws {
                self.booted = true;
            }
        }
        let completed = |p: &Progress| p.storage.map(|wait| wait.completed);
        if completed(&now) != completed(&self.last) || now.storage.is_none() {
            self.storage_moved_ms = now_ms;
        }
        self.last = now;
        if now.open_since != 0 && now_ms.saturating_sub(now.open_since - 1) >= DEVICE_OPEN_LIMIT_MS {
            return Some(Stall::DeviceOpenStalled);
        }
        let (work, present) = self.idle(now_ms);
        if work < self.limit_ms {
            return None;
        }
        if let Some(since) = now.disk_since {
            if now_ms.saturating_sub(since.max(self.last_work_ms)) >= DISK_WORK_LIMIT_MS {
                return Some(Stall::DiskWorkStalled);
            }
            return None;
        }
        if now.preparing {
            return (work >= PREPARATION_LIMIT_MS).then_some(Stall::PreparationStalled);
        }
        let storage_ms = now.storage.map(|wait| now_ms.saturating_sub(wait.since_ms.max(self.storage_moved_ms)));
        if storage_ms.is_some_and(|ms| ms >= STORAGE_WAIT_LIMIT_MS) {
            return Some(Stall::StorageStalled);
        }
        // A listed disk wait may take its own, longer limit. Bounded by the
        // idle time too: waits that keep beginning anew hide no hang. The
        // work may stop a little before the wait begins, hence the margin.
        let disk = storage_ms.is_some() && work < STORAGE_WAIT_LIMIT_MS + self.limit_ms;
        if present >= self.limit_ms {
            return (!disk).then_some(Stall::PresentStalled);
        }
        if !self.booted {
            let unanswered = self.unanswered_input_ms.is_some_and(|at| now_ms.saturating_sub(at) >= self.limit_ms);
            return (unanswered && !disk).then_some(Stall::BootStalled);
        }
        if disk {
            return None;
        }
        self.pending = pending();
        (self.pending != 0).then_some(Stall::LoadStalled)
    }
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
