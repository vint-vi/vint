use super::*;

pub extern "system" fn DeleteFileA(path: *const c_char) -> i32 {
    let p = narrow_wide(path);
    if refused("DeleteFileA", &[wide_ptr(&p)]) {
        return 0;
    }
    host!("kernel32.dll", "DeleteFileW": extern "system" fn(*const u16) -> i32)(wide_ptr(&p))
}

pub extern "system" fn DeleteFileW(path: *const u16) -> i32 {
    let p = wide(path);
    if refused("DeleteFileW", &[p.ptr()]) {
        return 0;
    }
    host!("kernel32.dll", "DeleteFileW": extern "system" fn(*const u16) -> i32)(p.ptr())
}

pub extern "system" fn RemoveDirectoryW(path: *const u16) -> i32 {
    let p = wide(path);
    if refused("RemoveDirectoryW", &[p.ptr()]) {
        return 0;
    }
    host!("kernel32.dll", "RemoveDirectoryW": extern "system" fn(*const u16) -> i32)(p.ptr())
}

pub extern "system" fn SetFileAttributesW(path: *const u16, attributes: u32) -> i32 {
    let p = wide(path);
    if refused("SetFileAttributesW", &[p.ptr()]) {
        return 0;
    }
    host!("kernel32.dll", "SetFileAttributesW": extern "system" fn(*const u16, u32) -> i32)(
        p.ptr(),
        attributes,
    )
}

pub extern "system" fn GetFileAttributesA(path: *const c_char) -> u32 {
    let host = narrow(path);
    let result = match &host {
        Some(p) => {
            host!("kernel32.dll", "GetFileAttributesW": extern "system" fn(*const u16) -> u32)(
                p.as_ptr(),
            )
        }
        None => {
            host!("kernel32.dll", "GetFileAttributesA": extern "system" fn(*const c_char) -> u32)(
                path,
            )
        }
    };
    if result == INVALID_FILE_ATTRIBUTES {
        failed::win32("GetFileAttributesA", Asked::Attributes, || failed::shown_narrow(host.as_deref(), path));
    }
    result
}

pub extern "system" fn CreateDirectoryW(path: *const u16, security: *const c_void) -> i32 {
    let p = wide(path);
    if refused_new("CreateDirectoryW", p.ptr()) {
        return 0;
    }
    host!("kernel32.dll", "CreateDirectoryW": extern "system" fn(*const u16, *const c_void) -> i32)(
        p.ptr(),
        security,
    )
}

pub extern "system" fn GetFileAttributesExW(
    path: *const u16,
    level: i32,
    info: *mut c_void,
) -> i32 {
    let p = wide(path);
    let result = host!("kernel32.dll", "GetFileAttributesExW": extern "system" fn(*const u16, i32, *mut c_void) -> i32)(
        p.ptr(),
        level,
        info,
    );
    if result == 0 {
        failed::win32("GetFileAttributesExW", Asked::Attributes, || failed::shown(p.ptr()));
    }
    result
}

pub extern "system" fn GetFileAttributesW(path: *const u16) -> u32 {
    let p = wide(path);
    let result = host!("kernel32.dll", "GetFileAttributesW": extern "system" fn(*const u16) -> u32)(p.ptr());
    if result == INVALID_FILE_ATTRIBUTES {
        failed::win32("GetFileAttributesW", Asked::Attributes, || failed::shown(p.ptr()));
    }
    result
}

pub extern "system" fn WerRegisterFile(path: *const u16, kind: u32, flags: u32) -> i32 {
    let p = wide(path);
    host!("kernel32.dll", "WerRegisterFile": extern "system" fn(*const u16, u32, u32) -> i32)(
        p.ptr(),
        kind,
        flags,
    )
}

pub extern "system" fn GetDiskFreeSpaceExW(
    path: *const u16,
    available: *mut u64,
    total: *mut u64,
    free: *mut u64,
) -> i32 {
    let p = wide(path);
    host!("kernel32.dll", "GetDiskFreeSpaceExW": extern "system" fn(*const u16, *mut u64, *mut u64, *mut u64) -> i32)(
        p.ptr(),
        available,
        total,
        free,
    )
}

