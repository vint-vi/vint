use super::*;

/// `CopyFile2` answers an `HRESULT`: `E_ACCESSDENIED`.
const ACCESS_DENIED: i32 = 0x8007_0005_u32 as i32;

pub extern "system" fn FindFirstFileA(path: *const c_char, data: *mut c_void) -> Handle {
    let p = narrow_host(path);
    host!("kernel32.dll", "FindFirstFileA": extern "system" fn(*const c_char, *mut c_void) -> Handle)(
        narrow_ptr(&p, path),
        data,
    )
}

pub extern "system" fn FindFirstFileExA(
    path: *const c_char,
    level: i32,
    data: *mut c_void,
    search: i32,
    filter: *mut c_void,
    flags: u32,
) -> Handle {
    let p = narrow_host(path);
    host!("kernel32.dll", "FindFirstFileExA": extern "system" fn(*const c_char, i32, *mut c_void, i32, *mut c_void, u32) -> Handle)(
        narrow_ptr(&p, path),
        level,
        data,
        search,
        filter,
        flags,
    )
}

pub extern "system" fn MoveFileW(from: *const u16, to: *const u16) -> i32 {
    let (from, to) = (wide(from), wide(to));
    if refused("MoveFileW", &[from.ptr(), to.ptr()]) {
        return 0;
    }
    host!("kernel32.dll", "MoveFileW": extern "system" fn(*const u16, *const u16) -> i32)(
        from.ptr(),
        to.ptr(),
    )
}

pub extern "system" fn MoveFileA(from: *const c_char, to: *const c_char) -> i32 {
    let (from, to) = (narrow_wide(from), narrow_wide(to));
    if refused("MoveFileA", &[wide_ptr(&from), wide_ptr(&to)]) {
        return 0;
    }
    host!("kernel32.dll", "MoveFileW": extern "system" fn(*const u16, *const u16) -> i32)(
        wide_ptr(&from),
        wide_ptr(&to),
    )
}

pub extern "system" fn MoveFileExA(from: *const c_char, to: *const c_char, flags: u32) -> i32 {
    let (from, to) = (narrow_wide(from), narrow_wide(to));
    if refused("MoveFileExA", &[wide_ptr(&from), wide_ptr(&to)]) {
        return 0;
    }
    host!("kernel32.dll", "MoveFileExW": extern "system" fn(*const u16, *const u16, u32) -> i32)(
        wide_ptr(&from),
        wide_ptr(&to),
        flags,
    )
}

pub extern "system" fn CopyFileW(from: *const u16, to: *const u16, fail_if_exists: i32) -> i32 {
    let (from, to) = (wide(from), wide(to));
    if refused("CopyFileW", &[to.ptr()]) {
        return 0;
    }
    host!("kernel32.dll", "CopyFileW": extern "system" fn(*const u16, *const u16, i32) -> i32)(
        from.ptr(),
        to.ptr(),
        fail_if_exists,
    )
}

pub extern "system" fn CopyFileA(from: *const c_char, to: *const c_char, fail_if_exists: i32) -> i32 {
    let (from, to) = (narrow_wide(from), narrow_wide(to));
    if refused("CopyFileA", &[wide_ptr(&to)]) {
        return 0;
    }
    host!("kernel32.dll", "CopyFileW": extern "system" fn(*const u16, *const u16, i32) -> i32)(
        wide_ptr(&from),
        wide_ptr(&to),
        fail_if_exists,
    )
}

pub extern "system" fn CopyFileExW(
    from: *const u16,
    to: *const u16,
    progress: *const c_void,
    data: *mut c_void,
    cancel: *mut i32,
    flags: u32,
) -> i32 {
    let (from, to) = (wide(from), wide(to));
    if refused("CopyFileExW", &[to.ptr()]) {
        return 0;
    }
    host!("kernel32.dll", "CopyFileExW": extern "system" fn(*const u16, *const u16, *const c_void, *mut c_void, *mut i32, u32) -> i32)(
        from.ptr(),
        to.ptr(),
        progress,
        data,
        cancel,
        flags,
    )
}

pub extern "system" fn CopyFileExA(
    from: *const c_char,
    to: *const c_char,
    progress: *const c_void,
    data: *mut c_void,
    cancel: *mut i32,
    flags: u32,
) -> i32 {
    let (from, to) = (narrow_wide(from), narrow_wide(to));
    if refused("CopyFileExA", &[wide_ptr(&to)]) {
        return 0;
    }
    host!("kernel32.dll", "CopyFileExW": extern "system" fn(*const u16, *const u16, *const c_void, *mut c_void, *mut i32, u32) -> i32)(
        wide_ptr(&from),
        wide_ptr(&to),
        progress,
        data,
        cancel,
        flags,
    )
}

pub extern "system" fn CopyFile2(from: *const u16, to: *const u16, params: *const c_void) -> i32 {
    let (from, to) = (wide(from), wide(to));
    if refused("CopyFile2", &[to.ptr()]) {
        return ACCESS_DENIED;
    }
    host!("kernel32.dll", "CopyFile2": extern "system" fn(*const u16, *const u16, *const c_void) -> i32)(
        from.ptr(),
        to.ptr(),
        params,
    )
}

pub extern "system" fn ReplaceFileW(
    replaced: *const u16,
    replacement: *const u16,
    backup: *const u16,
    flags: u32,
    exclude: *mut c_void,
    reserved: *mut c_void,
) -> i32 {
    let (replaced, replacement, backup) = (wide(replaced), wide(replacement), wide(backup));
    if refused("ReplaceFileW", &[replaced.ptr(), replacement.ptr(), backup.ptr()]) {
        return 0;
    }
    host!("kernel32.dll", "ReplaceFileW": extern "system" fn(*const u16, *const u16, *const u16, u32, *mut c_void, *mut c_void) -> i32)(
        replaced.ptr(),
        replacement.ptr(),
        backup.ptr(),
        flags,
        exclude,
        reserved,
    )
}

pub extern "system" fn ReplaceFileA(
    replaced: *const c_char,
    replacement: *const c_char,
    backup: *const c_char,
    flags: u32,
    exclude: *mut c_void,
    reserved: *mut c_void,
) -> i32 {
    let (replaced, replacement, backup) =
        (narrow_wide(replaced), narrow_wide(replacement), narrow_wide(backup));
    if refused("ReplaceFileA", &[wide_ptr(&replaced), wide_ptr(&replacement), wide_ptr(&backup)]) {
        return 0;
    }
    host!("kernel32.dll", "ReplaceFileW": extern "system" fn(*const u16, *const u16, *const u16, u32, *mut c_void, *mut c_void) -> i32)(
        wide_ptr(&replaced),
        wide_ptr(&replacement),
        wide_ptr(&backup),
        flags,
        exclude,
        reserved,
    )
}
