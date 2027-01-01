//! `bin/vint.exe` was VINT's first renderer. The game now runs on
//! `bin/native/vint-native.exe`, started by the launcher.
//!
//! Launchers that update the whole package accept a release only if its
//! `bin/vint.exe` carries the identity embedded by `build.rs`. Launchers up to
//! 2026.12.29 replace this file alone, which leaves them without a renderer.
//! This program keeps the first kind updating, tells the second kind what to
//! download and sends old shortcuts to the launcher. It never starts the game
//! or changes a file.
#![windows_subsystem = "windows"]

// Shared with build.rs, which embeds the checked version.
#[cfg(test)]
mod release_version;

use std::path::Path;

const MOVED: &str = "VINT now starts from vint-launcher.exe in the main VINT folder.";
const INCOMPLETE: &str = "This folder only received part of the VINT update, so the game cannot start.\n\n\
    Download the full ZIP from https://github.com/vint-vi/vint/releases/latest and extract it over \
    the main VINT folder. Then open vint-launcher.exe. Your settings and saves stay in place.";

/// What to say, and whether to show it in a window. An older launcher or script
/// passes arguments and may hide the window, so fail at once there unless the
/// person has to act.
fn notice(renderer: bool, arguments: bool) -> (&'static str, bool) {
    if renderer {
        (MOVED, !arguments)
    } else {
        (INCOMPLETE, true)
    }
}

fn has_renderer(program: &Path) -> bool {
    program
        .with_file_name("native")
        .join("vint-native.exe")
        .is_file()
}

fn main() {
    let renderer = std::env::current_exe().is_ok_and(|path| has_renderer(&path));
    let (message, window) = notice(renderer, std::env::args_os().len() > 1);
    eprintln!("{message}");
    if window {
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (message, title) = (wide(message), wide("VINT"));
        // SAFETY: both strings are terminated and outlive the call. No owner window.
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MessageBoxW};
            MessageBoxW(
                std::ptr::null_mut(),
                message.as_ptr(),
                title.as_ptr(),
                MB_ICONINFORMATION,
            );
        }
    }
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_update_always_says_what_to_download() {
        assert_eq!(notice(false, true), (INCOMPLETE, true));
        assert_eq!(notice(false, false), (INCOMPLETE, true));
        assert_eq!(notice(true, true), (MOVED, false));
        assert_eq!(notice(true, false), (MOVED, true));
        assert!(!has_renderer(Path::new("missing/bin/vint.exe")));
    }
}