pub extern "system" fn GetDiskFreeSpaceW(
    root: *const u16,
    sectors_per_cluster: *mut u32,
    bytes_per_sector: *mut u32,
    free_clusters: *mut u32,
    clusters: *mut u32,
) -> i32 {
    let mut p = wide(root);
    host_volume_root(&mut p.1);
    host!("kernel32.dll", "GetDiskFreeSpaceW": extern "system" fn(*const u16, *mut u32, *mut u32, *mut u32, *mut u32) -> i32)(
        p.ptr(),
        sectors_per_cluster,
        bytes_per_sector,
        free_clusters,
        clusters,
    )
}

pub extern "system" fn FindFirstFileW(path: *const u16, data: *mut c_void) -> Handle {
    let p = wide(path);
    host!("kernel32.dll", "FindFirstFileW": extern "system" fn(*const u16, *mut c_void) -> Handle)(
        p.ptr(),
        data,
    )
}

pub extern "system" fn FindFirstFileExW(
    path: *const u16,
    level: i32,
    data: *mut c_void,
    search: i32,
    filter: *mut c_void,
    flags: u32,
) -> Handle {
    let p = wide(path);
    host!("kernel32.dll", "FindFirstFileExW": extern "system" fn(*const u16, i32, *mut c_void, i32, *mut c_void, u32) -> Handle)(
        p.ptr(),
        level,
        data,
        search,
        filter,
        flags,
    )
}

pub extern "system" fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32 {
    let (from, to) = (wide(from), wide(to));
    if refused("MoveFileExW", &[from.ptr(), to.ptr()]) {
        return 0;
    }
    host!("kernel32.dll", "MoveFileExW": extern "system" fn(*const u16, *const u16, u32) -> i32)(
        from.ptr(),
        to.ptr(),
        flags,
    )
}

pub extern "system" fn SetCurrentDirectoryA(path: *const c_char) -> i32 {
    match narrow(path) {
        Some(p) => {
            host!("kernel32.dll", "SetCurrentDirectoryW": extern "system" fn(*const u16) -> i32)(
                p.as_ptr(),
            )
        }
        None => {
            host!("kernel32.dll", "SetCurrentDirectoryA": extern "system" fn(*const c_char) -> i32)(
                path,
            )
        }
    }
}

pub(super) fn narrow_wide(path: *const c_char) -> Option<Vec<u16>> {
    if path.is_null() {
        return None;
    }
    narrow(path).or_else(|| {
        let bytes = unsafe { CStr::from_ptr(path) }.to_bytes_with_nul();
        let len = i32::try_from(bytes.len()).ok()?;
        unsafe {
            let n = MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0);
            let mut wide = vec![0u16; usize::try_from(n).ok()?];
            MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), n);
            Some(wide)
        }
    })
}

pub(super) fn wide_ptr(path: &Option<Vec<u16>>) -> *const u16 {
    path.as_ref().map_or(std::ptr::null(), |p| p.as_ptr())
}

pub(super) fn narrow_host(path: *const c_char) -> Option<Vec<u8>> {
    use windows_sys::Win32::Globalization::WideCharToMultiByte;
    let wide = narrow(path)?;
    let len = i32::try_from(wide.len()).ok()?;
    unsafe {
        let n = WideCharToMultiByte(CP_ACP, 0, wide.as_ptr(), len, std::ptr::null_mut(), 0, std::ptr::null(), std::ptr::null_mut());
        let mut out = vec![0u8; usize::try_from(n).ok()?];
        WideCharToMultiByte(CP_ACP, 0, wide.as_ptr(), len, out.as_mut_ptr(), n, std::ptr::null(), std::ptr::null_mut());
        Some(out)
    }
}

pub(super) fn narrow_ptr(host: &Option<Vec<u8>>, title: *const c_char) -> *const c_char {
    host.as_ref().map_or(title, |p| p.as_ptr().cast())
}

pub(super) fn host_volume_root(path: &mut Option<Vec<u16>>) {
    if let Some(host) = path
        && let [letter, colon, sep, ..] = host[..]
        && colon == u16::from(b':')
        && SEPARATORS.contains(&sep)
    {
        *host = vec![letter, colon, sep, 0];
    }
}

pub extern "system" fn SetCurrentDirectoryW(path: *const u16) -> i32 {
    let p = wide(path);
    host!("kernel32.dll", "SetCurrentDirectoryW": extern "system" fn(*const u16) -> i32)(p.ptr())
}

