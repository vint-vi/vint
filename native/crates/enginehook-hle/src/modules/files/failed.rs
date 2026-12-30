//! What a failed file request leaves in the log
//! ([`enginehook_contract::open_failures`]). Called only after a failure; the
//! title finds the last-error value and `errno` as the host left them.

use enginehook_contract::open_failures::{self, Asked, Code};
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};

use super::*;

/// The path handed to the host, for the line.
pub(super) fn shown(path: *const u16) -> String {
    if path.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated path the host call has just read.
    unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
    }
}

/// [`shown`] for a narrow call: the host form when there is one.
pub(super) fn shown_narrow(host: Option<&[u16]>, title: *const c_char) -> String {
    match host {
        Some(host) => shown(host.as_ptr()),
        None if title.is_null() => String::new(),
        // SAFETY: a NUL-terminated path the host call has just read.
        None => unsafe { CStr::from_ptr(title) }.to_string_lossy().into_owned(),
    }
}

fn errno() -> *mut i32 {
    host!("ucrtbase.dll", "_errno": extern "C" fn() -> *mut i32)()
}

/// Runs `log` and puts the thread's last-error value and `errno` back.
fn keeping(log: impl FnOnce(u32, i32)) {
    // SAFETY: trivially. Read first: everything below may change it.
    let last = unsafe { GetLastError() };
    let errno = errno();
    // SAFETY: the C runtime's per-thread `errno`.
    let number = unsafe { *errno };
    log(last, number);
    // SAFETY: as above.
    unsafe {
        *errno = number;
        SetLastError(last);
    }
}

/// The error state of a refused call: "access denied" both ways.
pub(super) fn deny() {
    set_denied();
    // SAFETY: the C runtime's per-thread `errno`.
    unsafe { *errno() = EACCES };
}

/// A Win32 call failed; its code is the last-error value.
#[cold]
#[inline(never)]
pub(super) fn win32(call: &'static str, asked: Asked, path: impl FnOnce() -> String) {
    keeping(|last, _| open_failures::failed(call, asked, &path(), Code::Win32(last)));
}

/// A C runtime call failed; its code is `errno`.
#[cold]
#[inline(never)]
pub(super) fn crt(call: &'static str, asked: Asked, path: impl FnOnce() -> String) {
    keeping(|_, number| open_failures::failed(call, asked, &path(), Code::Errno(number)));
}

/// A `*_s` call failed; its code is the value it returns.
#[cold]
#[inline(never)]
pub(super) fn returned(call: &'static str, code: i32, path: impl FnOnce() -> String) {
    keeping(|_, _| open_failures::failed(call, Asked::Open, &path(), Code::Errno(code)));
}

#[cfg(test)]
mod tests;
