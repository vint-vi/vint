// VINT, 2026-12-30. Keep keyboard pictures independent of permission to send input.
use super::*;

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Controls {
    Auto,
    Keyboard,
    Gamepad,
    DualSense,
}

#[cfg(windows)]
pub(in super::super) fn controls() -> Controls {
    static MODE: LazyLock<Controls> =
        LazyLock::new(|| match std::env::var("ENGINEHOOK_CONTROLS").as_deref() {
            Ok("keyboard") => Controls::Keyboard,
            Ok("gamepad") => Controls::Gamepad,
            Ok("dualsense") => Controls::DualSense,
            _ => Controls::Auto,
        });
    *MODE
}

#[cfg(windows)]
pub(crate) fn pads_only() -> bool {
    !cfg!(test) && pads_only_for(controls(), mnk_on())
}

#[cfg(windows)]
pub(super) fn pads_only_for(controls: Controls, mnk: bool) -> bool {
    match controls {
        Controls::Gamepad | Controls::DualSense => true,
        Controls::Keyboard => false,
        Controls::Auto => !mnk,
    }
}

/// Whether the player can use keyboard and mouse input.
#[cfg(windows)]
pub(super) fn typed_keys() -> bool {
    !pads_only_for(controls(), mnk_on())
}
#[cfg(not(windows))]
pub(super) fn typed_keys() -> bool {
    false
}

/// Keyboard and mouse are on unless the player turned them off.
#[cfg(windows)]
pub(super) fn mnk_on() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("ENGINEHOOK_MNK").is_none_or(|v| v != "0"));
    *ON
}
#[cfg(not(windows))]
pub(crate) fn pads_only() -> bool {
    false
}

/// Binding labels can be pinned even when their physical input is off.
pub fn key_prompts() -> bool {
    static PINNED: LazyLock<bool> = LazyLock::new(|| {
        std::env::var("ENGINEHOOK_PROMPTS").is_ok_and(|p| p.eq_ignore_ascii_case("keys"))
    });
    typed_keys() || *PINNED
}

#[cfg(windows)]
pub fn printed_letters() -> [u8; 26] {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MAPVK_VSC_TO_VK, MapVirtualKeyExW,
    };
    let layout = unsafe { GetKeyboardLayout(0) };
    std::array::from_fn(|i| {
        letter_in_layout(b'A' + i as u8, |scan| unsafe {
            MapVirtualKeyExW(scan, MAPVK_VSC_TO_VK, layout)
        })
    })
}
#[cfg(not(windows))]
pub fn printed_letters() -> [u8; 26] {
    std::array::from_fn(|i| b'A' + i as u8)
}

#[cfg(windows)]
pub(super) fn host() -> Box<dyn Source> {
    Box::new(host::Host::default())
}

#[cfg(not(windows))]
pub(super) fn host() -> Box<dyn Source> {
    struct Nothing;
    impl Source for Nothing {
        fn pad(&mut self, _: usize) -> Option<PadState> {
            None
        }
        fn keys(&mut self, _: &mut Vec<KeyState>) {}
        fn rumble(&mut self, _: usize, _: Motors) {}
    }
    Box::new(Nothing)
}
