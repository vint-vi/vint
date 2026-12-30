//! GPU upload heaps on a Windows older than 11 24H2 (Windows 10 too): there the
//! runtime we ship has them only for a program that asks before its first
//! device, and only with Windows' Developer Mode on. The driver must have them
//! and Resizable BAR be on, as everywhere. Nothing is decided here: without
//! them the title's device create stops as before (`gpu-upload-required`).

use std::sync::Once;

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Graphics::Direct3D12::D3D12EnableExperimentalFeatures;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::core::GUID;

/// `D3D12GPUUploadHeapsOnUnsupportedOS` of the Agility SDK's `d3d12.h`: "enable
/// GPU upload heaps support on an unsupported OS, driver support is still
/// required"; it takes no structure.
const ON_UNSUPPORTED_OS: GUID = GUID::from_u128(0x45dc51f3_767f_4588_b206_0baa2b16fbae);

/// Windows 11 24H2, the first build that has them without being asked.
const HAS_THEM: u32 = 26100;

/// Whether a Windows of this build must be asked; one that does not say its
/// build is not.
fn must_ask(build: Option<u32>) -> bool {
    build.is_some_and(|build| build < HAS_THEM)
}

/// The build of this Windows, as the kernel says it (no compatibility shim).
fn windows_build() -> Option<u32> {
    let mut info = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    // SAFETY: a structure of the size it states.
    unsafe { RtlGetVersion(&mut info) }.is_ok().then_some(info.dwBuildNumber)
}

/// Asks, once in the process and before its first hardware device: asked
/// later, the runtime would remove the devices already made. The answer is in
/// the start line and in every stop report.
pub(super) fn ask() {
    static ASKED: Once = Once::new();
    ASKED.call_once(|| {
        if !must_ask(windows_build()) {
            return;
        }
        // SAFETY: one feature and no structure for it, as the header says.
        let answer = unsafe { D3D12EnableExperimentalFeatures(1, &ON_UNSUPPORTED_OS, None, None) };
        let said = match answer {
            Ok(()) => "taken".to_owned(),
            Err(error) => format!("refused {:#010x} (Developer Mode off?)", error.code().0),
        };
        enginehook_contract::sink::add_start_fact("upload_heaps_asked", said);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_windows_before_11_24h2_is_asked() {
        for old in [19045, 22631, 26099] {
            assert!(must_ask(Some(old)), "{old}");
        }
        for new in [26100, 26200, 26300] {
            assert!(!must_ask(Some(new)), "{new}");
        }
        assert!(!must_ask(None));
    }

    #[test]
    fn the_kernel_says_its_build() {
        assert!(windows_build().is_some_and(|build| build >= 10240));
    }
}
