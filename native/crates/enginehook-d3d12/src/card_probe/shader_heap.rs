//! How large the NVIDIA driver makes its heap of compiled programs for this
//! executable: read from the driver's own profiles, never written.
//!
//! The driver's default is 512 MiB. Darner and larp report that this title
//! fills it with the pipelines it binds right after the loading screen, and that
//! the device is then lost with `0x887A0005`; a profile setting makes it 1024
//! or 2048 MiB (`docs/building.md`). The setting's number, the interface ids
//! and the structure sizes are theirs (GPL-3.0); NVIDIA documents the calls
//! (NVAPI, driver settings).

use std::ffi::c_void;

use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{s, w};

/// The heap's size in bytes.
const SETTING: u32 = 0x001A_BC0F;
/// A name in the driver's profiles, in UTF-16 units.
const NAME: usize = 2048;
/// `NVDRS_APPLICATION_V1`: version, flag, three names. Only filled by the driver.
const APPLICATION: usize = 2 + 3 * NAME / 2;
/// `NVDRS_SETTING_V1`: version, name, five words, the default and the present
/// value of 4,100 bytes each.
const SETTING_WORDS: usize = 1 + NAME / 2 + 5 + 2 * 1025;
/// The word the present value starts at.
const PRESENT: usize = SETTING_WORDS - 1025;

const INITIALIZE: u32 = 0x0150_E828;
const CREATE_SESSION: u32 = 0x0694_D52E;
const DESTROY_SESSION: u32 = 0xDAD9_CFF8;
const LOAD_SETTINGS: u32 = 0x375D_BD6B;
const FIND_APPLICATION: u32 = 0xEEE5_66B2;
const GET_SETTING: u32 = 0x73BF_8338;

/// The driver's answers for "in no profile" and "not set there".
const NO_APPLICATION: i32 = -166;
const NO_SETTING: i32 = -160;

type Query = unsafe extern "C" fn(u32) -> *mut c_void;
type Handle = *mut c_void;

/// A structure's first word: its size and version 1.
const fn stamped(words: usize) -> u32 {
    (words * 4) as u32 | 1 << 16
}

/// What the driver answers for this executable, in the words of the log.
pub(super) fn words() -> String {
    match read() {
        Ok(Some(bytes)) => format!("{} MiB", bytes >> 20),
        Ok(None) => "not set, the driver's own 512 MiB".to_owned(),
        Err(step) => format!("not known ({step})"),
    }
}

/// The set size in bytes; `None` where no profile sets one.
fn read() -> Result<Option<u32>, String> {
    let exe = std::env::current_exe().map_err(|_| "executable")?;
    let mut name = [0u16; NAME];
    for (to, unit) in name[..NAME - 1].iter_mut().zip(exe.file_name().unwrap_or_default().to_string_lossy().encode_utf16()) {
        *to = unit;
    }
    // SAFETY: the driver's own library, from the system folder; it stays loaded.
    let query = unsafe {
        let library = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|_| "nvapi64")?;
        GetProcAddress(library, s!("nvapi_QueryInterface")).ok_or("nvapi_QueryInterface")?
    };
    // SAFETY: the export's documented signature.
    let query: Query = unsafe { std::mem::transmute(query) };
    let call = |id: u32| {
        // SAFETY: a plain value; null for an id the driver has not.
        let at = unsafe { query(id) };
        if at.is_null() { Err(format!("no {id:#x}")) } else { Ok(at) }
    };
    let done = |status: i32, step: &str| if status == 0 { Ok(()) } else { Err(format!("{step} {status}")) };
    // SAFETY: each id is transmuted to its documented signature; every pointer
    // is to a live local at least as long as the version word it carries says.
    unsafe {
        let initialize: unsafe extern "C" fn() -> i32 = std::mem::transmute(call(INITIALIZE)?);
        let create: unsafe extern "C" fn(*mut Handle) -> i32 = std::mem::transmute(call(CREATE_SESSION)?);
        let destroy: unsafe extern "C" fn(Handle) -> i32 = std::mem::transmute(call(DESTROY_SESSION)?);
        let load: unsafe extern "C" fn(Handle) -> i32 = std::mem::transmute(call(LOAD_SETTINGS)?);
        let find: unsafe extern "C" fn(Handle, *const u16, *mut Handle, *mut u32) -> i32 = std::mem::transmute(call(FIND_APPLICATION)?);
        let get: unsafe extern "C" fn(Handle, Handle, u32, *mut u32) -> i32 = std::mem::transmute(call(GET_SETTING)?);
        done(initialize(), "initialize")?;
        let mut session: Handle = std::ptr::null_mut();
        done(create(&mut session), "session")?;
        let answer = (|| {
            done(load(session), "load")?;
            let mut profile: Handle = std::ptr::null_mut();
            let mut application = vec![0u32; APPLICATION];
            application[0] = stamped(APPLICATION);
            match find(session, name.as_ptr(), &mut profile, application.as_mut_ptr()) {
                NO_APPLICATION => return Ok(None),
                status => done(status, "application")?,
            }
            let mut setting = vec![0u32; SETTING_WORDS];
            setting[0] = stamped(SETTING_WORDS);
            match get(session, profile, SETTING, setting.as_mut_ptr()) {
                NO_SETTING => Ok(None),
                status => done(status, "setting").map(|()| Some(setting[PRESENT])),
            }
        })();
        destroy(session);
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes the driver checks in the version word (`nvapi.h`).
    #[test]
    fn the_structures_have_the_drivers_sizes() {
        assert_eq!(stamped(APPLICATION), 12_296 | 1 << 16);
        assert_eq!(stamped(SETTING_WORDS), 12_320 | 1 << 16);
        assert_eq!(PRESENT * 4, 12_320 - 4_100);
    }

    /// On a computer without the driver the line says so and nothing fails.
    #[test]
    fn a_computer_without_the_driver_is_not_known() {
        if read().is_err() {
            assert!(words().starts_with("not known ("), "{}", words());
        }
    }
}
