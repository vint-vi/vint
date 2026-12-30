use std::ffi::c_void;

use windows_sys::Win32::Foundation::{FreeLibrary, SetLastError};
use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
use windows_sys::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GetModuleFileNameA, GetModuleFileNameW, GetModuleHandleW,
    GetProcAddress, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
    LOAD_LIBRARY_SEARCH_USER_DIRS, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
    GetModuleHandleExA, GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::{ExitProcess, TerminateProcess};

const UNSAFE_SEARCH_FLAGS: u32 = LOAD_WITH_ALTERED_SEARCH_PATH
    | LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR
    | LOAD_LIBRARY_SEARCH_APPLICATION_DIR
    | LOAD_LIBRARY_SEARCH_USER_DIRS
    | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS;

unsafe extern "C" {
    #[link_name = "exit"]
    fn crt_exit(code: i32) -> !;
    #[link_name = "abort"]
    fn crt_abort() -> !;
}

pub(super) fn get_module_handle_w(name: *const u16) -> *mut c_void {
    unsafe { GetModuleHandleW(name) }
}

pub(super) fn get_system_module_handle(dll: &str) -> *mut c_void {
    if !crate::host::is_bare_dll_name(dll) {
        tracing::debug!(dll, "GetModuleHandle: host DLL refused, not a bare name");
        set_last_error(super::ERROR_MOD_NOT_FOUND);
        return std::ptr::null_mut();
    }
    let wide: Vec<u16> = dll.encode_utf16().chain([0]).collect();
    unsafe { GetModuleHandleW(wide.as_ptr()) }
}

pub(super) fn get_module_handle_ex_w(flags: u32, name: *const u16, out: *mut *mut c_void) -> i32 {
    unsafe { GetModuleHandleExW(flags, name, out.cast()) }
}

pub(super) fn get_module_handle_ex_a(flags: u32, name: *const u8, out: *mut *mut c_void) -> i32 {
    unsafe { GetModuleHandleExA(flags, name, out.cast()) }
}

pub(super) fn get_module_file_name_w(module: *mut c_void, out: *mut u16, size: u32) -> u32 {
    unsafe { GetModuleFileNameW(module, out, size) }
}

pub(super) fn load_library_ex_w(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void {
    unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryExW(name, file, flags) }
}

pub(super) fn get_module_file_name_a(module: *mut c_void, out: *mut u8, size: u32) -> u32 {
    unsafe { GetModuleFileNameA(module, out, size) }
}

pub(super) fn set_last_error(code: u32) {
    unsafe { SetLastError(code) }
}

pub(super) fn load_null_library(file: *mut c_void, flags: u32) -> *mut c_void {
    unsafe { LoadLibraryExW(std::ptr::null(), file, flags) }
}

/// Host DLLs load from System32 only, whatever search flags the title passes:
/// a title asking for the application directory must not pick up a stray DLL
/// next to the executable.
pub(super) fn load_system_library(dll: &str, file: *mut c_void, flags: u32) -> *mut c_void {
    if !crate::host::is_bare_dll_name(dll) {
        tracing::debug!(dll, "LoadLibrary: host DLL refused, not a bare name");
        set_last_error(super::ERROR_MOD_NOT_FOUND);
        return std::ptr::null_mut();
    }
    let wide: Vec<u16> = dll.encode_utf16().chain([0]).collect();
    let flags = (flags & !UNSAFE_SEARCH_FLAGS) | LOAD_LIBRARY_SEARCH_SYSTEM32;
    unsafe { LoadLibraryExW(wide.as_ptr(), file, flags) }
}

pub(super) fn get_proc_address(module: *mut c_void, name: *const u8) -> *mut c_void {
    unsafe { GetProcAddress(module, name) }.map_or(std::ptr::null_mut(), |f| f as *mut c_void)
}

pub(super) fn free_library(module: *mut c_void) -> i32 {
    unsafe { FreeLibrary(module) }
}

/// Title images are mapped by our loader, which sends thread notifications
/// itself; the host only knows the DLLs it loaded.
pub(super) fn disable_thread_library_calls(module: *mut c_void) -> i32 {
    match enginehook_loader::disable_thread_calls(module as usize) {
        Some(done) => i32::from(done),
        None => unsafe { DisableThreadLibraryCalls(module) },
    }
}

pub(super) fn exit(code: i32) -> ! {
    unsafe { crt_exit(code) }
}

pub(super) fn exit_process(code: u32) -> ! {
    unsafe { ExitProcess(code) }
}

pub(super) fn abort() -> ! {
    unsafe { crt_abort() }
}

pub(super) fn terminate_process(process: *mut c_void, code: u32) -> i32 {
    unsafe { TerminateProcess(process, code) }
}

pub(super) fn set_unhandled_exception_filter(filter: extern "system" fn(*const c_void) -> i32) {
    unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::SetUnhandledExceptionFilter(
            std::mem::transmute::<
                extern "system" fn(*const c_void) -> i32,
                windows_sys::Win32::System::Diagnostics::Debug::LPTOP_LEVEL_EXCEPTION_FILTER,
            >(filter),
        )
    };
}

pub(super) fn report_unhandled(info: *const c_void) {
    unsafe { enginehook_loader::report_unhandled(info.cast()) };
}

pub(super) fn note_title_output(line: &str) {
    enginehook_loader::note_title_output(line);
}

pub(super) fn ansi(wide: &[u16]) -> std::ffi::CString {
    use windows_sys::Win32::Globalization::{CP_ACP, WideCharToMultiByte};
    let (null, no_default) = (std::ptr::null(), std::ptr::null_mut());
    let bytes = unsafe {
        let size_only = std::ptr::null_mut();
        let len =
            WideCharToMultiByte(CP_ACP, 0, wide.as_ptr(), -1, size_only, 0, null, no_default);
        let mut bytes = vec![0u8; len.max(1) as usize];
        let len = WideCharToMultiByte(
            CP_ACP,
            0,
            wide.as_ptr(),
            -1,
            bytes.as_mut_ptr(),
            bytes.len() as i32,
            null,
            no_default,
        );
        bytes.truncate(len.max(1) as usize - 1);
        bytes
    };
    std::ffi::CString::new(bytes).unwrap_or_default()
}

pub(super) fn callers() -> String {
    let mut frames = [std::ptr::null_mut(); 12];
    let n = unsafe {
        RtlCaptureStackBackTrace(
            2,
            frames.len() as u32,
            frames.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    let names: Vec<_> = frames[..usize::from(n)]
        .iter()
        .map(|&f| enginehook_loader::locate(f as usize))
        .collect();
    names.join(" < ")
}
