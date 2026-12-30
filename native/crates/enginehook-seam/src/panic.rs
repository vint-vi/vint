//! The process panic hook: one line and one backtrace, then the abort the
//! boundary already guarantees.
//!
//! A title's thread may call our code at any point (a detour's handler is
//! entered from the title's own instruction stream). A panic inside a handler
//! must not unwind through title frames: every handler is an
//! `extern "system"` function, and the Rust ABI turns a panic at such a
//! boundary into an abort (`panic_cannot_unwind`), so the panic never leaves
//! our function. What that abort does not give us is the panic's own record:
//! the default hook prints the payload, but no backtrace unless
//! `RUST_BACKTRACE` is set, and nothing at all reaches the engine log.
//!
//! This module installs one hook before any site can fire. It writes the
//! payload, where it was raised, the thread and a backtrace through the one
//! synchronous writer (`enginehook_contract::sink::urgent`: stderr and the run
//! log, flushed), so a panic is readable whether the process was started by a
//! run wrapper or by hand, and nothing is left in the log queue at the abort. It does **not** swallow the panic: unwinding
//! continues exactly as before, so a panic on one of our worker threads that a
//! `catch_unwind` there deliberately recovers from still recovers (the
//! pipeline build's deferral, a page-in job's failure count). At a handler
//! boundary the same unwind then aborts, as the ABI requires, before any title
//! frame is reached.
//!
//! A stop also lists up to 48 raw frames with the title's as `title+0x<rva>
//! va=0x<va>` and a `caller=` line for the engine call site that entered the
//! seam (`crate::stack`), so the log says where to attach a debugger.
//!
//! The one exception is a `STRICT STOP`: after it is logged the hook aborts the
//! process, so no `catch_unwind` can recover a named refusal. Unit tests do not
//! install the hook and still read refusal names through `catch_unwind`. The
//! abort comes before the later chained hooks (the crash log) run; the stop
//! line (written by the stop itself, with its context) and the backtrace are
//! already in the engine log and on stderr.
//!
//! The hook replaces the default hook rather than chaining it: an install from
//! `enginehook_loader::log_crashes_to`, which happens later, calls `take_hook`,
//! gets this hook and chains it into the crash record, so both the line and
//! the `crashes.log` entry are kept, once.

use std::sync::atomic::{AtomicBool, Ordering};

/// The payload is capped so a panic carrying a whole buffer cannot flood the
/// log; the backtrace after it stays whole.
const PAYLOAD_MOST: usize = 512;
/// The line before the backtrace is capped like a strict line.
const LINE_MOST: usize = 2048;

static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Installs the hook once. Call it before the first site can fire; a second
/// call does nothing.
pub fn install() {
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::panic::set_hook(Box::new(|info| {
        let payload = payload_text(info.payload());
        let at = info
            .location()
            .map(|at| format!("{}:{}", at.file(), at.line()))
            .unwrap_or_else(|| "<unknown>".to_owned());
        let thread = std::thread::current()
            .name()
            .unwrap_or("<unnamed>")
            .to_owned();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        // One synchronous write to stderr and the run log, flushed: the abort
        // below (or the extern boundary's) cannot lose it in the log queue.
        // A stop already wrote its own line with its context; only the
        // backtrace is added under it.
        if is_strict_stop(&payload) {
            #[cfg(windows)]
            let frames = crate::stack::here(0);
            #[cfg(not(windows))]
            let frames = String::new();
            enginehook_contract::sink::urgent(&enginehook_contract::sink::tagged(
                enginehook_contract::sink::STOP_TAG,
                &format!("STRICT STOP backtrace thread={thread} at={at}\n{frames}{backtrace}\n"),
            ));
            flush_stores(enginehook_contract::sink::STOP_TAG, "STRICT STOP stores ");
            std::process::abort();
        }
        let line = line(&payload, &at, &thread);
        enginehook_contract::sink::urgent(&enginehook_contract::sink::tagged("[crash] ", &format!("{line}\n{backtrace}\n")));
        // A panic at a handler boundary aborts right after this hook, like a
        // stop; one a worker recovers from only has its stores written early.
        flush_stores("[crash] ", "enginehook PANIC stores ");
    }));
}

/// Writes what the stores (the caches) still hold behind their writers,
/// within the stop budget, and says what each did: after the abort no
/// destructor runs. On a store's own writer thread that store is skipped.
fn flush_stores(tag: &str, lead: &str) {
    let report = enginehook_contract::sink::flush_stores(enginehook_contract::sink::STOP_FLUSH_BUDGET);
    if report.busy || !report.stores.is_empty() {
        enginehook_contract::sink::urgent(&enginehook_contract::sink::tagged(tag, &format!("{lead}{report}\n")));
    }
}

/// A `STRICT STOP` (`enginehook_contract::refusal::stop`) is a panic carrying
/// this prefix. It must end the process: a `catch_unwind` on a pure-Rust worker
/// thread would otherwise recover it and the stop would be swallowed.
const STRICT_STOP: &str = "STRICT STOP";

fn is_strict_stop(payload: &str) -> bool {
    payload.starts_with(STRICT_STOP)
}

