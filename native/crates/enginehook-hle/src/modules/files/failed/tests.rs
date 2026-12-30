use std::io::Write;
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::GENERIC_READ;
use windows_sys::Win32::Storage::FileSystem::OPEN_EXISTING;

use super::*;

/// The lines of one test. Every write leaves other error values behind, as a
/// real log writer may.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        // SAFETY: the thread's own error values.
        unsafe {
            SetLastError(0xdead);
            *errno() = 99;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Log {
    fn of(run: impl FnOnce()) -> String {
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, run);
        let bytes = log.0.lock().unwrap().clone();
        // Only the failure lines: a first open also logs how files are read.
        let text = String::from_utf8(bytes).unwrap();
        text.lines().filter(|l| l.contains("open_failures:")).map(|l| format!("{l}\n")).collect()
    }
}

fn w(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn a(path: &Path) -> Vec<u8> {
    path.to_str().unwrap().bytes().chain([0]).collect()
}

fn open(path: &[u16]) -> Handle {
    CreateFileW(path.as_ptr(), GENERIC_READ, 1, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
}

#[test]
fn a_failed_open_is_logged_once_and_keeps_the_last_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = w(&dir.path().join("absent-open.bin"));
    let log = Log::of(|| {
        for _ in 0..3 {
            // SAFETY: the thread's own error value.
            unsafe { SetLastError(0) };
            assert_eq!(open(&path), INVALID_HANDLE_VALUE);
            // SAFETY: as above.
            assert_eq!(unsafe { GetLastError() }, 2);
        }
    });
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("WARN") && log.contains("title file not opened"), "{log}");
    assert!(log.contains("absent-open.bin\" error=2 call=\"CreateFileW\""), "{log}");
}

#[test]
fn a_file_that_opens_says_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("present.bin");
    std::fs::write(&path, b"x").unwrap();
    let log = Log::of(|| {
        let handle = open(&w(&path));
        assert_ne!(handle, INVALID_HANDLE_VALUE);
        // SAFETY: the handle opened above.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
        assert_ne!(GetFileAttributesW(w(&path).as_ptr()), INVALID_FILE_ATTRIBUTES);
        let fclose = host!("ucrtbase.dll", "fclose": extern "C" fn(File) -> i32);
        let file = fopen(a(&path).as_ptr().cast(), c"rb".as_ptr());
        assert!(!file.is_null());
        fclose(file);
    });
    assert_eq!(log, "");
}

#[test]
fn a_missing_file_asked_about_is_information() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("absent-probe.bin");
    let log = Log::of(|| {
        assert_eq!(GetFileAttributesW(w(&path).as_ptr()), INVALID_FILE_ATTRIBUTES);
        // SAFETY: the thread's own error value.
        assert_eq!(unsafe { GetLastError() }, 2);
        let mut info = [0u8; 64];
        assert_eq!(GetFileAttributesExA(a(&path).as_ptr().cast(), 0, info.as_mut_ptr().cast()), 0);
        // SAFETY: as above.
        assert_eq!(unsafe { GetLastError() }, 2);
    });
    assert_eq!(log.lines().count(), 2, "one for each kind of call: {log}");
    assert!(log.lines().all(|l| l.contains("INFO") && l.contains("title file not found")), "{log}");
}

#[test]
fn a_failed_fopen_reports_errno_and_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = a(&dir.path().join("absent-stdio.bin"));
    let log = Log::of(|| {
        for _ in 0..2 {
            // SAFETY: the C runtime's per-thread `errno`.
            unsafe { *errno() = 0 };
            assert!(fopen(path.as_ptr().cast(), c"rb".as_ptr()).is_null());
            // SAFETY: as above.
            assert_eq!(unsafe { *errno() }, 2);
        }
    });
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(log.contains("errno=2 call=\"fopen\""), "{log}");
}
