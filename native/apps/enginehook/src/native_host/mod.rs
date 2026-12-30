//! The native host surface of the boot shell: the title's drive mounts and the
//! host-served libraries.
//!
//! Win32-native helpers only, never `enginehook_hle`. There is no graphics here:
//! EngineHook's seams live in `enginehook-adapter`.

pub mod modules;

/// The console memory library the title imports. Its graphics/memory
/// calls are answered at the engine decision (enginehook seams); only its
/// general-purpose CPU pair is served here (`modules::cpu_alloc_export`).
pub const TITLE_MEMORY_DLL: &str = "xmem.dll";

/// Whether the boot must not look for `dll` in the package: the graphics
/// system DLLs (`xmem`, `d3d12_xs`, `xcrdapi`: the enginehook seams replace
/// their calls at the engine decision), the console's FidelityFX loader (the
/// seam `upscale/fsr4` replaces the thunks of its four imports at every start)
/// and the libraries this host serves itself (`xg_xs`, `XboxBvhBuilder`).
pub fn not_a_package_dll(dll: &str) -> bool {
    [TITLE_MEMORY_DLL, "d3d12_xs.dll", "xcrdapi.dll", "amd_fidelityfx_loader_xbox.dll"]
        .iter()
        .any(|system| dll.eq_ignore_ascii_case(system))
        || modules::xg::serves(dll)
        || modules::xbvh::serves(dll)
}

/// The import resolver the title binds through: the host-served exports
/// first, then `inner` (the boot shell's resolver). Only DLLs this host
/// serves are answered here; every other name goes to `inner` unchanged.
pub struct HostExports<'a> {
    pub inner: &'a dyn enginehook_loader::ImportResolver,
}

/// Whether `dll!name` is in the graphics/memory scope, where no HLE is
/// bound: the console graphics libraries, the console memory library,
/// DirectStorage, the PC graphics DLLs (the title imports none; the backend
/// owns D3D12/DXGI) and the memory-management API (`VirtualAlloc` family,
/// mapped views), which belongs to the real PC DLL and never to `enginehook_hle`.
/// Parked scopes (audio, input, saves, online, system) are not listed.
pub fn graphics_scope(dll: &str, name: &str) -> bool {
    const GRAPHICS_DLLS: &[&str] = &[
        TITLE_MEMORY_DLL,
        "d3d12_xs.dll",
        "xcrdapi.dll",
        "xg_xs.dll",
        "xboxbvhbuilder.dll",
        "d3d12.dll",
        "d3d12core.dll",
        "d3d11.dll",
        "dxgi.dll",
        "dstorage.dll",
        "dstoragecore.dll",
    ];
    let dll = dll.to_ascii_lowercase();
    GRAPHICS_DLLS.contains(&dll.as_str())
        || dll.starts_with("amd_fidelityfx_")
        || ["Virtual", "MapViewOf", "UnmapViewOf", "NtAllocateVirtual", "NtMapView"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

impl enginehook_loader::ImportResolver for HostExports<'_> {
    fn resolve(&self, dll: &str, symbol: &enginehook_pe::ImportSymbol) -> enginehook_loader::Resolution {
        if let enginehook_pe::ImportSymbol::Name { name, .. } = symbol
            && let Some(address) =
                modules::xg::export(dll, name)
                    .or_else(|| modules::xbvh::export(dll, name))
                    .or_else(|| modules::d3d12_pure::export(dll, name))
                    .or_else(|| modules::cpu_alloc_export::export(dll, name))
        {
            return enginehook_loader::Resolution::Found {
                address: enginehook_telemetry::hitch::import(name, address),
                provenance: enginehook_loader::Provenance::Host,
            };
        }
        let found = self.inner.resolve(dll, symbol);
        // Nothing in this scope may come from `enginehook_hle`
        // (the boot shell's resolver); a name it did not serve natively stays
        // unresolved and stops by name when called.
        if graphics_scope(dll, &symbol.to_string())
            && !matches!(
                found,
                enginehook_loader::Resolution::Found {
                    provenance: enginehook_loader::Provenance::Host,
                    ..
                }
            )
        {
            return enginehook_loader::Resolution::Missing;
        }
        found
    }

    fn stops_by_name(&self, dll: &str, symbol: &enginehook_pe::ImportSymbol) -> bool {
        graphics_scope(dll, &symbol.to_string())
    }
}

use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone)]
struct TitleDrive {
    letter: u16,
    root: Vec<u16>,
}

static TITLE_DRIVES: Mutex<Vec<TitleDrive>> = Mutex::new(Vec::new());

/// Mounts the title's `G:` (install) and `T:` (temp) drives and hands the
/// DirectStorage seam the same path resolver the file layer uses.
pub fn mount_title_drives(install: PathBuf, temp: PathBuf) {
    mount_title_drive('G', install);
    mount_title_drive('T', temp);
    enginehook_adapter::dstorage::set_path_resolver(resolve_title_wide_path);
}