/// The one line a panic is named by, pure so the format is testable. It is
/// written before the backtrace, by the hook and by nothing else.
pub fn line(payload: &str, at: &str, thread: &str) -> String {
    // Personal data goes before the cut: half a name is not recognised later.
    let payload = enginehook_contract::privacy::scrub(payload.trim());
    let payload = cap(&payload, PAYLOAD_MOST);
    cap(
        &format!("enginehook PANIC thread={thread} at={at} payload={payload}"),
        LINE_MOST,
    )
}

/// The payload as text: the common `&str` and `String` cases are named; a
/// payload of another type is named as such, never formatted through an
/// arbitrary `Display` (which could panic inside the hook).
fn payload_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "<a payload that is not a string>".to_owned()
    }
}

/// Truncates at `most` bytes on a char boundary, like a strict line.
fn cap(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_owned();
    }
    let mut end = most;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line names the process, the thread, the place and the payload; a
    /// long payload is cut on a char boundary, not mid-character.
    #[test]
    fn the_line_names_the_panic() {
        let first = super::line("boom", "src/main.rs:7", "title-main");
        assert_eq!(
            first,
            "enginehook PANIC thread=title-main at=src/main.rs:7 payload=boom"
        );
        let long = "é".repeat(PAYLOAD_MOST);
        let bounded = super::line(&long, "f:1", "t");
        assert!(bounded.len() <= LINE_MOST, "the line is bounded");
        assert!(bounded.ends_with("..."));
        assert!(bounded.is_char_boundary(bounded.len() - 3));
        assert!(is_strict_stop("STRICT STOP seam=x refusal=y"));
        assert!(!is_strict_stop("handler went wrong"));
        let other = payload_text(&7u32);
        assert_eq!(other, "<a payload that is not a string>");
    }

    /// A panic in a handler is an abort at the `extern "system"` boundary, not
    /// an unwind into the caller, and the installed hook records it first. The
    /// abort would end this test runner, so the child process runs it: the
    /// parent asserts the child died, and that its stderr carries our line.
    const CHILD: &str = "ENGINEHOOK_PANIC_CHILD";
    const THIS: &str = "panic::tests::a_handler_panic_aborts_without_returning";

    fn in_child() -> bool {
        std::env::var_os(CHILD).is_some()
    }

    const STOP_THIS: &str = "panic::tests::a_strict_stop_is_written_whole_before_the_abort";

    /// A stop inside a handler: the line with its context and the backtrace
    /// are written (synchronously) before the process ends, and nothing can
    /// recover it.
    #[test]
    fn a_strict_stop_is_written_whole_before_the_abort() {
        if !in_child() {
            let exe = std::env::current_exe().expect("the test binary");
            let out = std::process::Command::new(exe)
                .args(["--exact", STOP_THIS, "--nocapture"])
                .env(CHILD, "1")
                .output()
                .expect("run the child test process");
            assert!(!out.status.success(), "the child returned instead of aborting");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.contains("STRICT STOP seam=test/handler refusal=test-shape slot=0x2b0 hr=0x80070057:E_INVALIDARG at=")
                    && stderr.contains("STRICT STOP backtrace thread=")
                    && stderr.contains("STRICT STOP caller=")
                    && stderr.contains("  #0 "),
                "the stop line and its backtrace are in the child's stderr:\n{stderr}"
            );
            // The registered store flush ran before the abort, after the
            // stop's own lines.
            let flushed = stderr.find("test store flushed").expect("the flush ran");
            let named = stderr.find("[stop] STRICT STOP stores test-store=done").expect("the flush is reported");
            assert!(stderr.find("STRICT STOP backtrace thread=").is_some_and(|at| at < flushed) && flushed < named, "{stderr}");
            return;
        }
        install();
        enginehook_contract::sink::add_store_flush("test-store", |deadline| {
            assert!(deadline > std::time::Instant::now());
            eprintln!("test store flushed");
            enginehook_contract::sink::Flushed::Done
        });
        extern "system" fn handler() {
            use enginehook_contract::refusal::{hex, hresult, stop_with, Refusal};
            stop_with(
                "test/handler",
                Refusal::new("test-shape"),
                &[("slot", hex(0x2b0u64)), ("hr", hresult(0x8007_0057_u32 as i32))],
            );
        }
        // A worker's `catch_unwind` cannot recover a stop.
        let _ = std::panic::catch_unwind(|| handler());
        unreachable!("a stop does not return");
    }

    #[test]
    fn a_handler_panic_aborts_without_returning() {
        if !in_child() {
            let exe = std::env::current_exe().expect("the test binary");
            let out = std::process::Command::new(exe)
                .args(["--exact", THIS, "--nocapture"])
                .env(CHILD, "1")
                .output()
                .expect("run the child test process");
            assert!(
                !out.status.success(),
                "the child returned instead of aborting: {}",
                String::from_utf8_lossy(&out.stdout)
            );
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.contains("enginehook PANIC") && stderr.contains("handler went wrong"),
                "the hook's line is in the child's stderr:\n{stderr}"
            );
            return;
        }
        install();
        // The shape of every site's handler: a function the title's code calls
        // directly must abort rather than unwind into the title.
        extern "system" fn handler() {
            panic!("handler went wrong");
        }
        handler();
        unreachable!("a panic at an extern boundary does not return");
    }
}
