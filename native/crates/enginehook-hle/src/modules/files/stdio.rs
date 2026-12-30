use super::*;

/// What a refused `*_s` open answers: no file, and its error as the value.
fn no_file(out: *mut File) -> i32 {
    if !out.is_null() {
        // SAFETY: the title's out pointer.
        unsafe { *out = std::ptr::null_mut() };
    }
    EACCES
}


pub extern "C" fn _wfopen(path: *const u16, mode: *const u16) -> File {
    let p = wide(path);
    if mode_changes(units(mode).iter().copied()) && refused("_wfopen", &[p.ptr()]) {
        return std::ptr::null_mut();
    }
    let file = host!("ucrtbase.dll", "_wfopen": extern "C" fn(*const u16, *const u16) -> File)(p.ptr(), mode);
    if file.is_null() {
        failed::crt("_wfopen", Asked::Open, || failed::shown(p.ptr()));
    }
    file
}

pub extern "C" fn _wfopen_s(out: *mut File, path: *const u16, mode: *const u16) -> i32 {
    let p = wide(path);
    if mode_changes(units(mode).iter().copied()) && refused("_wfopen_s", &[p.ptr()]) {
        return no_file(out);
    }
    let error = host!("ucrtbase.dll", "_wfopen_s": extern "C" fn(*mut File, *const u16, *const u16) -> i32)(
        out,
        p.ptr(),
        mode,
    );
    if error != 0 {
        failed::returned("_wfopen_s", error, || failed::shown(p.ptr()));
    }
    error
}

pub extern "C" fn _wfsopen(path: *const u16, mode: *const u16, share: i32) -> File {
    let p = wide(path);
    if mode_changes(units(mode).iter().copied()) && refused("_wfsopen", &[p.ptr()]) {
        return std::ptr::null_mut();
    }
    let file = host!("ucrtbase.dll", "_wfsopen": extern "C" fn(*const u16, *const u16, i32) -> File)(
        p.ptr(),
        mode,
        share,
    );
    if file.is_null() {
        failed::crt("_wfsopen", Asked::Open, || failed::shown(p.ptr()));
    }
    file
}


pub extern "C" fn fread(buffer: *mut u8, size: usize, count: usize, stream: File) -> usize {
    host!("ucrtbase.dll", "fread": extern "C" fn(*mut u8, usize, usize, File) -> usize)(
        buffer, size, count, stream,
    )
}

pub extern "C" fn fopen(path: *const c_char, mode: *const c_char) -> File {
    if mode_changes(widen(mode)) && refused("fopen", &[wide_ptr(&narrow_wide(path))]) {
        return std::ptr::null_mut();
    }
    let host = narrow(path);
    let file = match &host {
        Some(p) => host!("ucrtbase.dll", "_wfopen": extern "C" fn(*const u16, *const u16) -> File)(
            p.as_ptr(),
            widen(mode).as_ptr(),
        ),
        None => {
            host!("ucrtbase.dll", "fopen": extern "C" fn(*const c_char, *const c_char) -> File)(
                path, mode,
            )
        }
    };
    if file.is_null() {
        failed::crt("fopen", Asked::Open, || failed::shown_narrow(host.as_deref(), path));
    }
    file
}

pub extern "C" fn fopen_s(out: *mut File, path: *const c_char, mode: *const c_char) -> i32 {
    if mode_changes(widen(mode)) && refused("fopen_s", &[wide_ptr(&narrow_wide(path))]) {
        return no_file(out);
    }
    let host = narrow(path);
    let error = match &host {
        Some(p) => {
            host!("ucrtbase.dll", "_wfopen_s": extern "C" fn(*mut File, *const u16, *const u16) -> i32)(
                out,
                p.as_ptr(),
                widen(mode).as_ptr(),
            )
        }
        None => {
            host!("ucrtbase.dll", "fopen_s": extern "C" fn(*mut File, *const c_char, *const c_char) -> i32)(
                out, path, mode,
            )
        }
    };
    if error != 0 {
        failed::returned("fopen_s", error, || failed::shown_narrow(host.as_deref(), path));
    }
    error
}

pub extern "C" fn _open(path: *const c_char, flags: i32, mode: i32) -> i32 {
    if low_changes(flags) && refused("_open", &[wide_ptr(&narrow_wide(path))]) {
        return -1;
    }
    let host = narrow(path);
    let file = match &host {
        Some(p) => host!("ucrtbase.dll", "_wopen": extern "C" fn(*const u16, i32, i32) -> i32)(
            p.as_ptr(),
            flags,
            mode,
        ),
        None => host!("ucrtbase.dll", "_open": extern "C" fn(*const c_char, i32, i32) -> i32)(
            path, flags, mode,
        ),
    };
    if file == -1 {
        failed::crt("_open", Asked::Open, || failed::shown_narrow(host.as_deref(), path));
    }
    file
}

