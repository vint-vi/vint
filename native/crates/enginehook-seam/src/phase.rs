//! Whether the title is running: the one fact every code write checks.
//!
//! The phase is process-global and monotonic: [`Phase::BeforeTitle`] until the
//! title's first thread is about to execute its code, then
//! [`Phase::TitleRunning`] for the rest of the process. There is no
//! [`mark_title_stopped`], and none is wanted: a title that has run is not a
//! title whose code may be rewritten.
//!
//! The design stays boot-only. The guard does not make a runtime write safe
//! (no thread is suspended, no page is double-mapped); it refuses a write that
//! a future change would otherwise make at runtime, with a named error, before
//! `VirtualProtect` or any byte. A refusal is a bug in the caller, not a
//! condition to retry.
//!
//! [`mark_title_started`] is called by the loader at the exact point the title
//! begins executing (`enginehook-loader`'s `spawn_main`, as the first statement of
//! the thread that runs `DllMain`, the TLS callbacks and the entry point), so
//! nothing in the title has run unmarked.

use std::sync::atomic::{AtomicU8, Ordering};

/// Where the process is: before the title's code has run, or after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The title has not executed a byte: the only phase a code write is
    /// allowed in.
    BeforeTitle,
    /// The title's first thread is running: no title code may be written.
    TitleRunning,
}

impl Phase {
    /// The stable name a log line carries.
    pub const fn name(self) -> &'static str {
        match self {
            Phase::BeforeTitle => "before-title",
            Phase::TitleRunning => "title-running",
        }
    }
}

const BEFORE: u8 = 0;
const RUNNING: u8 = 1;

/// The process phase. `SeqCst` on both ends: the title thread's store and a
/// writer thread's load are the whole handshake, and there is no hot path to
/// keep cheap (a write is an install, once).
static PHASE: AtomicU8 = AtomicU8::new(BEFORE);

/// The phase now.
pub fn phase() -> Phase {
    match PHASE.load(Ordering::SeqCst) {
        RUNNING => Phase::TitleRunning,
        _ => Phase::BeforeTitle,
    }
}

/// Whether the title has begun executing. The writers' check.
pub fn title_started() -> bool {
    phase() == Phase::TitleRunning
}

/// The title's first thread is about to execute its code: from here on every
/// code write is refused. Called once, by the loader, before `DllMain` of the
/// title or any TLS callback; a second call is a no-op.
pub fn mark_title_started() {
    if PHASE.swap(RUNNING, Ordering::SeqCst) != RUNNING {
        tracing::info!(
            phase = Phase::TitleRunning.name(),
            "the title starts: writes to its code are refused from here (sites go in before this point)"
        );
    }
}

/// The named refusal a writer returns instead of writing: at `at`, after the
/// title has started. It is a refusal, not a skipped write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "the title is running: a write to title code at {at:#x} is refused (sites go in before the title starts)"
)]
pub struct TooLate {
    /// The address the caller wanted to write.
    pub at: usize,
}

/// [`TooLate`] unless the process is still [`Phase::BeforeTitle`]. Every
/// writer calls this before `VirtualProtect` and before any byte.
pub fn writable(at: usize) -> Result<(), TooLate> {
    if title_started() {
        return Err(TooLate { at });
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::patch::{call_site, call_stub, detour, jump_stub, patch, replace, DetourError};
    use crate::test_support::Page;
    use std::sync::atomic::AtomicUsize;

    /// The child process runs this test for real: the flag is process-global,
    /// so the parent spawns the test binary with only this test selected and
    /// lets the child mark, assert and exit. Nothing the parent's other tests
    /// run in parallel ever sees `TitleRunning`.
    const CHILD: &str = "ENGINEHOOK_PHASE_CHILD";
    const THIS: &str = "phase::tests::after_start_every_writer_refuses_and_leaves_the_bytes";

    fn in_child() -> bool {
        std::env::var_os(CHILD).is_some()
    }

    #[test]
    fn after_start_every_writer_refuses_and_leaves_the_bytes() {
        if !in_child() {
            let exe = std::env::current_exe().expect("the test binary");
            let out = std::process::Command::new(exe)
                .args(["--exact", THIS, "--nocapture"])
                .env(CHILD, "1")
                .output()
                .expect("run the child test process");
            assert!(
                out.status.success(),
                "the child failed: {}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        assert_eq!(phase(), Phase::BeforeTitle);
        mark_title_started();
        assert!(title_started(), "the mark is visible to the writer");
        assert!(matches!(writable(0x1000), Err(TooLate { at: 0x1000 })));

        let page = Page::new().expect("a code page");
        let old = [0x55u8, 0x48, 0x89, 0xe5, 0xC3, 0x90, 0x90, 0x90];
        page.write(0, &old);
        let before = page.read(0, 32);
        let original = AtomicUsize::new(0);
        let at = page.at(0);
        let hook = page.at(0x800);

        // Every entry the title's code goes through, one by one. A refusal is
        // `AfterStart(at)` and the page is not touched.
        let refused: [(&str, Result<(), DetourError>); 5] = [
            // SAFETY: refused before the bytes are read or written.
            ("patch", unsafe { patch(at, &old, &[0x90; 8]) }),
            // SAFETY: refused before the window is laid out.
            ("detour", unsafe { detour(at, &old, &[], hook, &original) }),
            // SAFETY: refused before the window is laid out.
            ("replace", unsafe { replace(at, &old, hook) }),
            // SAFETY: refused before the call is inspected or reached.
            ("call_site", unsafe { call_site(at, &[0xE8, 0, 0, 0, 0], hook) }),
            // SAFETY: refused before a page of ours is placed.
            ("call_stub", unsafe { call_stub(at, &old, &[0xC3]) }),
        ];
        // SAFETY: refused before the stub page is placed.
        let stub_page = unsafe { jump_stub(at, &old, &[0xC3]) };
        assert!(
            matches!(stub_page, Err(DetourError::AfterStart(TooLate { at: refused_at })) if refused_at == at),
            "jump_stub: {stub_page:?}"
        );
        for (name, result) in refused {
            let error = result.expect_err(name);
            assert!(
                matches!(error, DetourError::AfterStart(TooLate { at: refused_at }) if refused_at == at),
                "{name}: {error:?}"
            );
        }
        assert_eq!(page.read(0, 32), before, "a refused write writes nothing");
        assert_eq!(
            original.load(Ordering::Acquire),
            0,
            "a refused detour publishes no copy"
        );
        assert_eq!(Phase::TitleRunning.name(), "title-running");
    }
}
