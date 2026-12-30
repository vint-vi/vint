use super::*;

pub extern "system" fn GetDriveTypeW(root: *const u16) -> u32 {
    let mut p = wide(root);
    host_volume_root(&mut p.1);
    host!("kernel32.dll", "GetDriveTypeW": extern "system" fn(*const u16) -> u32)(p.ptr())
}

pub extern "system" fn GetDriveTypeA(root: *const c_char) -> u32 {
    let mut p = narrow(root);
    host_volume_root(&mut p);
    match p {
        Some(p) => host!("kernel32.dll", "GetDriveTypeW": extern "system" fn(*const u16) -> u32)(p.as_ptr()),
        None => host!("kernel32.dll", "GetDriveTypeA": extern "system" fn(*const c_char) -> u32)(root),
    }
}

pub extern "system" fn GetVolumeInformationW(
    root: *const u16,
    name: *mut u16,
    name_size: u32,
    serial: *mut u32,
    max_component: *mut u32,
    flags: *mut u32,
    file_system: *mut u16,
    file_system_size: u32,
) -> i32 {
    let mut p = wide(root);
    host_volume_root(&mut p.1);
    host!("kernel32.dll", "GetVolumeInformationW": extern "system" fn(*const u16, *mut u16, u32, *mut u32, *mut u32, *mut u32, *mut u16, u32) -> i32)(
        p.ptr(),
        name,
        name_size,
        serial,
        max_component,
        flags,
        file_system,
        file_system_size,
    )
}

pub extern "system" fn GetVolumeInformationA(
    root: *const c_char,
    name: *mut c_char,
    name_size: u32,
    serial: *mut u32,
    max_component: *mut u32,
    flags: *mut u32,
    file_system: *mut c_char,
    file_system_size: u32,
) -> i32 {
    let mut p = narrow_host(root);
    if let Some(host) = &mut p
        && let [letter, b':', sep, ..] = host[..]
        && (sep == b'\\' || sep == b'/')
    {
        *host = vec![letter, b':', sep, 0];
    }
    host!("kernel32.dll", "GetVolumeInformationA": extern "system" fn(*const c_char, *mut c_char, u32, *mut u32, *mut u32, *mut u32, *mut c_char, u32) -> i32)(
        narrow_ptr(&p, root),
        name,
        name_size,
        serial,
        max_component,
        flags,
        file_system,
        file_system_size,
    )
}

pub extern "system" fn GetVolumePathNameW(path: *const u16, out: *mut u16, len: u32) -> i32 {
    let p = wide(path);
    host!("kernel32.dll", "GetVolumePathNameW": extern "system" fn(*const u16, *mut u16, u32) -> i32)(
        p.ptr(),
        out,
        len,
    )
}

pub extern "system" fn GetVolumePathNameA(path: *const c_char, out: *mut c_char, len: u32) -> i32 {
    let p = narrow_host(path);
    host!("kernel32.dll", "GetVolumePathNameA": extern "system" fn(*const c_char, *mut c_char, u32) -> i32)(
        narrow_ptr(&p, path),
        out,
        len,
    )
}

pub extern "system" fn GetTempFileNameW(
    path: *const u16,
    prefix: *const u16,
    unique: u32,
    out: *mut u16,
) -> u32 {
    let p = wide(path);
    // Without a number of the caller's own the host makes the file.
    if unique == 0 && refused("GetTempFileNameW", &[p.ptr()]) {
        return 0;
    }
    host!("kernel32.dll", "GetTempFileNameW": extern "system" fn(*const u16, *const u16, u32, *mut u16) -> u32)(
        p.ptr(),
        prefix,
        unique,
        out,
    )
}

pub extern "system" fn SearchPathW(
    folders: *const u16,
    file: *const u16,
    extension: *const u16,
    len: u32,
    out: *mut u16,
    file_part: *mut *mut u16,
) -> u32 {
    let (folders, file) = (wide(folders), wide(file));
    host!("kernel32.dll", "SearchPathW": extern "system" fn(*const u16, *const u16, *const u16, u32, *mut u16, *mut *mut u16) -> u32)(
        folders.ptr(),
        file.ptr(),
        extension,
        len,
        out,
        file_part,
    )
}

pub extern "system" fn SearchPathA(
    folders: *const c_char,
    file: *const c_char,
    extension: *const c_char,
    len: u32,
    out: *mut c_char,
    file_part: *mut *mut c_char,
) -> u32 {
    let (f, n) = (narrow_host(folders), narrow_host(file));
    host!("kernel32.dll", "SearchPathA": extern "system" fn(*const c_char, *const c_char, *const c_char, u32, *mut c_char, *mut *mut c_char) -> u32)(
        narrow_ptr(&f, folders),
        narrow_ptr(&n, file),
        extension,
        len,
        out,
        file_part,
    )
}
