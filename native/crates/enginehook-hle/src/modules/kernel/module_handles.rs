use super::*;

pub extern "system" fn GetModuleHandleW(name: *const u16) -> *mut c_void {
    if name.is_null() {
        return runtime::main_image().unwrap_or(0) as *mut c_void;
    }
    match find_module(&wide(name), Ask::Probe) {
        ModuleLookup::Resolved(handle) => handle,
        ModuleLookup::Host(dll) => host::get_system_module_handle(&dll),
    }
}

pub extern "system" fn GetModuleHandleA(name: *const u8) -> *mut c_void {
    if name.is_null() {
        return runtime::main_image().unwrap_or(0) as *mut c_void;
    }
    match find_module(&narrow(name), Ask::Probe) {
        ModuleLookup::Resolved(handle) => handle,
        ModuleLookup::Host(dll) => host::get_system_module_handle(&dll),
    }
}

/// GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: `name` is an address inside the
/// module. Title images are mapped by our loader, so the host cannot find them
/// by address; ours answers first.
pub(super) const FROM_ADDRESS: u32 = 4;

pub(super) fn title_module(flags: u32, name: Option<String>, address: usize) -> Option<*mut c_void> {
    if flags & FROM_ADDRESS != 0 {
        return runtime::image_containing(address).map(|base| base as *mut c_void);
    }
    match name {
        None => runtime::main_image().map(|base| base as *mut c_void),
        Some(name) => match find_module(&name, Ask::Probe) {
            ModuleLookup::Resolved(handle) => Some(handle),
            ModuleLookup::Host(dll) => Some(host::get_system_module_handle(&dll)),
        },
    }
}

pub(super) fn give_module(out: *mut *mut c_void, module: *mut c_void) -> i32 {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if out.is_null() {
        tracing::debug!("GetModuleHandleEx: null output pointer");
        host::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    unsafe { out.write(module) };
    1
}

pub extern "system" fn GetModuleHandleExW(
    flags: u32,
    name: *const u16,
    out: *mut *mut c_void,
) -> i32 {
    let text = (flags & FROM_ADDRESS == 0 && !name.is_null()).then(|| wide(name));
    match title_module(flags, text, name as usize) {
        Some(module) => give_module(out, module),
        None => host::get_module_handle_ex_w(flags, name, out),
    }
}

pub extern "system" fn GetModuleHandleExA(
    flags: u32,
    name: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    let text = (flags & FROM_ADDRESS == 0 && !name.is_null()).then(|| narrow(name));
    match title_module(flags, text, name as usize) {
        Some(module) => give_module(out, module),
        None => host::get_module_handle_ex_a(flags, name, out),
    }
}

pub(super) fn narrow(text: *const u8) -> String {
    unsafe { CStr::from_ptr(text.cast()) }
        .to_string_lossy()
        .into_owned()
}

pub(super) fn wide(text: *const u16) -> String {
    unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
    }
}

pub extern "system" fn GetModuleFileNameW(module: *mut c_void, out: *mut u16, size: u32) -> u32 {
    let Some(path) = title_path(module) else {
        return host::get_module_file_name_w(module, out, size);
    };
    let wide: Vec<u16> = path.encode_utf16().collect();
    copy_truncated(&wide, title_buffer(out, size))
}

pub extern "system" fn GetModuleFileNameA(module: *mut c_void, out: *mut u8, size: u32) -> u32 {
    let Some(path) = title_path(module) else {
        return host::get_module_file_name_a(module, out, size);
    };
    copy_truncated(path.as_bytes(), title_buffer(out, size))
}

pub(super) fn title_buffer<'a, T>(out: *mut T, size: u32) -> &'a mut [T] {
    if out.is_null() {
        return &mut [];
    }
    unsafe { std::slice::from_raw_parts_mut(out, size as usize) }
}

/// A title image answers with the path it was loaded from: our loader maps it,
/// so the host has no file name for it.
pub(super) fn title_path(module: *mut c_void) -> Option<String> {
    let base = if module.is_null() {
        runtime::main_image()?
    } else {
        module as usize
    };
    Some(runtime::image_path(base)?.to_string_lossy().into_owned())
}

pub(super) fn copy_truncated<T: Copy + Default>(text: &[T], out: &mut [T]) -> u32 {
    let Some(room) = out.len().checked_sub(1) else {
        host::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    };
    let n = text.len().min(room);
    out[..n].copy_from_slice(&text[..n]);
    out[n] = T::default();
    if n < text.len() {
        host::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return out.len() as u32;
    }
    host::set_last_error(ERROR_SUCCESS);
    n as u32
}
