use super::*;

pub extern "system" fn CreateFileW(
    path: *const u16,
    access: u32,
    share: u32,
    security: *const c_void,
    disposition: u32,
    flags: u32,
    template: Handle,
) -> Handle {
    enginehook_telemetry::timed!(super::FILE_OPEN);
    let p = wide(path);
    if refused_open("CreateFileW", || with_nul(p.ptr()), access, disposition, flags) {
        return INVALID_HANDLE_VALUE;
    }
    let flags = title_io::flags(|| p.shown(), access, flags);
    let handle = host!("kernel32.dll", "CreateFileW": extern "system" fn(*const u16, u32, u32, *const c_void, u32, u32, Handle) -> Handle)(
        p.ptr(),
        access,
        share,
        security,
        disposition,
        flags,
        template,
    );
    if handle == INVALID_HANDLE_VALUE {
        failed::win32("CreateFileW", Asked::Open, || failed::shown(p.ptr()));
    }
    handle
}

pub extern "system" fn CreateFileA(
    path: *const c_char,
    access: u32,
    share: u32,
    security: *const c_void,
    disposition: u32,
    flags: u32,
    template: Handle,
) -> Handle {
    enginehook_telemetry::timed!(super::FILE_OPEN);
    if refused_open("CreateFileA", || narrow_wide(path).unwrap_or_default(), access, disposition, flags) {
        return INVALID_HANDLE_VALUE;
    }
    let host = narrow(path);
    let handle = match &host {
        Some(p) => {
            let flags = title_io::flags(
                || String::from_utf16_lossy(&p[..p.len().saturating_sub(1)]),
                access,
                flags,
            );
            host!("kernel32.dll", "CreateFileW": extern "system" fn(*const u16, u32, u32, *const c_void, u32, u32, Handle) -> Handle)(
                p.as_ptr(),
                access,
                share,
                security,
                disposition,
                flags,
                template,
            )
        }
        None => {
            let shown = || {
                if path.is_null() {
                    String::new()
                } else {
                    unsafe { CStr::from_ptr(path) }
                        .to_string_lossy()
                        .into_owned()
                }
            };
            let flags = title_io::flags(shown, access, flags);
            host!("kernel32.dll", "CreateFileA": extern "system" fn(*const c_char, u32, u32, *const c_void, u32, u32, Handle) -> Handle)(
                path,
                access,
                share,
                security,
                disposition,
                flags,
                template,
            )
        }
    };
    if handle == INVALID_HANDLE_VALUE {
        failed::win32("CreateFileA", Asked::Open, || failed::shown_narrow(host.as_deref(), path));
    }
    handle
}

pub extern "system" fn CreateFile2(
    path: *const u16,
    access: u32,
    share: u32,
    disposition: u32,
    params: *const c_void,
) -> Handle {
    enginehook_telemetry::timed!(super::FILE_OPEN);
    let p = wide(path);
    // SAFETY: the title's parameter record; its third word is the flags.
    let asked = if params.is_null() { 0 } else { unsafe { *params.cast::<u32>().add(2) } };
    if refused_open("CreateFile2", || with_nul(p.ptr()), access, disposition, asked) {
        return INVALID_HANDLE_VALUE;
    }
    let mut copy = [0u8; 32];
    let mut params = params;
    if !params.is_null() {
        let size = unsafe { *(params as *const u32) } as usize;
        if size >= 12 && size <= copy.len() {
            unsafe { std::ptr::copy_nonoverlapping(params as *const u8, copy.as_mut_ptr(), size) };
            let flags = u32::from_le_bytes([copy[8], copy[9], copy[10], copy[11]]);
            let sent = title_io::flags(|| p.shown(), access, flags);
            if sent != flags {
                copy[8..12].copy_from_slice(&sent.to_le_bytes());
                params = copy.as_ptr() as *const c_void;
            }
        }
    }
    let handle = host!("kernel32.dll", "CreateFile2": extern "system" fn(*const u16, u32, u32, u32, *const c_void) -> Handle)(
        p.ptr(),
        access,
        share,
        disposition,
        params,
    );
    if handle == INVALID_HANDLE_VALUE {
        failed::win32("CreateFile2", Asked::Open, || failed::shown(p.ptr()));
    }
    handle
}
