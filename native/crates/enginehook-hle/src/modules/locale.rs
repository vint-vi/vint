//! The user's locale as the title asks it: `XPackageGetUserLocale`
//! ([`super::xpackage`]) and its own `GetUserDefaultLocaleName` import
//! (`api-ms-win-core-localization-l1-2-0`). Both answer the language chosen
//! in the EngineHook settings (`language`, default `auto` = the Windows
//! display language mapped to one the title ships).
//!
//! The title copies the answer into its settings profile when it first
//! makes one; a stored profile's language is overwritten at the title's
//! settings apply by the adapter seam `policy/profile-override`.

#![allow(non_snake_case)]

use enginehook_settings::model::Language;

use crate::{HleModule, hle_export};

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "locale",
        dlls: &["api-ms-win-core-localization-*"],
        exports: vec![hle_export!(GetUserDefaultLocaleName)],
    }
}

/// The locale for a settings choice (`auto` resolved against `windows`).
pub fn locale_for(language: Language, windows: Option<&str>) -> &'static str {
    language.resolve(windows).locale().unwrap_or("en-US")
}

/// The locale the title is answered: the one language resolution of the
/// settings ([`enginehook_settings::hub::resolved_language`]), shared with
/// the profile override.
pub fn user_locale() -> &'static str {
    enginehook_settings::hub::resolved_language().locale().unwrap_or("en-US")
}

/// Writes `locale` and its terminator into `buffer` (`capacity` UTF-16
/// units). Returns the units written with the terminator, or 0 when it does
/// not fit (`ERROR_INSUFFICIENT_BUFFER`, as Windows).
fn put_wide(locale: &str, buffer: *mut u16, capacity: i32) -> i32 {
    let wide: Vec<u16> = locale.encode_utf16().chain(std::iter::once(0)).collect();
    if buffer.is_null() || capacity < wide.len() as i32 {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Foundation::SetLastError(windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER)
        };
        return 0;
    }
    unsafe { std::ptr::copy_nonoverlapping(wide.as_ptr(), buffer, wide.len()) };
    wide.len() as i32
}

pub extern "system" fn GetUserDefaultLocaleName(buffer: *mut u16, capacity: i32) -> i32 {
    put_wide(user_locale(), buffer, capacity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_wins_over_windows_and_auto_follows_it() {
        assert_eq!(locale_for(Language::Italian, Some("ru-RU")), "it-IT");
        assert_eq!(locale_for(Language::Auto, Some("it-IT")), "it-IT");
        assert_eq!(locale_for(Language::Auto, Some("pt-BR")), "pt-BR");
        assert_eq!(locale_for(Language::Auto, None), "en-US");
    }

    #[test]
    fn the_export_writes_a_terminated_name_or_refuses_a_short_buffer() {
        let mut name = [0xffffu16; 85];
        let len = GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32);
        assert!(len > 1);
        assert_eq!(name[len as usize - 1], 0);
        assert_eq!(String::from_utf16_lossy(&name[..len as usize - 1]), user_locale());
        let mut small = [0u16; 2];
        assert_eq!(GetUserDefaultLocaleName(small.as_mut_ptr(), 2), 0);
        assert_eq!(GetUserDefaultLocaleName(std::ptr::null_mut(), 85), 0);
    }

    #[test]
    fn the_localization_api_set_resolves_here() {
        let symbol = enginehook_pe::ImportSymbol::Name { hint: 0, name: "GetUserDefaultLocaleName".into() };
        assert_eq!(
            crate::HleResolver::default().classify("api-ms-win-core-localization-l1-2-0.dll", &symbol),
            Some(enginehook_loader::Provenance::Hle)
        );
    }
}
