use super::*;

pub extern "system" fn DisableThreadLibraryCalls(module: *mut c_void) -> i32 {
    if registry().iter().any(|m| handle(m) == module) {
        return 1;
    }
    host::disable_thread_library_calls(module)
}

pub extern "system" fn OutputDebugStringA(text: *const u8) {
    if !text.is_null() {
        let text = narrow(text);
        host::note_title_output(text.trim());
        tracing::info!(target: "title", "{}", text.trim_end());
    }
}

pub extern "system" fn OutputDebugStringW(text: *const u16) {
    if !text.is_null() {
        let text = wide(text);
        host::note_title_output(text.trim());
        tracing::info!(target: "title", "{}", text.trim_end());
    }
}

pub extern "C" fn exit(code: i32) -> ! {
    tracing::warn!(code, from = %host::callers(), "title exits");
    super::super::xgamesave::finish_pending();
    host::exit(code)
}

pub extern "system" fn ExitProcess(code: u32) -> ! {
    tracing::warn!(code, from = %host::callers(), "title calls ExitProcess");
    #[cfg(windows)]
    { super::super::lifecycle::run_before_end(); enginehook_loader::exit_notices(); }
    host::exit_process(code)
}

pub extern "C" fn abort() -> ! {
    tracing::error!(from = %host::callers(), "title aborts");
    host::abort()
}

pub extern "C" fn terminate() -> ! {
    tracing::error!(from = %host::callers(), "title calls terminate");
    host::abort()
}

pub extern "C" fn _invalid_parameter_noinfo_noreturn() -> ! {
    tracing::error!(from = %host::callers(), "title passed an invalid parameter");
    host::abort()
}

pub(super) static TITLE_FILTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Our crash report must run first, whatever the title installs; the title's
/// own filter is chained after it.
pub extern "system" fn SetUnhandledExceptionFilter(filter: usize) -> usize {
    host::set_unhandled_exception_filter(report_unhandled);
    TITLE_FILTER.swap(filter, std::sync::atomic::Ordering::AcqRel)
}

pub(super) extern "system" fn report_unhandled(info: *const c_void) -> i32 {
    host::report_unhandled(info);
    match TITLE_FILTER.load(std::sync::atomic::Ordering::Acquire) {
        0 => 0,
        filter => {
            type Filter = extern "system" fn(*const c_void) -> i32;
            let filter: Filter = unsafe { std::mem::transmute(filter) };
            filter(info)
        }
    }
}

pub extern "system" fn TerminateProcess(process: *mut c_void, code: u32) -> i32 {
    if process as isize == -1 {
        tracing::warn!(code, from = %host::callers(), "title terminates the process");
        super::super::xgamesave::finish_pending();
    }
    host::terminate_process(process, code)
}
