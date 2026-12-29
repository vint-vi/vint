//! Compiler training on a complete VIrage track.
//! VIrage ends the title with TerminateProcess, which skips LLVM's own exit
//! dump. Its pre-exit callback saves the counters first. `VINT_PGO_VIRAGE`
//! names the fresh private folder which receives them.

use std::io::{Error, Result, Write};
use std::path::Path;

/// Written after the counters. Without it the recording is unusable.
const PROFILE: &str = "virage.profraw";
const COMPLETE: &str = "virage.complete";

/// Saves one recording if VIrage finished its track and the counters were
/// reset in the world. `dump` writes the profile to the path it is given.
fn save(
    folder: &Path,
    exit_code: u32,
    world: Option<u64>,
    dump: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    if exit_code != 0 {
        return Err(Error::other(format!("VIrage ended with code {exit_code}")));
    }
    let world = world.ok_or_else(|| Error::other("the world was never drawn"))?;
    let path = folder.join(PROFILE);
    // Never replace an earlier recording.
    std::fs::File::create_new(&path)?;
    dump(&path)?;
    if path.metadata()?.len() == 0 {
        return Err(Error::other("LLVM wrote an empty profile"));
    }
    let mut marker = std::fs::File::create_new(folder.join(COMPLETE))?;
    writeln!(marker, "{world}")
}

#[cfg(vint_pgo_train)]
mod hook {
    use std::ffi::{CString, c_char, c_void};
    use std::io::{Error, Result};
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    unsafe extern "C" {
        fn __llvm_profile_reset_counters();
        fn __llvm_profile_set_filename(name: *const c_char);
        fn __llvm_profile_dump() -> i32;
    }

    type PreExit = unsafe extern "C" fn(u32, *mut c_void);
    type SetPreExit = unsafe extern "C" fn(Option<PreExit>, *mut c_void) -> i32;

    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    /// The present at which the counters were reset, or `u64::MAX`.
    static WORLD: AtomicU64 = AtomicU64::new(u64::MAX);

    fn dump(path: &Path) -> Result<()> {
        // LLVM expands percent escapes in file names.
        let text = path
            .to_str()
            .filter(|s| !s.contains('%'))
            .ok_or_else(|| Error::other("invalid path for the LLVM profile"))?;
        static NAME: OnceLock<CString> = OnceLock::new();
        let name = CString::new(text)?;
        let name = NAME.get_or_init(|| name);
        // SAFETY: the training build links the LLVM runtime, which keeps the
        // pointer. The static outlives it. VIrage calls back only once.
        let status = unsafe {
            __llvm_profile_set_filename(name.as_ptr());
            __llvm_profile_dump()
        };
        if status == 0 {
            Ok(())
        } else {
            Err(Error::other("LLVM could not save the profile"))
        }
    }

    unsafe extern "C" fn pre_exit(exit_code: u32, _: *mut c_void) {
        let Some(folder) = FOLDER.get() else { return };
        let world = WORLD.load(Ordering::Acquire);
        let world = (world != u64::MAX).then_some(world);
        match super::save(folder, exit_code, world, dump) {
            Ok(()) => tracing::info!("saved the VIrage compiler profile"),
            Err(error) => tracing::error!(%error, "no VIrage compiler profile"),
        }
    }

    /// Asks VIrage to call back before it ends the title. Other mods lack
    /// the export and are left alone.
    pub fn mod_loaded(dll: &Path) {
        let Some(folder) = std::env::var_os("VINT_PGO_VIRAGE").map(PathBuf::from) else {
            return;
        };
        let wide: Vec<u16> = dll.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: NUL-terminated names. Mods are never unloaded.
        let export = unsafe {
            let module = GetModuleHandleW(wide.as_ptr());
            if module.is_null() {
                return;
            }
            GetProcAddress(module, c"virage_set_pre_exit_callback".as_ptr().cast())
        };
        let Some(export) = export else { return };
        if !folder.is_absolute() || !folder.is_dir() {
            tracing::error!("VINT_PGO_VIRAGE needs an existing folder with a full path");
            return;
        }
        if let Err(error) = vint_core::ensure_outside_repo(&folder) {
            tracing::error!(%error, "VINT_PGO_VIRAGE cannot be used");
            return;
        }
        if FOLDER.set(folder).is_err() {
            return;
        }
        // SAFETY: the signature published in VIrage's virage.h.
        let set: SetPreExit = unsafe { std::mem::transmute(export) };
        // SAFETY: the callback is a function of this program and has no context.
        if unsafe { set(Some(pre_exit), std::ptr::null_mut()) } != 0 {
            tracing::error!("VIrage refused the pre-exit callback");
            return;
        }
        // Leave start-up and loading out of the profile.
        std::thread::spawn(|| {
            let frame = loop {
                if let Some(frame) = crate::capture::first_world_frame() {
                    break frame;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            };
            // SAFETY: the training build links the LLVM runtime.
            unsafe { __llvm_profile_reset_counters() };
            WORLD.store(frame, Ordering::Release);
            tracing::info!(frame, "recording the VIrage compiler profile");
        });
    }
}

#[cfg(vint_pgo_train)]
pub use hook::mod_loaded;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_finished_track_leaves_a_complete_recording() {
        let folder =
            std::env::temp_dir().join(format!("vint-virage-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir(&folder).unwrap();
        let write = |path: &Path| std::fs::write(path, b"counts");

        assert!(save(&folder, 21, Some(400), write).is_err());
        assert!(save(&folder, 0, None, write).is_err());
        assert!(std::fs::read_dir(&folder).unwrap().next().is_none());

        // A dump that writes nothing must not look complete.
        assert!(save(&folder, 0, Some(400), |_| Ok(())).is_err());
        assert!(!folder.join(COMPLETE).exists());
        std::fs::remove_file(folder.join(PROFILE)).unwrap();

        save(&folder, 0, Some(400), write).unwrap();
        assert_eq!(std::fs::read(folder.join(PROFILE)).unwrap(), b"counts");
        assert_eq!(std::fs::read(folder.join(COMPLETE)).unwrap(), b"400\n");
        assert!(save(&folder, 0, Some(400), write).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
