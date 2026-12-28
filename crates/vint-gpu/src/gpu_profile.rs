//! Optional bench capture of landed GPU marks, submission phases and copy-fence
//! observations. VINT_COPY_TIMESTAMPS separately adds copy-list queries and
//! resolves. The capture reader joins the clocks offline. See tools/gpu_profile.py.
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{BufWriter, Write};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
    mpsc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Graphics::Direct3D12::ID3D12Fence;

static LOST: AtomicU64 = AtomicU64::new(0);
static COPY: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
type Label = (&'static str, Cow<'static, str>);
enum Record {
    Send {
        queue: usize,
        id: u64,
        tick: u64,
        hz: u64,
        before: u64,
        after: u64,
        thread: u32,
        waits: u8,
        copy: u64,
    },
    List {
        queue: usize,
        id: u64,
        start: u64,
        end: u64,
        segments: Vec<(u64, Label)>,
    },
    Cpu(u32, usize, u64, u64),
    Fence(usize, u64, u64, u64, u64),
    Reverse(usize, u64, u64),
    Extended(&'static str, [u64; 8], usize),
    DrawWork([u64; 11]),
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}
pub(crate) fn thread() -> u32 {
    // SAFETY: process-local identifier, no arguments.
    unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }
}
fn write_records(file: std::fs::File, rx: mpsc::Receiver<Record>) -> std::io::Result<()> {
    let mut out = BufWriter::with_capacity(512 * 1024, file);
    let mut labels = HashMap::<Label, usize>::new();
    let mut last = Instant::now();
    writeln!(out, "vint-gpu-v1")?;
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Record::Send {
                queue,
                id,
                tick,
                hz,
                before,
                after,
                thread,
                waits,
                copy,
            }) => writeln!(
                out,
                "S\t{queue}\t{id}\t{tick}\t{hz}\t{before}\t{after}\t{thread}\t{waits}\t{copy}"
            )?,
            Ok(Record::Cpu(tid, p, end, us)) => writeln!(out, "C\t{tid}\t{p}\t{end}\t{us}")?,
            Ok(Record::Fence(q, v, asked, lo, hi)) => {
                writeln!(out, "F\t{q}\t{v}\t{asked}\t{lo}\t{hi}")?
            }
            Ok(Record::Reverse(q, v, at)) => writeln!(out, "R\t{q}\t{v}\t{at}")?,
            Ok(Record::DrawWork(values)) => {
                write!(out, "Z\tG")?;
                for v in values {
                    write!(out, "\t{v}")?;
                }
                writeln!(out)?;
            }
            Ok(Record::Extended(kind, values, count)) => {
                write!(out, "Z\t{kind}")?;
                for v in &values[..count] {
                    write!(out, "\t{v}")?;
                }
                writeln!(out)?;
            }
            Ok(Record::List {
                queue,
                id,
                start,
                end,
                segments,
            }) => {
                let mut row = String::new();
                for (ticks, label) in segments {
                    use std::fmt::Write as _;
                    let next = labels.len();
                    let index = match labels.entry(label) {
                        std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                        std::collections::hash_map::Entry::Vacant(e) => {
                            let (phase, name) = e.key();
                            writeln!(
                                out,
                                "N\t{next}\t{}\t{}",
                                phase.replace(['\r', '\n', '\t'], " "),
                                name.replace(['\r', '\n', '\t'], " ")
                            )?;
                            e.insert(next);
                            next
                        }
                    };
                    let _ = write!(row, "\t{index}:{ticks}");
                }
                writeln!(out, "L\t{queue}\t{id}\t{start}\t{end}{row}")?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return out.flush(),
        }
        if last.elapsed() >= Duration::from_millis(250) {
            writeln!(out, "H\t{}\t{}", now(), LOST.load(Relaxed))?;
            out.flush()?;
            last = Instant::now();
        }
    }
}

struct Watch {
    fence: ID3D12Fence,
    queue: usize,
    value: u64,
    asked: u64,
}
struct Capture {
    tx: mpsc::SyncSender<Record>,
    watch: mpsc::SyncSender<Watch>,
}
impl Capture {
    fn emit(&self, r: Record) {
        if self.tx.try_send(r).is_err() {
            lost();
        }
    }
}
pub(crate) fn lost() {
    if LOST.fetch_add(1, Relaxed) == 0 {
        tracing::warn!("GPU profile dropped records");
    }
}

