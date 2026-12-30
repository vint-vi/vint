//! Seam `run/camera-bench` (feature `camera-bench`, a measuring build):
//! hands the mapped title to the VIrage benchmark, which flies its camera
//! route over the city with no save and no player.
//!
//! VIrage (GPL-3.0-or-later) is a library of its own beside our program. Only
//! its port interface is written here, from `sdk/virage.h` version 1: load it
//! before the title is mapped ([`Bench::load`]), hand the title over once our
//! seams are in and before its first instruction ([`Bench::hand_over`]). A
//! build with this feature flies or stops by name: it never plays without it.

use std::ffi::{CStr, c_void};
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use enginehook_contract::refusal::{Refusal, Value, stop, stop_with};
use windows_sys::Win32::Foundation::{GetLastError, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

const SEAM: &str = "run/camera-bench";

/// Where the library lies, from our program's folder. Its settings file and
/// its `routes` folder lie beside it, and its results go there.
const LIBRARY: [&str; 2] = ["mods", "VIrage.asi"];

/// `VIRAGE_PORT_HEADER_VERSION`: the interface written here.
const HEADER_VERSION: u32 = 1;

/// The library waits 5 s for [`before_exit`], and the measuring threads write
/// their rows out every second.
const LAST_ROWS: Duration = Duration::from_millis(1200);

const PROGRAM_FOLDER: Refusal = Refusal::new("camera-bench-program-folder-unknown");
const LIBRARY_MISSING: Refusal = Refusal::new("camera-bench-library-missing");
const LIBRARY_NOT_LOADED: Refusal = Refusal::new("camera-bench-library-not-loaded");
const EXPORT_MISSING: Refusal = Refusal::new("camera-bench-export-missing");
const OTHER_VERSION: Refusal = Refusal::new("camera-bench-interface-version");
const LIBRARY_ERROR: Refusal = Refusal::new("camera-bench-library-error");
const CALLBACK_NOT_TAKEN: Refusal = Refusal::new("camera-bench-callback-not-taken");
const TITLE_NOT_READY: Refusal = Refusal::new("camera-bench-title-not-ready");
const TITLE_REFUSED: Refusal = Refusal::new("camera-bench-title-refused");
const UNKNOWN_STATUS: Refusal = Refusal::new("camera-bench-unknown-status");

/// `VirageTitleInfo`.
#[repr(C)]
struct TitleInfo {
    struct_size: u32,
    version: u32,
    image_base: *mut c_void,
    image_size: u64,
    /// May be null; the library never reads it.
    exe_path: *const u16,
}

const _: () = assert!(size_of::<TitleInfo>() == 32);

type BeforeExit = unsafe extern "C" fn(exit_code: u32, context: *mut c_void);
type ExpectTitleMapped = unsafe extern "C" fn(header_version: u32) -> i32;
type OnTitleMapped = unsafe extern "C" fn(info: *const TitleInfo) -> i32;
type SetPreExitCallback = unsafe extern "C" fn(callback: Option<BeforeExit>, context: *mut c_void) -> i32;

/// The loaded library, waiting for the title.
pub(crate) struct Bench {
    on_title_mapped: OnTitleMapped,
}

impl Bench {
    /// Loads the library and tells it to wait for [`Bench::hand_over`].
    /// Before the title is mapped: a library that finds it mapped writes its
    /// entry point.
    pub(crate) fn load() -> Self {
        let program = std::env::current_exe().ok();
        let Some(folder) = program.as_deref().and_then(Path::parent) else { stop(SEAM, PROGRAM_FOLDER) };
        let path = library_in(folder);
        if !path.is_file() {
            stop(SEAM, LIBRARY_MISSING);
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: a zero-terminated path; the library pins itself, so its
        // functions stay valid for the life of the process.
        let library = unsafe { LoadLibraryW(wide.as_ptr()) };
        if library.is_null() {
            // SAFETY: no arguments.
            let error = unsafe { GetLastError() };
            stop_with(SEAM, LIBRARY_NOT_LOADED, &[("error", Value::U(error.into()))]);
        }
        // SAFETY: the three exports have these signatures in version 1 of the
        // interface, whose number the first call checks.
        let (expect, set_callback, on_title_mapped) = unsafe {
            (
                std::mem::transmute::<*const c_void, ExpectTitleMapped>(export(library, c"virage_expect_title_mapped")),
                std::mem::transmute::<*const c_void, SetPreExitCallback>(export(
                    library,
                    c"virage_set_pre_exit_callback",
                )),
                std::mem::transmute::<*const c_void, OnTitleMapped>(export(library, c"virage_on_title_mapped")),
            )
        };
        // SAFETY: plain values; not under the loader lock.
        checked(expected(unsafe { expect(HEADER_VERSION) }));
        // SAFETY: the callback is a function of this program and reads no context.
        checked(callback_taken(unsafe { set_callback(Some(before_exit), std::ptr::null_mut()) }));
        println!("camera bench   library loaded, waiting for the title");
        Self { on_title_mapped }
    }

    /// Hands the title over: the library checks the build and writes its own
    /// places. Our seams are in, and no instruction of the title has run.
    pub(crate) fn hand_over(self, base: usize, size: u32) {
        let info = TitleInfo {
            struct_size: size_of::<TitleInfo>() as u32,
            version: HEADER_VERSION,
            image_base: base as *mut c_void,
            image_size: size.into(),
            exe_path: std::ptr::null(),
        };
        // SAFETY: the image is mapped for the life of the process, and the
        // descriptor outlives the call.
        checked(handed_over(unsafe { (self.on_title_mapped)(&info) }));
        println!("camera bench   title handed over");
    }
}

fn library_in(program_folder: &Path) -> PathBuf {
    program_folder.join(LIBRARY[0]).join(LIBRARY[1])
}

fn export(library: HMODULE, name: &'static CStr) -> *const c_void {
    // SAFETY: a loaded library and a zero-terminated name.
    match unsafe { GetProcAddress(library, name.as_ptr().cast()) } {
        Some(function) => function as *const c_void,
        None => stop_with(SEAM, EXPORT_MISSING, &[("export", Value::Name(name.to_str().unwrap_or("?")))]),
    }
}

/// A call's answer: done, or the refusal and the library's own status.
type Answer = Result<(), (Refusal, i32)>;

fn checked(answer: Answer) {
    if let Err((refusal, status)) = answer {
        stop_with(SEAM, refusal, &[("status", Value::I(status.into()))]);
    }
}

fn expected(status: i32) -> Answer {
    match status {
        0 => Ok(()),
        1 => Err((OTHER_VERSION, status)),
        2 => Err((LIBRARY_ERROR, status)),
        _ => Err((UNKNOWN_STATUS, status)),
    }
}

fn callback_taken(status: i32) -> Answer {
    if status == 0 { Ok(()) } else { Err((CALLBACK_NOT_TAKEN, status)) }
}

fn handed_over(status: i32) -> Answer {
    match status {
        0 => Ok(()),
        1 => Err((TITLE_NOT_READY, status)),
        2 => Err((TITLE_REFUSED, status)),
        _ => Err((UNKNOWN_STATUS, status)),
    }
}

/// The library is about to end the process, its own results written: the work
/// of every other end of the title, the measurements first, because the
/// library waits 5 s at most.
unsafe extern "C" fn before_exit(exit_code: u32, _context: *mut c_void) {
    println!("camera bench   the flight ended with {exit_code}");
    crate::measure::counters_dump::measurements();
    enginehook_hle::modules::lifecycle::run_before_end();
    std::thread::sleep(LAST_ROWS);
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use super::*;

    #[test]
    fn the_descriptor_is_the_header_s() {
        assert_eq!(offset_of!(TitleInfo, struct_size), 0);
        assert_eq!(offset_of!(TitleInfo, version), 4);
        assert_eq!(offset_of!(TitleInfo, image_base), 8);
        assert_eq!(offset_of!(TitleInfo, image_size), 16);
        assert_eq!(offset_of!(TitleInfo, exe_path), 24);
    }

    #[test]
    fn the_library_lies_beside_the_program() {
        assert_eq!(library_in(Path::new("play")), Path::new("play").join("mods").join("VIrage.asi"));
    }

    #[test]
    fn only_a_ready_title_goes_on() {
        assert_eq!(expected(0), Ok(()));
        assert_eq!(expected(1), Err((OTHER_VERSION, 1)));
        assert_eq!(expected(2), Err((LIBRARY_ERROR, 2)));
        assert_eq!(expected(3), Err((UNKNOWN_STATUS, 3)));
        assert_eq!(callback_taken(0), Ok(()));
        assert_eq!(callback_taken(2), Err((CALLBACK_NOT_TAKEN, 2)));
        assert_eq!(handed_over(0), Ok(()));
        assert_eq!(handed_over(1), Err((TITLE_NOT_READY, 1)));
        assert_eq!(handed_over(2), Err((TITLE_REFUSED, 2)));
        assert_eq!(handed_over(-1), Err((UNKNOWN_STATUS, -1)));
    }
}
