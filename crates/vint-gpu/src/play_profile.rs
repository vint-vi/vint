//! In-game profiling. One recording owns one bounded channel and one file.
//! Producers only try to enqueue plain data. The writer owns filesystem work,
//! periodic samples and stall detection, including while presents are stuck.

pub(crate) mod foliage;
mod record;
mod timing;

use crate::host::play::Frame;
use std::sync::atomic::{
    AtomicBool, AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

pub use timing::{StorageJob, storage_refused};
pub(crate) use timing::{Timer, counts, pace, pipeline_wait};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Ready,
    Starting,
    Recording,
    Saving,
    Saved,
    Limit,
    Failed,
}

/// No system paths or error details in the panel. The log has the I/O error.
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    pub file: String,
    pub seconds: u64,
    pub marks: u64,
    pub lost: u64,
}

impl Status {
    pub fn elapsed(&self) -> String {
        format!("{:02}:{:02}", self.seconds / 60, self.seconds % 60)
    }
}

#[derive(Default)]
struct Control {
    status: Status,
    start: Option<Instant>,
    stream: Option<Stream>,
    reason: &'static str,
}

static CONTROL: RwLock<Control> = RwLock::new(Control {
    status: Status {
        phase: Phase::Ready,
        file: String::new(),
        seconds: 0,
        marks: 0,
        lost: 0,
    },
    start: None,
    stream: None,
    reason: "stop",
});
static NEXT: AtomicU64 = AtomicU64::new(1);
pub(crate) static ACTIVE: AtomicU64 = AtomicU64::new(0);
static MENU: AtomicBool = AtomicBool::new(false);

struct Stream {
    id: u64,
    tx: SyncSender<Event>,
    lost: Arc<AtomicU64>,
}

impl Stream {
    fn new(id: u64, tx: SyncSender<Event>) -> Self {
        Self {
            id,
            tx,
            lost: Arc::new(AtomicU64::new(0)),
        }
    }

    fn send(&self, id: u64, event: Event) -> bool {
        if self.id != id {
            return false;
        }
        if self.tx.try_send(event).is_err() {
            self.lost.fetch_add(1, Relaxed);
            return false;
        }
        true
    }
}

enum Event {
    Foliage(Box<foliage::Sample>),
    Frame(Instant, Frame),
    Swap {
        at: Instant,
        seq: u64,
        cost_us: u64,
        generated: bool,
        proxy_generated: bool,
        result: i32,
        flags: u32,
    },
    Pipeline {
        at: Instant,
        cost_us: u64,
        kind: &'static str,
        key: u128,
    },
    Group(Instant,u64,usize,Box<crate::runtime_v9::Group>),
    GpuGap(Instant,u64,u64,u64,u64,u64),
    Rejected(Instant, u64, u64, u128, u64, &'static str),
    Mark(Instant, u64),
    Menu(Instant, bool),
    Device(Instant),
}

#[inline]
pub fn active() -> bool {
    ACTIVE.load(Relaxed) != 0
}

pub(crate) fn session() -> u64 {
    ACTIVE.load(Acquire)
}

pub fn status() -> Status {
    let c = CONTROL.read().unwrap_or_else(|e| e.into_inner());
    let mut result = c.status.clone();
    if let Some(start) = c.start {
        result.seconds = start.elapsed().as_secs();
    }
    if let Some(stream) = &c.stream {
        result.lost = stream.lost.load(Relaxed);
        result.marks = MARKS.load(Relaxed);
    }
    result
}

/// Only the start/stop transitions take the exclusive lock, never I/O.
/// A failed try_read while closing cannot delay the renderer.
fn send(id: u64, event: Event) -> bool {
    CONTROL
        .try_read()
        .ok()
        .and_then(|c| c.stream.as_ref().map(|s| s.send(id, event)))
        .unwrap_or(false)
}

pub(crate) fn group(number:u64, queue:usize, group:Option<Box<crate::runtime_v9::Group>>) {
    if let Some(mut g) = group {
        g.times[7] = crate::runtime_v6::now();
        send(g.session,Event::Group(Instant::now(),number,queue,g));
    }
}

pub(crate) fn gpu_gap(idle:u64, busy:u64, ready:u64, waiting:u64) {
    let id = session();
    if id != 0 {
        send(id, Event::GpuGap(Instant::now(),crate::frame::current(),idle,busy,ready,waiting));
    }
}

pub(crate) fn rejected(kind: u64, key:u128, state:u64, why:&'static str) {
    let id = session();
    if id != 0 {
        send(id,Event::Rejected(Instant::now(),crate::frame::current(),kind,key,state,why));
    }
}

pub(crate) fn frame(id: u64, at: Instant, data: Frame) {
    send(id, Event::Frame(at, data));
}

static SWAP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn swap(timer: Option<Timer>, result: i32, generated: bool, proxy_generated: bool) {
    if let Some(timer) = timer {
        let at = Instant::now();
        send(
            timer.id,
            Event::Swap {
                at,
                seq: SWAP_SEQUENCE.fetch_add(1, Relaxed),
                cost_us: timer.elapsed(at),
                generated,
                proxy_generated,
                result,
                flags: flags(),
            },
        );
    }
}

pub fn menu(open: bool) {
    MENU.store(open, Relaxed);
    let id = session();
    if id != 0 {
        send(id, Event::Menu(Instant::now(), open));
    }
}

/// Bit 0 is F10, bit 1 is outside the game process. No input or window
/// titles are recorded. Sample both populations even with F9 hidden.
pub(crate) fn flags() -> u32 {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0;
    // SAFETY: a Win32 query into our local value. No foreground window is PID 0.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
    }
    u32::from(MENU.load(Relaxed)) | (u32::from(pid != std::process::id()) << 1)
}

