//! Bench-only, opt-in CPU spans. Never block a render or storage thread on disk.
//! Timestamps are wall time at completion minus monotonic duration. See the
//! engineering capture guide for ID domains and overlapping scopes.
use std::io::{BufWriter, Write};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
    mpsc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

static DROPS: AtomicU64 = AtomicU64::new(0);
struct Event {
    end: u64,
    us: u64,
    thread: u32,
    name: &'static str,
    id: u64,
    detail: u64,
}
static TX: OnceLock<Option<mpsc::SyncSender<Event>>> = OnceLock::new();

fn start() -> Option<mpsc::SyncSender<Event>> {
    if !std::env::var_os("VINT_STREAM_TRACE").is_some_and(|v| v == "1") {
        return None;
    }
    let path = format!("stream-{}.csv", std::process::id());
    let file = std::fs::File::create_new(&path)
        .map_err(|e| tracing::warn!(%e,"stream trace open failed"))
        .ok()?;
    let (tx, rx) = mpsc::sync_channel::<Event>(65536);
    std::thread::Builder::new()
        .name("vint-stream-trace".into())
        .spawn(move || {
            let write = || -> std::io::Result<()> {
                let mut file = BufWriter::with_capacity(256 * 1024, file);
                writeln!(file, "end_us,duration_us,thread,event,id,detail,lost")?;
                let mut last = Instant::now();
                loop {
                    match rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(e) => writeln!(
                            file,
                            "{},{},{},{},{},{},{}",
                            e.end,
                            e.us,
                            e.thread,
                            e.name,
                            e.id,
                            e.detail,
                            DROPS.load(Relaxed)
                        )?,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return file.flush(),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    if last.elapsed() >= Duration::from_millis(250) {
                        file.flush()?;
                        last = Instant::now();
                    }
                }
            };
            if let Err(e) = write() {
                tracing::warn!(%e,"stream trace writer failed");
            }
        })
        .map_err(|e| tracing::warn!(%e,"stream trace thread failed"))
        .ok()?;
    tracing::info!(%path,"stream trace enabled");
    Some(tx)
}

pub fn enabled() -> bool {
    TX.get_or_init(start).is_some()
}
pub fn event(name: &'static str, id: u64, detail: u64, us: u64) {
    if let Some(tx) = TX.get_or_init(start) {
        // SAFETY: no arguments or borrowed OS state.
        let thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let end = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64;
        if tx
            .try_send(Event {
                end,
                us,
                thread,
                name,
                id,
                detail,
            })
            .is_err()
        {
            if DROPS.fetch_add(1, Relaxed) == 0 {
                tracing::warn!("stream trace dropped events");
            }
        }
    }
}

pub struct Span(Option<(Instant, &'static str, u64, u64, u64)>);
pub fn span(name: &'static str, id: u64, detail: u64, min_us: u64) -> Span {
    Span(enabled().then(|| (Instant::now(), name, id, detail, min_us)))
}
impl Drop for Span {
    fn drop(&mut self) {
        if let Some((at, name, id, detail, min)) = self.0 {
            let us = at.elapsed().as_micros() as u64;
            if us >= min {
                event(name, id, detail, us)
            }
        }
    }
}

// Aggregate descriptor timings on the submit thread. Never emit an event per
// slot or touch the shared channel while holding the descriptor heap lock.
pub(crate) const DESC_TOTAL: usize = 0;
pub(crate) const DESC_LOCK: usize = 1;
pub(crate) const DESC_VIEW: usize = 2;
pub(crate) const DESC_HOLD: usize = 3;
pub(crate) const DESC_EVENT: usize = 4;
pub(crate) const DESC_KEEP: usize = 5;
pub(crate) const DESC_SAME: usize = 6;
pub(crate) const DESC_REGISTRY: usize = 7;
pub(crate) const DESC_REUSED: usize = 8;
const DESC_NAMES: [&str; 9] = [
    "desc_total",
    "desc_lock",
    "desc_view",
    "desc_hold",
    "desc_event",
    "desc_keep",
    "desc_same",
    "desc_registry",
    "desc_reused",
];
type Totals = [(u64, u64); DESC_NAMES.len()];
thread_local! {
    static DESC: std::cell::RefCell<Option<Totals>> = const { std::cell::RefCell::new(None) };
}

pub(crate) struct DescriptorBatch(u64);
pub(crate) fn descriptors(number: u64) -> Option<DescriptorBatch> {
    if !enabled() {
        return None;
    }
    DESC.replace(Some(Totals::default()));
    Some(DescriptorBatch(number))
}
impl Drop for DescriptorBatch {
    fn drop(&mut self) {
        if let Some(values) = DESC.take() {
            for (name, (ns, count)) in DESC_NAMES.into_iter().zip(values) {
                if count > 0 {
                    event(name, self.0, count, ns / 1000);
                }
            }
        }
    }
}

pub(crate) struct DescriptorTimer(usize, Instant);
pub(crate) fn descriptor(stage: usize) -> DescriptorTimer {
    DescriptorTimer(stage, Instant::now())
}
impl Drop for DescriptorTimer {
    fn drop(&mut self) {
        let ns = self.1.elapsed().as_nanos() as u64;
        DESC.with_borrow_mut(|active| {
            if let Some(totals) = active {
                totals[self.0].0 += ns;
                totals[self.0].1 += 1;
            }
        });
    }
}

pub(crate) fn descriptor_count(stage: usize) {
    DESC.with_borrow_mut(|active| {
        if let Some(totals) = active {
            totals[stage].1 += 1;
        }
    });
}
