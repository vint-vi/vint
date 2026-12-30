use std::ffi::c_void;

pub(super) fn get_module_handle_w(_: *const u16) -> *mut c_void {
    std::ptr::null_mut()
}

pub(super) fn get_module_handle_ex_w(_: u32, _: *const u16, _: *mut *mut c_void) -> i32 {
    0
}

pub(super) fn get_module_handle_ex_a(_: u32, _: *const u8, _: *mut *mut c_void) -> i32 {
    0
}

pub(super) fn get_system_module_handle(_: &str) -> *mut c_void {
    std::ptr::null_mut()
}

pub(super) fn get_module_file_name_w(_: *mut c_void, _: *mut u16, _: u32) -> u32 {
    0
}

pub(super) fn load_library_ex_w(_: *const u16, _: *mut c_void, _: u32) -> *mut c_void {
    std::ptr::null_mut()
}

pub(super) fn get_module_file_name_a(_: *mut c_void, _: *mut u8, _: u32) -> u32 {
    0
}

pub(super) fn set_last_error(_: u32) {}

pub(super) fn load_null_library(_: *mut c_void, _: u32) -> *mut c_void {
    std::ptr::null_mut()
}

pub(super) fn load_system_library(_: &str, _: *mut c_void, _: u32) -> *mut c_void {
    std::ptr::null_mut()
}

pub(super) fn get_proc_address(_: *mut c_void, _: *const u8) -> *mut c_void {
    std::ptr::null_mut()
}

pub(super) fn free_library(_: *mut c_void) -> i32 {
    0
}

pub(super) fn disable_thread_library_calls(_: *mut c_void) -> i32 {
    0
}

pub(super) fn exit(code: i32) -> ! {
    std::process::exit(code)
}

pub(super) fn exit_process(code: u32) -> ! {
    std::process::exit(code as i32)
}

pub(super) fn abort() -> ! {
    std::process::abort()
}

pub(super) fn terminate_process(_: *mut c_void, code: u32) -> i32 {
    std::process::exit(code as i32)
}

pub(super) fn set_unhandled_exception_filter(_: extern "system" fn(*const c_void) -> i32) {}

pub(super) fn report_unhandled(_: *const c_void) {}

pub(super) fn note_title_output(_: &str) {}

pub(super) fn ansi(wide: &[u16]) -> std::ffi::CString {
    let len = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    std::ffi::CString::new(String::from_utf16_lossy(&wide[..len])).unwrap_or_default()
}

pub(super) fn callers() -> String {
    String::new()
}
