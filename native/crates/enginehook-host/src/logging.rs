use enginehook_contract::privacy::Lines;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

const QUEUE: usize = 16_384;

static DROPPED: AtomicU64 = AtomicU64::new(0);

static QUEUED: AtomicU64 = AtomicU64::new(0);
static WRITTEN: AtomicU64 = AtomicU64::new(0);

/// The run log's path, kept so a stop can append to it synchronously.
static PATH: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();

/// Serializes the writer thread's writes with [`write_now`], so a stop line is
/// never interleaved inside a queued line.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// One formatted line; the writer thread sends the same bytes to stderr and
/// to the run log.
struct Line {
    bytes: Vec<u8>,
    queue: SyncSender<Vec<u8>>,
}

impl Write for Line {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        if self.bytes.is_empty() {
            return;
        }
        let bytes = std::mem::take(&mut self.bytes);
        QUEUED.fetch_add(1, Ordering::Relaxed);
        if let Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) = self.queue.try_send(bytes) {
            QUEUED.fetch_sub(1, Ordering::Relaxed);
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct Queued {
    queue: SyncSender<Vec<u8>>,
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Queued {
    type Writer = Line;
    fn make_writer(&'a self) -> Line {
        Line { bytes: Vec::with_capacity(256), queue: self.queue.clone() }
    }
}

/// The one sink: every line to stderr and to the run log, in order. It is
/// always inside a [`Lines`], which takes personal data out (on this thread,
/// never on the one that logged).
struct Both {
    file: Option<std::fs::File>,
}

impl Write for Both {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _guard = WRITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = std::io::stderr().write_all(buf);
        if let Some(file) = self.file.as_mut() {
            let _ = file.write_all(buf);
        }
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn write_lines(lines: Receiver<Vec<u8>>, file: Option<std::fs::File>) {
    let mut both = Lines::new(Both { file });
    while let Ok(bytes) = lines.recv() {
        let _ = both.write_all(&bytes);
        WRITTEN.fetch_add(1, Ordering::Release);
        let dropped = DROPPED.swap(0, Ordering::Relaxed);
        if dropped > 0 {
            let note = format!("[log] {dropped} lines dropped: the writing thread fell behind\n");
            let _ = both.write_all(note.as_bytes());
        }
    }
}

/// The run log's directory, once the log file is open (`None` without one).
pub fn log_dir() -> Option<std::path::PathBuf> {
    let dir = std::path::Path::new(PATH.get()?).parent()?;
    (!dir.as_os_str().is_empty()).then(|| dir.to_path_buf())
}

pub fn flush(most: std::time::Duration) {
    let target = QUEUED.load(Ordering::Relaxed);
    let start = std::time::Instant::now();
    while WRITTEN.load(Ordering::Acquire) < target && start.elapsed() < most {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Writes `text` now, synchronously, to stderr and the run log, after the
/// lines already queued (bounded wait). For a stop or a panic: the process
/// may end right after this returns, and nothing written here can be lost in
/// the queue. `text` is written without its personal data (newline-terminated
/// by the caller).
pub fn write_now(text: &str) {
    flush(std::time::Duration::from_millis(500));
    let text = &crate::log_format::stamp_lines(&enginehook_contract::privacy::scrub(text));
    let _guard = WRITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut err = std::io::stderr().lock();
    let _ = err.write_all(text.as_bytes());
    let _ = err.flush();
    if let Some(path) = PATH.get()
        && let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path)
    {
        let _ = file.write_all(text.as_bytes());
        let _ = file.flush();
    }
}

/// The filter: `RUST_LOG` (an `EnvFilter` on module paths) when
/// set, else the per-category `ENGINEHOOK_LOG` (`warn,texture=debug`) over
/// `default_level`.
fn filter(default_level: &str) -> (Filter, Vec<String>) {
    if let Some(env) = std::env::var("RUST_LOG")
        .ok()
        .and_then(|v| EnvFilter::try_new(v).ok())
    {
        return (Box::new(env), Vec::new());
    }
    let default = enginehook_contract::category::level_from_name(default_level)
        .unwrap_or(enginehook_contract::category::INFO);
    let spec = std::env::var("ENGINEHOOK_LOG").unwrap_or_default();
    let (by, bad) = crate::log_format::ByCategory::from_spec(&spec, default);
    (Box::new(by), bad)
}

type Filter = Box<dyn tracing_subscriber::Layer<tracing_subscriber::Registry> + Send + Sync>;

fn note_bad(bad: &[String]) {
    if !bad.is_empty() {
        enginehook_contract::elog!(boot, warn, items = ?bad, "ENGINEHOOK_LOG: items not understood (category=level or a bare level), ignored");
    }
}

pub fn init(default_level: &str) {
    crate::log_format::start_clock();
    let (filter, bad) = filter(default_level);
    let open = |path: &std::ffi::OsString| {
        let mut tries = 0;
        loop {
            match std::fs::OpenOptions::new().create(true).append(true).open(path) {
                Ok(file) => return Some(file),
                Err(_) if tries < 20 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => {
                    eprintln!("ENGINEHOOK_LOG_FILE: no log file ({e}); this run logs to this window only");
                    return None;
                }
            }
        }
    };
    let file = std::env::var_os("ENGINEHOOK_LOG_FILE").filter(|path| !path.is_empty()).and_then(|path| {
        let file = open(&path)?;
        let _ = PATH.set(path);
        Some(file)
    });
    let sync = std::env::var_os("ENGINEHOOK_LOG_SYNC").is_some_and(|v| v == "1");
    if !sync {
        let (queue, lines) = std::sync::mpsc::sync_channel::<Vec<u8>>(QUEUE);
        let writer_file = file;
        let started = std::thread::Builder::new()
            .name("eh-log".to_owned())
            .spawn(move || write_lines(lines, writer_file))
            .is_ok();
        if started {
            // One layer, one format: the same bytes reach stderr and the file.
            let _ = tracing_subscriber::registry()
                .with(filter)
                .with(CAP)
                .with(
                    tracing_subscriber::fmt::layer()
                        .event_format(crate::log_format::Tagged)
                        .with_ansi(false)
                        .with_writer(Queued { queue }),
                )
                .try_init();
            note_bad(&bad);
            return;
        }
        let file = std::env::var_os("ENGINEHOOK_LOG_FILE").filter(|path| !path.is_empty()).and_then(|path| open(&path));
        init_sync(filter, file);
        note_bad(&bad);
        return;
    }
    init_sync(filter, file);
    note_bad(&bad);
}

fn init_sync(filter: Filter, file: Option<std::fs::File>) {
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(CAP)
        .with(
            tracing_subscriber::fmt::layer()
                .event_format(crate::log_format::Tagged)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(Lines::new(Both { file }))),
        )
        .try_init();
}

#[cfg(test)]
mod tests {
    /// A stop's text reaches the run log at once, flushed, without the
    /// writer thread.
    #[test]
    fn write_now_reaches_the_file_synchronously() {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let path = dir.path().join("run.log");
        std::fs::write(&path, "first\n").unwrap();
        let _ = super::PATH.set(path.clone().into_os_string());
        let Some(set) = super::PATH.get() else { unreachable!() };
        if std::path::Path::new(set) != path {
            return; // another test in this binary set the path first
        }
        super::write_now("STRICT STOP seam=s refusal=r hr=0x80070057:E_INVALIDARG\n");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("first\n"), "{text}");
        assert!(text.ends_with(" STRICT STOP seam=s refusal=r hr=0x80070057:E_INVALIDARG\n"), "{text}");
        assert!(text.contains(" #"), "the line is stamped: {text}");
    }
}
