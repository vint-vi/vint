use super::*;

/// A pseudo module's handle is the address of its `HleModule`: unique, stable
/// for the process lifetime, and never a real image base the host would accept.
pub(super) fn handle(m: &HleModule) -> *mut c_void {
    m as *const HleModule as *mut c_void
}

pub(super) enum ModuleLookup {
    Resolved(*mut c_void),
    Host(String),
}

pub(super) fn system32_dir() -> Option<String> {
    static DIR: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let name: Vec<u16> = "kernel32.dll".encode_utf16().chain([0]).collect();
        let module = host::get_module_handle_w(name.as_ptr());
        if module.is_null() {
            tracing::warn!("GetModuleHandleW(kernel32.dll) failed: no host path is allowed, bare DLL names only");
            return None;
        }
        let mut buf = [0u16; 512];
        let len = host::get_module_file_name_w(module, buf.as_mut_ptr(), buf.len() as u32) as usize;
        if len == 0 || len >= buf.len() {
            tracing::warn!(len, "GetModuleFileNameW(kernel32.dll) failed: no host path is allowed, bare DLL names only");
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len]);
        let full = full.strip_prefix(r"\\?\").unwrap_or(&full);
        let (dir, _) = full.rsplit_once('\\')?;
        Some(dir.trim_end_matches('\\').to_ascii_lowercase())
    })
    .clone()
}

/// A host DLL may be named bare or by its full System32 path, nothing else:
/// a relative or foreign path would let the title load a DLL from anywhere.
pub(super) fn is_allowed_host_path(path: &str) -> bool {
    if crate::host::is_bare_dll_name(path) {
        return true;
    }
    let trimmed = path.strip_prefix(r"\\?\").unwrap_or(path);
    if trimmed.starts_with(['\\', '/']) {
        return false;
    }
    let Some((dir, name)) = trimmed.rsplit_once(['\\', '/']) else {
        return false;
    };
    if !crate::host::is_bare_dll_name(name) {
        return false;
    }
    let normalized_dir = dir.replace('/', "\\");
    let normalized_dir = normalized_dir.trim_end_matches('\\');
    if normalized_dir
        .split('\\')
        .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return false;
    }
    system32_dir().is_some_and(|sys32| normalized_dir.eq_ignore_ascii_case(&sys32))
}

pub(super) fn find_module(path: &str, ask: Ask) -> ModuleLookup {
    let file = dll_file(path);
    match resolve(&file, ask, runtime::title_dir().as_deref()) {
        Found::Host if !is_allowed_host_path(path) => answer(path, Found::Refused),
        found => answer(&file, found),
    }
}

pub(super) fn dll_file(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    if file.contains('.') {
        file.to_owned()
    } else {
        format!("{file}.dll")
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Found {
    Module(*mut c_void),
    Host,
    NotLoaded,
    DataFile(std::path::PathBuf, u32),
    Refused,
}

/// Order matters: a title DLL first (the title's own copy wins), then images
/// already mapped, then our pseudo modules, then the host policy. A title DLL
/// that exists but is only probed is "not loaded yet", not refused, because
/// titles probe before they load.
pub(super) fn resolve(file: &str, ask: Ask, title_dir: Option<&std::path::Path>) -> Found {
    let load = ask == Ask::Load;
    if load {
        match runtime::load_title_dll(file) {
            Ok(Some(base)) => return Found::Module(base as *mut c_void),
            Ok(None) => {}
            Err(error) => {
                tracing::error!(dll = file, %error, "mapping a title DLL failed");
                host::set_last_error(ERROR_MOD_NOT_FOUND);
                return Found::Module(std::ptr::null_mut());
            }
        }
    }
    if let Some(base) = runtime::image_named(file) {
        return Found::Module(base as *mut c_void);
    }
    let host_dll = HostPolicy::default().allows(file);
    if !host_dll && let Some(m) = registry().iter().find(|m| m.serves(file)) {
        if load {
            tracing::info!(dll = file, "loaded as a pseudo module");
        }
        return Found::Module(handle(m));
    }
    if host_dll {
        return Found::Host;
    }
    let title_file = title_dir
        .map(|dir| dir.join(file))
        .filter(|path| path.is_file());
    match (ask, title_file) {
        (Ask::Probe, Some(_)) => return Found::NotLoaded,
        (Ask::Data(flags), Some(path)) => return Found::DataFile(path, flags),
        _ => {}
    }
    Found::Refused
}

pub(super) fn answer(file: &str, found: Found) -> ModuleLookup {
    match found {
        Found::Module(module) => return ModuleLookup::Resolved(module),
        Found::Host => return ModuleLookup::Host(file.to_owned()),
        Found::DataFile(path, flags) => {
            tracing::debug!(dll = file, flags, "a title DLL loaded as data by the host");
            let (path, none) = (wide_path(&path), std::ptr::null_mut());
            return ModuleLookup::Resolved(host::load_library_ex_w(path.as_ptr(), none, flags));
        }
        Found::NotLoaded => tracing::debug!(dll = file, "a title DLL not loaded yet"),
        Found::Refused => refuse(file),
    }
    host::set_last_error(ERROR_MOD_NOT_FOUND);
    ModuleLookup::Resolved(std::ptr::null_mut())
}

pub(super) fn wide_path(path: &std::path::Path) -> Vec<u16> {
    path.to_string_lossy()
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

/// Refused names, logged once each. Past 256 names every refusal is logged:
/// on this error path a missing line is worse than a repeated one.
pub(super) static REFUSED: super::seen::Seen<256> = super::seen::Seen::new(true);

pub(super) fn refuse(file: &str) {
    let file = file.to_ascii_lowercase();
    if REFUSED.first(name_key(&file)) {
        tracing::info!(dll = file, "a host DLL outside the host policy: refused");
    }
}

/// FNV-1a: a stable 64-bit key for a lowercase DLL name.
pub(super) fn name_key(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

pub(super) const ERROR_MOD_NOT_FOUND: u32 = 126;
