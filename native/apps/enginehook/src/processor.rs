//! The check for a processor with AVX2, before anything else of this program.
//!
//! All of the program is built for x86-64-v3 (`.cargo/config.toml`): on a
//! processor without AVX2 any function may hold an instruction it does not
//! know, `main` included, and Windows ends the process without a word. So the
//! C runtime calls this check at the start, and it makes system calls only:
//! no text put together, nothing copied.

use windows_sys::Win32::System::Threading::{GetCurrentProcess, IsProcessorFeaturePresent, PF_AVX2_INSTRUCTIONS_AVAILABLE, TerminateProcess};
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
use windows_sys::core::{PCWSTR, w};

const TITLE: PCWSTR = w!("VINT Runner");
const NO_AVX2: PCWSTR = w!(
    "VINT Runner needs a processor with AVX2: an Intel Core from 2013 (Haswell), an AMD Ryzen, or newer.\n\n\
     Windows says that this one does not have it. In a virtual machine, AVX2 may have to be turned on in the machine's settings."
);

extern "C" fn check() {
    // SAFETY: plain calls; the texts are constants with their terminator.
    unsafe {
        if IsProcessorFeaturePresent(PF_AVX2_INSTRUCTIONS_AVAILABLE) != 0 {
            #[cfg(test)]
            tests::PASSED.store(true, std::sync::atomic::Ordering::Relaxed);
            return;
        }
        MessageBoxW(std::ptr::null_mut(), NO_AVX2, TITLE, MB_ICONERROR);
        // Not an ordinary exit: that calls functions of this program.
        TerminateProcess(GetCurrentProcess(), 1);
    }
}

/// The C runtime calls every pointer of `.CRT$XC*` before `main`, in the order
/// of the names; `XCT` comes before the initialisers the compilers make (`XCU`).
#[used]
#[unsafe(link_section = ".CRT$XCT")]
static AT_START: extern "C" fn() = check;

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    pub(super) static PASSED: AtomicBool = AtomicBool::new(false);

    #[test]
    fn the_processor_is_checked_before_main() {
        assert!(PASSED.load(Ordering::Relaxed), "the C runtime did not call the check");
    }
}