/// Maps a virtual title drive (`G:` for the package directory, `T:` for the
/// per-user temp directory) to a host directory, so the native DStorage file
/// COM resolves virtual paths without creating host drive letters or calling
/// the HLE files module. The root is made absolute and stored as UTF-16.
pub fn mount_title_drive(letter: char, root: PathBuf) {
    use std::os::windows::ffi::OsStrExt;
    let letter = letter.to_ascii_uppercase();
    if !letter.is_ascii_alphabetic() {
        return;
    }
    let root = if root.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        root
    };
    let root = std::path::absolute(&root).unwrap_or(root);
    let mut wide: Vec<u16> = root.as_os_str().encode_wide().collect();
    let slash = b'\\' as u16;
    let fslash = b'/' as u16;
    while wide.len() > 3 && matches!(wide.last(), Some(&c) if c == slash || c == fslash) {
        wide.pop();
    }
    let mut drives = TITLE_DRIVES.lock().unwrap_or_else(|e| e.into_inner());
    drives.retain(|drive| drive.letter != letter as u16);
    drives.push(TitleDrive {
        letter: letter as u16,
        root: wide,
    });
    tracing::info!(
        drive = %letter,
        root = %root.display(),
        "native title virtual drive mapped to a host directory"
    );
}

/// Resolves a wide engine path (`G:`, `T:`, `\\?\G:`, `\??\G:`, either slash,
/// with `.`/`..` normalization and long/verbatim roots) to a normal absolute
/// host wide path with a trailing NUL. Returns `None` for an unmounted,
/// malformed or root-escaping path: there is no host fallback.
pub(crate) fn resolve_title_wide_path(path: &[u16]) -> Option<Vec<u16>> {
    let input = path.strip_suffix(&[0]).unwrap_or(path);
    if input.is_empty() || input.contains(&0) {
        return None;
    }
    let backslash = b'\\' as u16;
    let fslash = b'/' as u16;
    let mut normalized: Vec<u16> = input
        .iter()
        .map(|&c| if c == fslash { backslash } else { c })
        .collect();
    let question = b'?' as u16;
    if normalized.starts_with(&[backslash, backslash, question, backslash]) {
        normalized.drain(..4);
    } else if normalized.starts_with(&[backslash, question, question, backslash]) {
        normalized.drain(..4);
    }
    if normalized.len() < 2 || normalized[1] != b':' as u16 {
        return None;
    }
    let letter = if (b'a' as u16..=b'z' as u16).contains(&normalized[0]) {
        normalized[0] - 32
    } else {
        normalized[0]
    };
    if !(b'A' as u16..=b'Z' as u16).contains(&letter) {
        return None;
    }
    let drive = {
        let drives = TITLE_DRIVES.lock().unwrap_or_else(|e| e.into_inner());
        drives
            .iter()
            .find(|drive| drive.letter == letter)
            .map(|drive| drive.root.clone())?
    };
    let tail = &normalized[2..];
    let dot = b'.' as u16;
    let mut parts: Vec<&[u16]> = Vec::new();
    for part in tail.split(|&c| c == backslash) {
        if part.is_empty() {
            continue;
        }
        if part.len() == 1 && part[0] == dot {
            continue;
        }
        if part.len() == 2 && part[0] == dot && part[1] == dot {
            if parts.pop().is_none() {
                return None;
            }
            continue;
        }
        parts.push(part);
    }
    let trailing = tail.last() == Some(&backslash) && !parts.is_empty();
    let root_verbatim = drive.starts_with(&[backslash, backslash, question, backslash]);
    let root_unc = !root_verbatim && drive.starts_with(&[backslash, backslash]);
    let tail_units: usize = parts.iter().map(|part| part.len() + 1).sum();
    let need_verbatim = drive.len() + tail_units >= 248;
    let mut out: Vec<u16> = Vec::with_capacity(drive.len() + tail_units + 8);
    if root_verbatim {
        out.extend_from_slice(&drive);
    } else if root_unc {
        if need_verbatim {
            out.extend_from_slice(&[backslash, backslash, question, backslash]);
            out.extend("UNC\\".encode_utf16());
            out.extend_from_slice(&drive[2..]);
        } else {
            out.extend_from_slice(&drive);
        }
    } else if need_verbatim {
        out.extend_from_slice(&[backslash, backslash, question, backslash]);
        out.extend_from_slice(&drive);
    } else {
        out.extend_from_slice(&drive);
    }
    for part in &parts {
        if !out.last().is_some_and(|&c| c == backslash) {
            out.push(backslash);
        }
        out.extend_from_slice(part);
    }
    if trailing && !out.last().is_some_and(|&c| c == backslash) {
        out.push(backslash);
    }
    out.push(0);
    Some(out)
}

#[cfg(test)]
mod scope_tests;
