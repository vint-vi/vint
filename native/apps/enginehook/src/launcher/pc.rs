//! What this PC has, for the first start's guide: the graphics card's name,
//! the memory, the processor. Asked of Windows alone: no graphics device is
//! made and no driver is loaded, so what only the card can answer (ray
//! tracing, Resizable BAR) stays with the game's start, which names it.

use windows_sys::Win32::Graphics::Gdi::{DISPLAY_DEVICE_PRIMARY_DEVICE, DISPLAY_DEVICEW, EnumDisplayDevicesW};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Pc {
    /// The card the main screen hangs on, as Windows names it.
    pub card: Option<String>,
    /// Bytes of memory.
    pub memory: Option<u64>,
    /// The processor has the instructions the program is built with.
    pub avx2: bool,
}

/// The maker a build of the program is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Maker {
    Amd,
    Nvidia,
    Intel,
}

impl Maker {
    /// The maker whose cards this build runs on, by the PCI vendor id the
    /// build is made for; `None`: an id this page has no name for.
    pub const fn of_this_build() -> Option<Maker> {
        match enginehook_d3d12::gpu_build::VENDOR {
            0x1002 => Some(Maker::Amd),
            0x10DE => Some(Maker::Nvidia),
            0x8086 => Some(Maker::Intel),
            _ => None,
        }
    }

    /// Whether a card of this name is one of the maker's. `None`: the name
    /// does not say.
    pub fn made(self, card: &str) -> Option<bool> {
        let name = card.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
        let (amd, nvidia, intel, other) = (has(&["amd", "radeon"]), has(&["nvidia", "geforce", "rtx", "gtx"]), has(&["intel", "arc("]), has(&["microsoft basic"]));
        match self {
            _ if !(amd || nvidia || intel || other) => None,
            Maker::Amd => Some(amd),
            Maker::Nvidia => Some(nvidia),
            Maker::Intel => Some(intel),
        }
    }

    /// The maker's name, as its cards carry it.
    pub const fn name(self) -> &'static str {
        match self {
            Maker::Amd => "AMD",
            Maker::Nvidia => "NVIDIA",
            Maker::Intel => "Intel",
        }
    }
}

impl Pc {
    pub fn look() -> Pc {
        Pc { card: card(), memory: memory(), avx2: std::arch::is_x86_feature_detected!("avx2") }
    }
}

fn card() -> Option<String> {
    for index in 0..16 {
        // SAFETY: a structure of the size it states.
        let device = unsafe {
            let mut device: DISPLAY_DEVICEW = std::mem::zeroed();
            device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
            if EnumDisplayDevicesW(std::ptr::null(), index, &mut device, 0) == 0 {
                return None;
            }
            device
        };
        if device.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0 {
            let name = device.DeviceString;
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            let name = String::from_utf16_lossy(&name[..len]).trim().to_owned();
            return (!name.is_empty()).then_some(name);
        }
    }
    None
}

fn memory() -> Option<u64> {
    // SAFETY: a structure of the size it states.
    unsafe {
        let mut status: MEMORYSTATUSEX = std::mem::zeroed();
        status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut status) != 0).then_some(status.ullTotalPhys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_told_from_the_other_makers_by_its_name() {
        assert_eq!(Maker::Amd.made("AMD Radeon RX 7900 XTX"), Some(true));
        assert_eq!(Maker::Amd.made("NVIDIA GeForce RTX 4080"), Some(false));
        assert_eq!(Maker::Nvidia.made("NVIDIA GeForce RTX 4080"), Some(true));
        assert_eq!(Maker::Nvidia.made("Radeon (TM) Graphics"), Some(false));
        assert_eq!(Maker::Amd.made("Intel(R) UHD Graphics 770"), Some(false));
        assert_eq!(Maker::Intel.made("Intel(R) Arc(TM) B580 Graphics"), Some(true));
        assert_eq!(Maker::Intel.made("Microsoft Basic Render Driver"), Some(false));
        assert_eq!(Maker::Amd.made("Some adapter of a compatibility layer"), None, "nothing is claimed of an unknown name");
    }

    #[test]
    fn this_pc_answers() {
        let pc = Pc::look();
        assert!(pc.memory.is_some_and(|bytes| bytes > 1 << 30));
        assert!(pc.avx2, "the tests' own PC runs the program");
    }
}
