//! Microsoft GameInput's own XInput, for the player who asks for it
//! (`ENGINEHOOK_GAMEPAD_SHIM=1`): it reads pads the system's XInput misses.

use windows_sys::Win32::UI::Input::XboxController::{XINPUT_STATE, XINPUT_VIBRATION};

pub(super) type GetState = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;
pub(super) type SetState = unsafe extern "system" fn(u32, *const XINPUT_VIBRATION) -> u32;

pub(super) fn api() -> Option<(GetState, SetState)> {
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    static API: std::sync::OnceLock<Option<(GetState, SetState)>> = std::sync::OnceLock::new();
    *API.get_or_init(|| {
        if !crate::settings::shim() {
            return None;
        }
        unsafe {
            let module = LoadLibraryW(windows_sys::w!(
                r"C:\Program Files\Microsoft GameInput\x64\XInput1_3.dll"
            ));
            if module.is_null() {
                return None;
            }
            match (
                GetProcAddress(module, c"XInputGetState".as_ptr().cast()),
                GetProcAddress(module, c"XInputSetState".as_ptr().cast()),
            ) {
                (Some(get), Some(set)) => Some((
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, GetState>(get),
                    std::mem::transmute::<unsafe extern "system" fn() -> isize, SetState>(set),
                )),
                _ => {
                    FreeLibrary(module);
                    None
                }
            }
        }
    })
}