static MARKS: AtomicU64 = AtomicU64::new(0);

/// Controller and keyboard marks share one monotonic numbering per file.
pub fn mark() -> bool {
    let id = session();
    if id == 0 {
        return false;
    }
    let n = MARKS.fetch_add(1, Relaxed) + 1;
    crate::runtime_v5::trigger();
    let queued = send(id, Event::Mark(Instant::now(), n));
    if queued {
        notice(vint_core::i18n::format("profile.marked", &[&n]));
    }
    queued
}

pub fn toggle() {
    let mut c = CONTROL.write().unwrap_or_else(|e| e.into_inner());
    match c.status.phase {
        Phase::Recording => return stop(&mut c, "stop"),
        Phase::Starting | Phase::Saving => return,
        _ => {}
    }
    c.status = Status {
        phase: Phase::Starting,
        ..Status::default()
    };
    c.reason = "stop";
    let id = NEXT.fetch_add(1, Relaxed);
    drop(c);
    let spawned = std::thread::Builder::new()
        .name("vint-profile".into())
        .spawn(move || {
            let result = record::run(id, std::path::Path::new("logs/profiles"), record::LIMIT);
            finish(result);
        });
    if let Err(error) = spawned {
        finish(Err(error));
    }
}

fn begin(id: u64, name: String, at: Instant, stream: Stream) -> bool {
    let mut c = CONTROL.write().unwrap_or_else(|e| e.into_inner());
    if c.status.phase != Phase::Starting {
        return false;
    }
    c.start = Some(at);
    c.status.file = name;
    c.status.phase = Phase::Recording;
    c.stream = Some(stream);
    MARKS.store(0, Relaxed);
    ACTIVE.store(id, Release);
    true
}

fn stop(c: &mut Control, reason: &'static str) {
    ACTIVE.store(0, Release);
    c.status.phase = Phase::Saving;
    c.reason = reason;
    c.status.seconds = c.start.take().map_or(0, |s| s.elapsed().as_secs());
    c.status.marks = MARKS.load(Relaxed);
    if let Some(stream) = c.stream.take() {
        c.status.lost = stream.lost.load(Relaxed);
        // Last sender dropped. The writer drains every accepted event.
    }
}

fn finish(result: std::io::Result<()>) {
    let mut c = CONTROL.write().unwrap_or_else(|e| e.into_inner());
    if c.status.phase != Phase::Saving {
        stop(&mut c, "error");
    }
    let (phase, key) = match &result {
        Err(_) => (Phase::Failed, "profile.failed"),
        Ok(_) if c.reason == "limit" => (Phase::Limit, "profile.limit"),
        Ok(_) => (Phase::Saved, "profile.saved"),
    };
    c.status.phase = phase;
    let notify = !matches!(c.reason, "exit" | "gpu_failure");
    drop(c);
    if let Err(error) = result {
        tracing::warn!(%error, "VINT profile could not be saved");
    }
    if notify {
        notice(vint_core::i18n::text(key).to_owned());
    }
}

/// Called on normal exits and device loss. Never make exit depend on a
/// stuck disk. The file can also be read without a final record.
pub fn shutdown(gpu_failure: bool) {
    {
        let mut c = CONTROL.write().unwrap_or_else(|e| e.into_inner());
        match c.status.phase {
            Phase::Recording | Phase::Starting => {
                stop(&mut c, if gpu_failure { "gpu_failure" } else { "exit" })
            }
            Phase::Saving => {}
            _ => return,
        }
    }
    let at = Instant::now();
    while at.elapsed() < Duration::from_millis(300) {
        if CONTROL
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .phase
            != Phase::Saving
        {
            return;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

pub fn device_warning() {
    let id = session();
    if id != 0 {
        send(id, Event::Device(Instant::now()));
    }
}

// Use the existing numbered notification slot so expiration never hides a
// newer pipeline or screenshot message.
fn notice(text: String) {
    use crate::overlay::{self, Band, Panel, Row, Span, Tone};
    let number = overlay::show_at_top_numbered(Panel {
        columns: vint_core::i18n::display_width(&text) as u16,
        rows: vec![Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 0,
                text,
                tone: Tone::Now,
            }],
        }],
    });
    let result = std::thread::Builder::new()
        .name("vint-profile-note".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            overlay::hide_top_if(number);
        });
    if result.is_err() {
        overlay::hide_top_if(number);
    }
}

#[cfg(test)]
mod tests;