pub extern "system" fn CreateDirectoryA(path: *const c_char, security: *const c_void) -> i32 {
    let p = narrow_wide(path);
    if refused_new("CreateDirectoryA", wide_ptr(&p)) {
        return 0;
    }
    host!("kernel32.dll", "CreateDirectoryW": extern "system" fn(*const u16, *const c_void) -> i32)(
        wide_ptr(&p),
        security,
    )
}

pub extern "system" fn CreateDirectoryExW(
    template: *const u16,
    path: *const u16,
    security: *const c_void,
) -> i32 {
    let (template, path) = (wide(template), wide(path));
    if refused_new("CreateDirectoryExW", path.ptr()) {
        return 0;
    }
    host!("kernel32.dll", "CreateDirectoryExW": extern "system" fn(*const u16, *const u16, *const c_void) -> i32)(
        template.ptr(),
        path.ptr(),
        security,
    )
}

pub extern "system" fn CreateDirectoryExA(
    template: *const c_char,
    path: *const c_char,
    security: *const c_void,
) -> i32 {
    let (template, path) = (narrow_wide(template), narrow_wide(path));
    if refused_new("CreateDirectoryExA", wide_ptr(&path)) {
        return 0;
    }
    host!("kernel32.dll", "CreateDirectoryExW": extern "system" fn(*const u16, *const u16, *const c_void) -> i32)(
        wide_ptr(&template),
        wide_ptr(&path),
        security,
    )
}

pub extern "system" fn RemoveDirectoryA(path: *const c_char) -> i32 {
    let p = narrow_wide(path);
    if refused("RemoveDirectoryA", &[wide_ptr(&p)]) {
        return 0;
    }
    host!("kernel32.dll", "RemoveDirectoryW": extern "system" fn(*const u16) -> i32)(wide_ptr(&p))
}

pub extern "system" fn SetFileAttributesA(path: *const c_char, attributes: u32) -> i32 {
    let p = narrow_wide(path);
    if refused("SetFileAttributesA", &[wide_ptr(&p)]) {
        return 0;
    }
    host!("kernel32.dll", "SetFileAttributesW": extern "system" fn(*const u16, u32) -> i32)(
        wide_ptr(&p),
        attributes,
    )
}

pub extern "system" fn GetFileAttributesExA(
    path: *const c_char,
    level: i32,
    info: *mut c_void,
) -> i32 {
    let p = narrow_wide(path);
    let result = host!("kernel32.dll", "GetFileAttributesExW": extern "system" fn(*const u16, i32, *mut c_void) -> i32)(
        wide_ptr(&p),
        level,
        info,
    );
    if result == 0 {
        failed::win32("GetFileAttributesExA", Asked::Attributes, || failed::shown(wide_ptr(&p)));
    }
    result
}

pub extern "system" fn GetDiskFreeSpaceExA(
    path: *const c_char,
    available: *mut u64,
    total: *mut u64,
    free: *mut u64,
) -> i32 {
    let p = narrow_wide(path);
    host!("kernel32.dll", "GetDiskFreeSpaceExW": extern "system" fn(*const u16, *mut u64, *mut u64, *mut u64) -> i32)(
        wide_ptr(&p),
        available,
        total,
        free,
    )
}

pub extern "system" fn GetDiskFreeSpaceA(
    root: *const c_char,
    sectors_per_cluster: *mut u32,
    bytes_per_sector: *mut u32,
    free_clusters: *mut u32,
    clusters: *mut u32,
) -> i32 {
    let mut p = narrow(root);
    host_volume_root(&mut p);
    match p {
        Some(p) => host!("kernel32.dll", "GetDiskFreeSpaceW": extern "system" fn(*const u16, *mut u32, *mut u32, *mut u32, *mut u32) -> i32)(
            p.as_ptr(),
            sectors_per_cluster,
            bytes_per_sector,
            free_clusters,
            clusters,
        ),
        None => host!("kernel32.dll", "GetDiskFreeSpaceA": extern "system" fn(*const c_char, *mut u32, *mut u32, *mut u32, *mut u32) -> i32)(
            root,
            sectors_per_cluster,
            bytes_per_sector,
            free_clusters,
            clusters,
        ),
    }
}
