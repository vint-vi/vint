//! Diagnostics builds: first-chance exceptions inside GPU driver modules.

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};

use windows_sys::Win32::Foundation::EXCEPTION_ACCESS_VIOLATION;

use crate::report::crash::module_of;

/// Diagnostics builds: any first-chance exception raised inside a GPU driver
/// module (`amd*`, `nv*`, `igd*`), once per module, code and offset, even when
/// the driver catches it itself (a driver internal error leaves no other
/// trace: no page fault, no breadcrumbs).
pub(crate) fn note_driver_exception(record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD) {
    let at = record.ExceptionAddress as usize;
    let Some(module) = module_of(at) else { return };
    let lower = module.to_ascii_lowercase();
    if !(lower.starts_with("amd") || lower.starts_with("nv") || lower.starts_with("igd")) {
        return;
    }
    let base = {
        let mut handle: HMODULE = std::ptr::null_mut();
        // SAFETY: a lookup by an address inside a loaded module.
        unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                at as *const u16,
                &mut handle,
            )
        };
        handle as usize
    };
    let key = (record.ExceptionCode as u32, at - base);
    static SEEN: std::sync::Mutex<Vec<(u32, usize)>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.contains(&key) || seen.len() >= 64 {
        return;
    }
    seen.push(key);
    let info = &record.ExceptionInformation[..(record.NumberParameters as usize).min(4)];
    tracing::warn!(
        module,
        code = format_args!("{:#010x}", key.0),
        offset = format_args!("{:#x}", key.1),
        info = ?info,
        thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() },
        "driver first-chance exception (diagnostics, once per site)"
    );
}


pub(crate) fn writes_zero(record: &windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_RECORD) -> bool {
    record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION
        && record.NumberParameters >= 2
        && record.ExceptionInformation[0] == 1
        && record.ExceptionInformation[1] == 0
}

pub(crate) fn stacks_at_kill() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    *ON.get_or_init(|| std::env::var_os("ENGINEHOOK_STACKS_AT_KILL").is_some_and(|v| v == "1"))
        && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed)
}