fn start() -> std::io::Result<Capture> {
    let path = format!("gpu-{}.tsv", std::process::id());
    let file = std::fs::File::create_new(&path)?;
    let (tx, rx) = mpsc::sync_channel(32768);
    std::thread::Builder::new()
        .name("vint-gpu-log".into())
        .spawn(move || {
            if let Err(e) = write_records(file, rx) {
                tracing::warn!(%e,"GPU profile write failed");
            }
        })?;
    let (watch, requests) = mpsc::sync_channel::<Watch>(2048);
    let events = tx.clone();
    std::thread::Builder::new()
        .name("vint-fence-observer".into())
        .spawn(move || {
            for w in requests {
                let mut lo = w.asked;
                let start = Instant::now();
                // The copy worker never runs on the submission or landing thread.
                // Measure the bounds on CPU visibility, not a GPU timestamp.
                let hi = loop {
                    let before = now();
                    // SAFETY: this worker owns a reference and only queries status.
                    let value = unsafe { w.fence.GetCompletedValue() };
                    if value == u64::MAX || start.elapsed() > Duration::from_millis(50) {
                        break 0;
                    }
                    if value >= w.value {
                        break now();
                    }
                    lo = before;
                    if start.elapsed() > Duration::from_millis(3) {
                        std::thread::sleep(Duration::from_millis(1));
                    } else {
                        let at = Instant::now();
                        while at.elapsed() < Duration::from_micros(35) {
                            std::hint::spin_loop();
                        }
                    }
                };
                if events
                    .try_send(Record::Fence(w.queue, w.value, w.asked, lo, hi))
                    .is_err()
                {
                    lost();
                }
            }
        })?;
    tracing::info!(%path,"GPU profile enabled");
    Ok(Capture { tx, watch })
}

fn capture() -> Option<&'static Capture> {
    static CAPTURE: OnceLock<Option<Capture>> = OnceLock::new();
    CAPTURE
        .get_or_init(|| {
            if !crate::cardzones::profiling() {
                return None;
            }
            start()
                .map_err(|e| tracing::warn!(%e,"GPU profile unavailable"))
                .ok()
        })
        .as_ref()
}

pub(crate) fn before() -> u64 {
    capture().map_or(0, |_| now())
}
pub(crate) fn send(q: usize, id: u64, clock: (u64, u64), before: u64, waits: u8) {
    if let Some(c) = capture() {
        let copy = COPY[q].swap(0, Relaxed);
        let after = now();
        crate::producer::send(q, id);
        c.emit(Record::Send {
            queue: q,
            id,
            tick: clock.0,
            hz: clock.1,
            before,
            after,
            thread: thread(),
            waits,
            copy,
        });
    }
}
pub(crate) fn list(
    q: usize,
    id: u64,
    start: u64,
    end: u64,
    segments: impl Iterator<Item = (u64, Label)>,
) {
    if let Some(c) = capture() {
        c.emit(Record::List {
            queue: q,
            id,
            start,
            end,
            segments: segments.collect(),
        });
    }
}
pub(crate) fn stage(p: usize, us: u64) {
    if us > 0
        && let Some(c) = capture()
    {
        c.emit(Record::Cpu(thread(), p, now(), us));
    }
}
pub(crate) fn waiting(q: usize, value: u64, asked: u64, fence: &ID3D12Fence) {
    if let Some(c) = capture() {
        COPY[q].store(value, Relaxed);
        if c.watch
            .try_send(Watch {
                fence: fence.clone(),
                queue: q,
                value,
                asked,
            })
            .is_err()
        {
            lost();
        }
    }
}
pub(crate) fn reverse(q: usize, value: u64) {
    if let Some(c) = capture() {
        c.emit(Record::Reverse(q, value, now()));
    }
}

pub(crate) fn audit() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        crate::cardzones::profiling()
            && std::env::var_os("VINT_RENDER_AUDIT").is_some_and(|s| s == "1")
    })
}

pub(crate) fn draw_work(fields: [u64; 11]) {
    if let Some(c) = capture() {
        c.emit(Record::DrawWork(fields));
    }
}

pub(crate) fn extended(kind: &'static str, values: &[u64]) {
    if let Some(c) = capture() {
        let mut fields = [0; 8];
        fields[..values.len()].copy_from_slice(values);
        c.emit(Record::Extended(kind, fields, values.len()));
    }
}
