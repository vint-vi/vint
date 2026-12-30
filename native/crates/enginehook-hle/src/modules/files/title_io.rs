use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

// Opens are logged once per distinct flag set (see `flags`) so a title's I/O
// style can be read from the log without a line per file.
const NO_BUFFERING: u32 = 0x2000_0000;
const RANDOM_ACCESS: u32 = 0x1000_0000;
const OVERLAPPED: u32 = 0x4000_0000;
const WRITES: u32 = 0x4000_0000 | 0x1000_0000 | 0x0000_0002 | 0x0000_0004;

fn buffered() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("ENGINEHOOK_FILE_BUFFERED").is_none_or(|v| v != "0");
        tracing::info!(on, "title files: read-only opens go through the host's file cache (ENGINEHOOK_FILE_BUFFERED)");
        on
    })
}

/// Read-only, non-overlapped opens lose NO_BUFFERING/RANDOM_ACCESS: the title
/// asks for unbuffered, sector-aligned reads meant for a console disk, but on a
/// PC the host file cache serves them faster and tolerates any alignment.
/// Writers and overlapped handles keep the title's flags (their contract
/// depends on them).
pub(super) fn sent(access: u32, flags: u32, on: bool) -> u32 {
    if on && access & WRITES == 0 && flags & OVERLAPPED == 0 {
        flags & !(NO_BUFFERING | RANDOM_ACCESS)
    } else {
        flags
    }
}

/// Which (high flag word, read-only) pairs were already logged: a bitmap over
/// the 16 high flag bits times read/write, so the per-open check is one
/// atomic `fetch_or` and never allocates or takes a lock.
static SEEN: [AtomicU64; 2048] = [const { AtomicU64::new(0) }; 2048];

/// Flags to hand the host for an open; `path` is only built when the first
/// open with a new flag combination is logged (formatting it on every open
/// would cost a scan and an allocation for a log line nobody reads).
pub(super) fn flags(path: impl FnOnce() -> String, access: u32, flags: u32) -> u32 {
    let out = sent(access, flags, buffered());
    let read_only = access & WRITES == 0;
    let index = (flags >> 16) as usize | (usize::from(read_only) << 16);
    let bit = 1u64 << (index & 63);
    if SEEN[index >> 6].fetch_or(bit, Relaxed) & bit == 0 {
        tracing::info!(
            flags = format_args!("{flags:#010x}"),
            sent = format_args!("{out:#010x}"),
            access = format_args!("{access:#010x}"),
            path = path(),
            "title file opened, the first with these flags"
        );
    }
    out
}

/// One title ReadFile finished: only the watchdog's progress signal and, in a
/// measuring build, the byte counters. Call count and time come from the
/// `timed!` around the host call in `ReadFile`.
pub(super) fn read(len: u32) {
    enginehook_contract::progress::note(enginehook_contract::progress::Signal::FileRead);
    enginehook_telemetry::count!(super::FILE_READ_BYTES, len);
    if len <= 4096 {
        enginehook_telemetry::count!(super::FILE_READ_SMALL);
    }
}

#[test]
fn read_only_opens_lose_no_buffering_and_random_access() {
    const READ: u32 = 0x8000_0000;
    assert_eq!(sent(READ, NO_BUFFERING, true), 0);
    assert_eq!(sent(READ, NO_BUFFERING | RANDOM_ACCESS | 0x80, true), 0x80);
    assert_eq!(
        sent(READ, OVERLAPPED | NO_BUFFERING, true),
        OVERLAPPED | NO_BUFFERING
    );
    assert_eq!(sent(READ, NO_BUFFERING, false), NO_BUFFERING);
    assert_eq!(sent(READ | 0x4000_0000, NO_BUFFERING, true), NO_BUFFERING);
    assert_eq!(sent(0x0000_0002, NO_BUFFERING, true), NO_BUFFERING);
}
