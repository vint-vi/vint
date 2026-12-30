//! A host query of this crate: the Windows display (UI) language, the
//! input of [`crate::model::Language::Auto`]. Read once per process; the HLE
//! locale answer and the profile override both resolve through
//! [`crate::hub::resolved_language`].

use std::sync::OnceLock;

static DISPLAY: OnceLock<Option<String>> = OnceLock::new();

/// The Windows display language as a locale name (e.g. `it-IT`), `None`
/// when Windows gives none. Asked once.
pub fn windows_display_locale() -> Option<&'static str> {
    DISPLAY.get_or_init(query).as_deref()
}

#[cfg(windows)]
fn query() -> Option<String> {
    use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName};
    let mut name = [0u16; 85];
    // SAFETY: a plain Win32 query without arguments.
    let lcid = u32::from(unsafe { GetUserDefaultUILanguage() });
    // SAFETY: `name` holds `name.len()` UTF-16 units, the capacity passed.
    let len = unsafe { LCIDToLocaleName(lcid, name.as_mut_ptr(), name.len() as i32, 0) };
    (len > 1).then(|| String::from_utf16_lossy(&name[..len as usize - 1]))
}

#[cfg(not(windows))]
fn query() -> Option<String> {
    None
}
