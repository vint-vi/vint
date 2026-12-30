//! Under Wine or Proton, one more fact of the start line: the Wine version,
//! the versions of the D3D12 layer's modules and which of a few known launch
//! variables are set. It is only said: nothing reads it back, and on Windows
//! there is no such fact.

use std::ffi::{CStr, OsStr, OsString, c_char};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW, GetProcAddress};
use windows::core::{PCWSTR, s, w};

/// The only variables ever named: no other is read for the line.
const LAUNCH_VARIABLES: [&str; 9] = [
    "VKD3D_CONFIG",
    "VKD3D_FEATURE_LEVEL",
    "RADV_PERFTEST",
    "RADV_DEBUG",
    "RADV_EXPERIMENTAL",
    "MESA_VK_DEVICE_SELECT",
    "DXVK_CONFIG",
    "PROTON_USE_WINED3D",
    "radv_image_meta_path",
];

/// `value` if it holds only ASCII letters, digits and `,_-.=;`; otherwise
/// `set`, so that no path or free text reaches the log.
fn shown(value: &OsStr) -> &str {
    value
        .to_str()
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b",_-.=;".contains(&b)))
        .unwrap_or("set")
}

/// The fact's text. A key ending in `version` also tells the privacy filter
/// that a dotted number after it is not a network address.
fn fact(wine: &str, layer: &[(&str, String)], variable: impl Fn(&str) -> Option<OsString>) -> String {
    let mut parts = vec![format!("version={}", shown(OsStr::new(wine)))];
    parts.extend(layer.iter().map(|(module, version)| format!("{module}-version={version}")));
    for name in LAUNCH_VARIABLES {
        if let Some(value) = variable(name) {
            parts.push(format!("{name}={}", shown(&value)));
        }
    }
    format!("({})", parts.join(" "))
}

/// Wine's own version, from the export only Wine's `ntdll.dll` has.
fn wine_version() -> Option<String> {
    // SAFETY: `ntdll.dll` is in every process; the names are NUL-terminated.
    let entry = unsafe { GetProcAddress(GetModuleHandleW(w!("ntdll.dll")).ok()?, s!("wine_get_version")) }?;
    // SAFETY: Wine declares it `const char * CDECL wine_get_version(void)`.
    let get: unsafe extern "C" fn() -> *const c_char = unsafe { std::mem::transmute(entry) };
    // SAFETY: as above.
    let text = unsafe { get() };
    // SAFETY: a non-null answer is a NUL-terminated string Wine keeps.
    (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned())
}

/// The version resource of the loaded module `name`; `None` when it is not
/// loaded or has none.
fn module_version(name: PCWSTR) -> Option<String> {
    // SAFETY: a NUL-terminated name; the module is not loaded by this.
    let module = unsafe { GetModuleHandleW(name) }.ok()?;
    let mut path = [0u16; 1024];
    // SAFETY: a loaded module and a buffer of the length given.
    let length = unsafe { GetModuleFileNameW(Some(module), &mut path) } as usize;
    if length == 0 || length >= path.len() {
        return None;
    }
    crate::upscale::ffx::file_version(&PathBuf::from(OsString::from_wide(&path[..length])))
}

/// Records the fact, under Wine only. Said again after the device is made,
/// when the D3D12 modules are sure to be loaded.
pub(crate) fn record() {
    let Some(wine) = wine_version() else { return };
    let layer: Vec<(&str, String)> = [("d3d12", w!("d3d12.dll")), ("d3d12core", w!("d3d12core.dll"))]
        .into_iter()
        .filter_map(|(label, name)| Some((label, module_version(name)?)))
        .collect();
    enginehook_contract::sink::add_start_fact("wine", fact(&wine, &layer, |name| std::env::var_os(name))); // legacy-check: allow(log only, nothing branches on them)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_printed_only_when_it_holds_no_path_or_free_text() {
        for plain in ["dxr,dxr11", "0x1002;gpl=1", "12_2", "nocompute.dccstores-1"] {
            assert_eq!(shown(OsStr::new(plain)), plain);
        }
        for other in ["", "/opt/thing/cache", r"D:\thing\cache", "a b", "someone@host", "x:y", "\u{e9}", "a\nb"] {
            assert_eq!(shown(OsStr::new(other)), "set", "{other:?}");
        }
    }

    #[test]
    fn only_the_known_variables_that_are_set_are_named() {
        let variable = |name: &str| match name {
            "VKD3D_CONFIG" => Some(OsString::from("dxr")),
            "radv_image_meta_path" => Some(OsString::from("/opt/thing/meta")),
            "HOME" => panic!("not a known name"),
            _ => None,
        };
        let line = fact("9.0", &[("d3d12", "2.14.1.0".to_owned())], variable);
        assert_eq!(line, "(version=9.0 d3d12-version=2.14.1.0 VKD3D_CONFIG=dxr radv_image_meta_path=set)");
    }

    #[test]
    fn windows_has_no_wine_fact() {
        assert_eq!(wine_version(), None);
    }
}
