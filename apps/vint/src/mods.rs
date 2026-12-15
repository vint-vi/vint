//! Native mod DLL/ASI loader and MFG Unlocker loader for `vint`.
//!
//! - `VINT_MFG_UNLOCKER=1` or `VINT_MFG_UNLOCKER_DLL=<path>`: loads MFG Unlocker (`winmm.dll`)
//!   before the D3D12 device or Streamline initializes, unlocking DLSS Frame Generation / MFG
//!   on RTX 30-series GPUs.
//! - Built-in `mods\` loader: loads every `.dll` / `.asi` in `<vint-root>\mods`, `<exe-dir>\mods`,
//!   and `%LOCALAPPDATA%\vint\mods` (deduplicated by filename). Set `VINT_NO_MODS=1` to disable.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[cfg(windows)]
fn load_library(path: &Path) -> Result<(), u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: NUL-terminated UTF-16 path.
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() {
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn load_library(_path: &Path) -> Result<(), u32> {
    Err(0)
}

/// `VINT_ULTRAWIDE_DLL`: the community ultrawide mod (wider output sizes, field of view and HUD for them), loaded
/// here and not as a `dxgi.dll` beside the exe: its patcher takes the first large program image it finds and gives
/// up when it is not the title's; as a `dxgi.dll` it starts before the title is mapped and finds the AMD driver's
/// DLL instead. Loaded now, with the title mapped and none of its code run, it finds it; the wait gives its patcher
/// thread time to finish. The size comes from its own options file (`uw-options.ini`, the launcher writes it).
pub fn load_ultrawide() {
    let Some(path) = std::env::var_os("VINT_ULTRAWIDE_DLL").filter(|p| !p.is_empty()) else {
        return;
    };
    let path = Path::new(&path);
    if let Err(code) = load_library(path) {
        tracing::warn!(path = %path.display(), error = %std::io::Error::from_raw_os_error(code as i32), "ultrawide mod did not load");
        return;
    }
    tracing::info!(path = %path.display(), "ultrawide mod loaded");
    std::thread::sleep(std::time::Duration::from_millis(1500));
}

fn find_mfg_dll() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("VINT_MFG_UNLOCKER_DLL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        return Some(explicit);
    }
    let enabled = std::env::var("VINT_MFG_UNLOCKER").is_ok_and(|v| v.trim() == "1");
    if !enabled {
        return None;
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(bin_dir) = exe.parent()
    {
        candidates.push(bin_dir.join("mfg").join("winmm.dll"));
        if let Some(root) = bin_dir.parent() {
            candidates.push(root.join("mfg").join("winmm.dll"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        candidates.push(local.join("vint").join("mfg").join("winmm.dll"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Loads MFG Unlocker before D3D12 / Streamline initialization when requested.
pub fn load_mfg() {
    let Some(dll) = find_mfg_dll() else {
        if std::env::var("VINT_MFG_UNLOCKER").is_ok_and(|v| v.trim() == "1") {
            tracing::warn!(
                "VINT_MFG_UNLOCKER=1 set, but winmm.dll was not found in mfg\\ or %LOCALAPPDATA%\\vint\\mfg\\"
            );
        }
        return;
    };
    match load_library(&dll) {
        Ok(()) => {
            tracing::info!(path = %dll.display(), "MFG Unlocker loaded (Backspace opens its menu)");
            eprintln!(
                "MFG Unlocker loaded ({}). Backspace opens its menu.",
                dll.display()
            );
        }
        Err(code) => {
            tracing::warn!(path = %dll.display(), error = code, "MFG Unlocker failed to load");
            eprintln!("MFG Unlocker did not load (Windows error {code}): running without it.");
        }
    }
}

/// Loads `.dll` and `.asi` mods from `<vint-root>\mods`, `<exe-dir>\mods`, and `%LOCALAPPDATA%\vint\mods`.
pub fn load_mods() {
    if std::env::var("VINT_NO_MODS").is_ok_and(|v| v.trim() == "1") {
        return;
    }
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(bin_dir) = exe.parent()
    {
        if let Some(root) = bin_dir.parent() {
            dirs.push(root.join("mods"));
        }
        dirs.push(bin_dir.join("mods"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        dirs.push(local.join("vint").join("mods"));
    }

    let mut seen_names: HashSet<String> = HashSet::new();
    let mut dlls: Vec<PathBuf> = Vec::new();

    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        // A plugin host here (ViceHook.dll, for Kerosene) loads this folder's .asi plugins itself:
        // loading them too would run each twice.
        let host_owns_asi = dir.join("ViceHook.dll").is_file();
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("dll")
                            || (ext.eq_ignore_ascii_case("asi") && !host_owns_asi)
                    })
            })
            .collect();
        found.sort();
        for path in found {
            if let Some(file_name) = path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                && seen_names.insert(file_name)
            {
                dlls.push(path);
            }
        }
    }

    for dll in dlls {
        let name = dll
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match load_library(&dll) {
            Ok(()) => {
                tracing::info!(mod_name = %name, path = %dll.display(), "mod loaded");
                eprintln!("Mod {name} loaded ({}).", dll.display());
            }
            Err(code) => {
                tracing::warn!(mod_name = %name, path = %dll.display(), error = code, "mod failed to load");
                eprintln!("Mod {name} did not load (Windows error {code}): running without it.");
            }
        }
    }
}
