//! `bin/vint.exe` was VINT's first renderer. The game now runs on
//! `bin/native/vint-native.exe`, started by the launcher.
//!
//! Launchers up to 2026.12.31.3 update only through a release whose
//! `bin/vint.exe` carries the identity embedded by `build.rs`. This program
//! keeps those updates working and sends old shortcuts to the launcher. It
//! never starts the game or changes a file.
#![windows_subsystem = "windows"]

// Shared with build.rs, which embeds the checked version.
#[cfg(test)]
mod release_version;

const MESSAGE: &str = "VINT now starts from vint-launcher.exe in the main VINT folder.";

fn main() {
    eprintln!("{MESSAGE}");
    // An older launcher or script passes arguments and may hide the window.
    // Fail at once there. Only a double click gets a dialog.
    if std::env::args_os().len() == 1 {
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (message, title) = (wide(MESSAGE), wide("VINT"));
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
