//! What Windows itself shows for the launcher: the folder picker, a folder
//! in the file manager, a text file in the editor.

use std::ffi::c_void;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows_sys::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, SHCreateItemFromParsingName, SIGDN_FILESYSPATH, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows_sys::core::{GUID, HRESULT};

use super::canvas::wide;

const FILE_OPEN_DIALOG: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
const SHELL_ITEM: GUID = GUID::from_u128(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);

/// A COM object of the shell; the methods are places in its table (shobjidl.h).
struct Object(*mut c_void);

const RELEASE: usize = 2;
/// `IFileOpenDialog`.
const SHOW: usize = 3;
const SET_OPTIONS: usize = 9;
const SET_FOLDER: usize = 12;
const SET_TITLE: usize = 17;
const GET_RESULT: usize = 20;
/// `IShellItem`.
const GET_DISPLAY_NAME: usize = 5;

impl Object {
    /// Method `at` as a function of type `F`.
    unsafe fn method<F: Copy>(&self, at: usize) -> F {
        // SAFETY: a live COM object starts with its table; the callers name
        // places that exist in the interface and their C types.
        unsafe { std::mem::transmute_copy(&*(*self.0.cast::<*const *const c_void>()).add(at)) }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: gives back the one reference this object holds.
        unsafe { self.method::<unsafe extern "system" fn(*mut c_void) -> u32>(RELEASE)(self.0) };
    }
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Asks for a folder, starting at `from`. `None`: cancelled.
pub(super) fn pick_folder(owner: HWND, title: &str, from: &Path) -> Option<PathBuf> {
    type With<T> = unsafe extern "system" fn(*mut c_void, T) -> HRESULT;
    // SAFETY: the documented calls of the dialog, on the window's thread (COM
    // is started there); every object is released, the name is freed.
    unsafe {
        let mut dialog = std::ptr::null_mut();
        if CoCreateInstance(&FileOpenDialog, std::ptr::null_mut(), CLSCTX_INPROC_SERVER, &FILE_OPEN_DIALOG, &mut dialog) < 0 || dialog.is_null() {
            return None;
        }
        let dialog = Object(dialog);
        dialog.method::<With<u32>>(SET_OPTIONS)(dialog.0, (FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST) as u32);
        dialog.method::<With<*const u16>>(SET_TITLE)(dialog.0, wide(title).as_ptr());
        if let Some(there) = from.ancestors().find(|p| p.is_dir()) {
            let mut item = std::ptr::null_mut();
            if SHCreateItemFromParsingName(wide_path(there).as_ptr(), std::ptr::null_mut(), &SHELL_ITEM, &mut item) >= 0 && !item.is_null() {
                let item = Object(item);
                dialog.method::<With<*mut c_void>>(SET_FOLDER)(dialog.0, item.0);
            }
        }
        if dialog.method::<With<HWND>>(SHOW)(dialog.0, owner) < 0 {
            return None;
        }
        let mut item = std::ptr::null_mut();
        if dialog.method::<With<*mut *mut c_void>>(GET_RESULT)(dialog.0, &mut item) < 0 || item.is_null() {
            return None;
        }
        let item = Object(item);
        let mut name: *mut u16 = std::ptr::null_mut();
        let get = item.method::<unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> HRESULT>(GET_DISPLAY_NAME);
        if get(item.0, SIGDN_FILESYSPATH as i32, &mut name) < 0 || name.is_null() {
            return None;
        }
        let len = (0..).take_while(|&i| *name.add(i) != 0).count();
        let path = std::ffi::OsString::from_wide(std::slice::from_raw_parts(name, len));
        CoTaskMemFree(name.cast());
        Some(path.into())
    }
}

/// Opens a folder in the file manager.
pub(super) fn open_folder(owner: HWND, folder: &Path) {
    shell(owner, &wide_path(folder), std::ptr::null());
}

/// Opens a text file in Notepad (a `.toml` or `.log` may have no program).
pub(super) fn open_text(owner: HWND, file: &Path) {
    let mut quoted: Vec<u16> = vec![u16::from(b'"')];
    quoted.extend(file.as_os_str().encode_wide());
    quoted.extend([u16::from(b'"'), 0]);
    shell(owner, &wide("notepad.exe"), quoted.as_ptr());
}

/// Puts `text` on the clipboard.
pub(super) fn copy(owner: HWND, text: &str) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    let failed = || Err(std::io::Error::last_os_error());
    let text = wide(&text.replace('\n', "\r\n"));
    // SAFETY: the documented order: a movable block of the text's size is
    // filled while it is locked, and belongs to Windows once it was taken.
    unsafe {
        if OpenClipboard(owner) == 0 {
            return failed();
        }
        let block = GlobalAlloc(GMEM_MOVEABLE, size_of_val(&text[..]));
        let to = if block.is_null() { std::ptr::null_mut() } else { GlobalLock(block) };
        if !to.is_null() {
            std::ptr::copy_nonoverlapping(text.as_ptr(), to.cast(), text.len());
            GlobalUnlock(block);
            EmptyClipboard();
        }
        let taken = !to.is_null() && !SetClipboardData(u32::from(CF_UNICODETEXT), block).is_null();
        let answer = if taken { Ok(()) } else { failed() };
        if !taken && !block.is_null() {
            GlobalFree(block);
        }
        CloseClipboard();
        answer
    }
}

fn shell(owner: HWND, what: &[u16], arguments: *const u16) {
    // SAFETY: terminated texts that outlive the call.
    unsafe { ShellExecuteW(owner, wide("open").as_ptr(), what.as_ptr(), arguments, std::ptr::null(), SW_SHOWNORMAL) };
}
