use super::*;

pub extern "system" fn LoadLibraryExA(
    name: *const u8,
    file: *mut c_void,
    flags: u32,
) -> *mut c_void {
    if name.is_null() {
        return host::load_null_library(file, flags);
    }
    match find_module(&narrow(name), Ask::library(flags)) {
        ModuleLookup::Resolved(handle) => handle,
        ModuleLookup::Host(dll) => host::load_system_library(&dll, file, flags),
    }
}

pub extern "system" fn LoadLibraryExW(
    name: *const u16,
    file: *mut c_void,
    flags: u32,
) -> *mut c_void {
    if name.is_null() {
        return host::load_null_library(file, flags);
    }
    match find_module(&wide(name), Ask::library(flags)) {
        ModuleLookup::Resolved(handle) => handle,
        ModuleLookup::Host(dll) => host::load_system_library(&dll, file, flags),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Ask {
    Probe,
    Load,
    Data(u32),
}

impl Ask {
    /// DONT_RESOLVE_DLL_REFERENCES, LOAD_LIBRARY_AS_DATAFILE,
    /// LOAD_LIBRARY_AS_IMAGE_RESOURCE, LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE:
    /// the title wants the file's resources, not code, so the host may map it.
    pub(super) fn library(flags: u32) -> Ask {
        if flags & (0x1 | 0x2 | 0x20 | 0x40) == 0 {
            Ask::Load
        } else {
            Ask::Data(flags)
        }
    }
}

pub extern "system" fn LoadLibraryA(name: *const u8) -> *mut c_void {
    LoadLibraryExA(name, std::ptr::null_mut(), 0)
}

pub extern "system" fn LoadLibraryW(name: *const u16) -> *mut c_void {
    LoadLibraryExW(name, std::ptr::null_mut(), 0)
}

pub extern "system" fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void {
    let module = if module.is_null() {
        runtime::main_image().unwrap_or(0) as *mut c_void
    } else {
        module
    };
    let Some(m) = registry().iter().find(|m| handle(m) == module) else {
        if let Some(ours) = host_override(module, name) {
            return ours;
        }
        return host::get_proc_address(module, name);
    };
    if (name as usize) < 0x1_0000 {
        tracing::warn!(
            module = m.name,
            ordinal = name as usize,
            "GetProcAddress by ordinal"
        );
        return std::ptr::null_mut();
    }
    let name = unsafe { CStr::from_ptr(name.cast()) }.to_string_lossy();
    match m.exports.iter().find(|e| e.name == name) {
        Some(e) => e.address as *mut c_void,
        None => {
            tracing::warn!(module = m.name, %name, "GetProcAddress: not implemented");
            std::ptr::null_mut()
        }
    }
}

pub(super) fn host_override(module: *mut c_void, name: *const u8) -> Option<*mut c_void> {
    if module.is_null() || runtime::image_path(module as usize).is_some() {
        return None;
    }
    let symbol = if (name as usize) < 0x1_0000 {
        format!("#{}", name as usize)
    } else {
        narrow(name)
    };
    let mut path = [0u16; 260];
    let len = host::get_module_file_name_w(module, path.as_mut_ptr(), path.len() as u32) as usize;
    let path = String::from_utf16_lossy(&path[..len.min(path.len())]);
    let file = path.rsplit('\\').next()?;
    let api_sets = HOST_API_SETS
        .iter()
        .filter(|(host, _)| host.eq_ignore_ascii_case(file))
        .flat_map(|(_, sets)| sets.iter().copied());
    std::iter::once(file)
        .chain(api_sets)
        .find_map(|dll| crate::registry::lookup(dll, &symbol))
        .map(|address| address as *mut c_void)
}

pub(super) const HOST_API_SETS: &[(&str, &[&str])] = &[(
    "user32.dll",
    &["ext-ms-win-rtcore-ntuser-window-l1-1-0.dll"],
)];

pub extern "system" fn FreeLibrary(module: *mut c_void) -> i32 {
    if registry().iter().any(|m| handle(m) == module)
        || runtime::image_path(module as usize).is_some()
    {
        return 1;
    }
    host::free_library(module)
}