pub extern "C" fn _wopen(path: *const u16, flags: i32, mode: i32) -> i32 {
    let p = wide(path);
    if low_changes(flags) && refused("_wopen", &[p.ptr()]) {
        return -1;
    }
    let file = host!("ucrtbase.dll", "_wopen": extern "C" fn(*const u16, i32, i32) -> i32)(
        p.ptr(),
        flags,
        mode,
    );
    if file == -1 {
        failed::crt("_wopen", Asked::Open, || failed::shown(p.ptr()));
    }
    file
}

pub extern "C" fn _wstat64(path: *const u16, stat: *mut c_void) -> i32 {
    let p = wide(path);
    let result = host!("ucrtbase.dll", "_wstat64": extern "C" fn(*const u16, *mut c_void) -> i32)(p.ptr(), stat);
    if result != 0 {
        failed::crt("_wstat64", Asked::Attributes, || failed::shown(p.ptr()));
    }
    result
}

pub extern "C" fn _stat64i32(path: *const c_char, stat: *mut c_void) -> i32 {
    let host = narrow(path);
    let result = match &host {
        Some(p) => {
            host!("ucrtbase.dll", "_wstat64i32": extern "C" fn(*const u16, *mut c_void) -> i32)(
                p.as_ptr(),
                stat,
            )
        }
        None => {
            host!("ucrtbase.dll", "_stat64i32": extern "C" fn(*const c_char, *mut c_void) -> i32)(
                path, stat,
            )
        }
    };
    if result != 0 {
        failed::crt("_stat64i32", Asked::Attributes, || failed::shown_narrow(host.as_deref(), path));
    }
    result
}

pub extern "C" fn remove(path: *const c_char) -> i32 {
    if refused("remove", &[wide_ptr(&narrow_wide(path))]) {
        return -1;
    }
    match narrow(path) {
        Some(p) => host!("ucrtbase.dll", "_wremove": extern "C" fn(*const u16) -> i32)(p.as_ptr()),
        None => host!("ucrtbase.dll", "remove": extern "C" fn(*const c_char) -> i32)(path),
    }
}

pub extern "C" fn _wchmod(path: *const u16, mode: i32) -> i32 {
    let p = wide(path);
    if refused("_wchmod", &[p.ptr()]) {
        return -1;
    }
    host!("ucrtbase.dll", "_wchmod": extern "C" fn(*const u16, i32) -> i32)(p.ptr(), mode)
}

pub extern "C" fn _wutime64(path: *const u16, times: *mut c_void) -> i32 {
    let p = wide(path);
    if refused("_wutime64", &[p.ptr()]) {
        return -1;
    }
    host!("ucrtbase.dll", "_wutime64": extern "C" fn(*const u16, *mut c_void) -> i32)(
        p.ptr(),
        times,
    )
}

pub(super) const FIOPEN: &str = "?_Fiopen@std@@YAPEAU_iobuf@@PEBDHH@Z";
pub(super) const FIOPEN_WIDE: &str = "?_Fiopen@std@@YAPEAU_iobuf@@PEB_WHH@Z";

pub(super) extern "C" fn fiopen_wide(path: *const u16, mode: i32, protection: i32) -> File {
    let p = wide(path);
    if stream_changes(mode) && refused("std::_Fiopen", &[p.ptr()]) {
        return std::ptr::null_mut();
    }
    let file = host!("msvcp140.dll", "?_Fiopen@std@@YAPEAU_iobuf@@PEB_WHH@Z": extern "C" fn(*const u16, i32, i32) -> File)(
        p.ptr(),
        mode,
        protection,
    );
    if file.is_null() {
        failed::crt("std::_Fiopen", Asked::Open, || failed::shown(p.ptr()));
    }
    file
}

pub(super) extern "C" fn fiopen(path: *const c_char, mode: i32, protection: i32) -> File {
    if stream_changes(mode) && refused("std::_Fiopen", &[wide_ptr(&narrow_wide(path))]) {
        return std::ptr::null_mut();
    }
    let host = narrow(path);
    let file = match &host {
        Some(p) => {
            host!("msvcp140.dll", "?_Fiopen@std@@YAPEAU_iobuf@@PEB_WHH@Z": extern "C" fn(*const u16, i32, i32) -> File)(
                p.as_ptr(),
                mode,
                protection,
            )
        }
        None => {
            host!("msvcp140.dll", "?_Fiopen@std@@YAPEAU_iobuf@@PEBDHH@Z": extern "C" fn(*const c_char, i32, i32) -> File)(
                path, mode, protection,
            )
        }
    };
    if file.is_null() {
        failed::crt("std::_Fiopen", Asked::Open, || failed::shown_narrow(host.as_deref(), path));
    }
    file
}
