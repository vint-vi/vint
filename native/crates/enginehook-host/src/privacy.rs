//! Tells the text filter (`enginehook_contract::privacy`) this machine's
//! personal values: the folders EngineHook uses, the user's and the computer's
//! names. Called at the start of `main`, and again when a folder is known.

use std::path::Path;

use enginehook_contract::privacy::{self, CACHE, DATA, EXE, GAME, Known, SAVES, USER, WINDOWS};

/// Learns the names and the program's own folders. Call it before anything is
/// written; a configuration loaded later adds its folders by itself.
pub fn start() {
    // The configured folders first: of two equal folders the first wins. A
    // configuration that cannot be read is reported by the command that needs
    // it; its folders are then written as any other (`<path>`).
    let _ = crate::Config::load();
    let set = |value: Option<std::ffi::OsString>| value.filter(|v| !v.is_empty());
    let profiles = [set(std::env::var_os("USERPROFILE")), set(std::env::var_os("HOME"))];
    let windows = set(std::env::var_os("SystemRoot"));
    privacy::learn(|known| {
        #[cfg(windows)]
        system_names(known);
        if let Some(dir) = windows {
            folder(known, Path::new(&dir), WINDOWS);
        }
        for profile in profiles.into_iter().flatten() {
            known.profile(&profile.to_string_lossy());
            folder(known, Path::new(&profile), USER);
        }
    });
}

/// The game's folder. The program's own folder becomes `<exe>` when it is
/// another one.
pub fn game(dir: &Path) {
    privacy::learn(|known| {
        known.roots.retain(|(_, token)| *token != EXE);
        folder(known, dir, GAME);
        exe(known);
    });
}

/// The folders of a loaded configuration.
pub fn config(config: &crate::Config) {
    privacy::learn(|known| {
        folder(known, &config.cache_dir, CACHE);
        folder(known, &config.data_dir.join(crate::layout::SAVES), SAVES);
        folder(known, &config.data_dir, DATA);
        folder(known, &config.game(), GAME);
    });
}

/// Panics are written through the filter from here on: the standard hook
/// writes past it. `enginehook_seam::panic::install` replaces this one when a
/// title is about to run.
pub fn panics() {
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let backtrace = std::backtrace::Backtrace::capture();
        eprintln!("thread '{}' {info}", thread.name().unwrap_or("<unnamed>"));
        if backtrace.status() == std::backtrace::BacktraceStatus::Captured {
            eprintln!("{backtrace}");
        }
    }));
}

/// The program's own folder, for a command that names no game.
pub fn program() {
    privacy::learn(exe);
}

fn exe(known: &mut Known) {
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        folder(known, dir, EXE);
    }
}

/// Adds `dir` as it is spelled, absolute, with its links resolved and with
/// its short and long names.
fn folder(known: &mut Known, dir: &Path, token: &'static str) {
    let absolute = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let real = std::fs::canonicalize(&absolute).ok();
    for path in [Some(absolute), real].into_iter().flatten() {
        let text = path.to_string_lossy();
        known.root(&text, token);
        #[cfg(windows)]
        for other in names::other_spellings(&path) {
            known.root(&other, token);
        }
    }
}

#[cfg(windows)]
fn system_names(known: &mut Known) {
    if let Some(user) = names::user() {
        known.user(&user);
    }
    for computer in names::computer() {
        known.computer(&computer);
    }
}

#[cfg(windows)]
mod names {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{GetLongPathNameW, GetShortPathNameW};
    use windows_sys::Win32::System::SystemInformation::{
        ComputerNameDnsDomain, ComputerNameDnsHostname, ComputerNameNetBIOS, ComputerNamePhysicalDnsHostname, GetComputerNameExW,
    };
    use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;

    /// The account's name, as the system knows it.
    pub(super) fn user() -> Option<String> {
        let mut name = [0u16; 257];
        let mut len = name.len() as u32;
        // SAFETY: `name` holds `len` characters; the call writes at most those.
        let ok = unsafe { GetUserNameW(name.as_mut_ptr(), &mut len) } != 0;
        ok.then(|| text(&name))
    }

    pub(super) fn computer() -> Vec<String> {
        [ComputerNameNetBIOS, ComputerNameDnsHostname, ComputerNamePhysicalDnsHostname, ComputerNameDnsDomain]
            .into_iter()
            .filter_map(|kind| {
                let mut name = [0u16; 1024];
                let mut len = name.len() as u32;
                // SAFETY: as in `user`.
                let ok = unsafe { GetComputerNameExW(kind, name.as_mut_ptr(), &mut len) } != 0;
                ok.then(|| text(&name)).filter(|name| !name.is_empty())
            })
            .collect()
    }

    /// The 8.3 and the long spelling of an existing folder.
    pub(super) fn other_spellings(path: &Path) -> Vec<String> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        [GetShortPathNameW, GetLongPathNameW]
            .into_iter()
            .filter_map(|ask| {
                let mut other = vec![0u16; 32 << 10];
                // SAFETY: `wide` ends with a NUL; `other` holds the length given.
                let len = unsafe { ask(wide.as_ptr(), other.as_mut_ptr(), other.len() as u32) } as usize;
                (len > 0 && len < other.len()).then(|| text(&other))
            })
            .collect()
    }

    fn text(wide: &[u16]) -> String {
        let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
        String::from_utf16_lossy(&wide[..end])
    }
}
