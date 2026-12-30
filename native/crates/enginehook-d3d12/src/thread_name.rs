//! The name a thread was given, for the log and the performance panel.

use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::System::Threading::{GetCurrentThread, GetThreadDescription};

/// The name of `thread` (a live handle with query access); empty: none.
pub(crate) fn of(thread: HANDLE) -> String {
    // SAFETY: a live thread handle; the system's string is read, then freed.
    unsafe {
        let Ok(text) = GetThreadDescription(thread) else { return String::new() };
        let name = text.to_string().unwrap_or_default();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        name
    }
}

/// The name of this thread, the title's threads included.
pub(crate) fn current() -> String {
    // SAFETY: the pseudo handle of the calling thread.
    of(unsafe { GetCurrentThread() })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_named_thread_says_its_name() {
        let named = std::thread::Builder::new().name("a test's thread".into()).spawn(super::current).unwrap();
        assert_eq!(named.join().unwrap(), "a test's thread");
    }
}
