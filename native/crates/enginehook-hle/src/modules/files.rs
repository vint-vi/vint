//! The title's file API on the host. The title addresses storage through drive
//! letters it was given (`D:\...`); `mount`/`mount_at` bind those letters to host
//! folders and every path-taking call below translates the path first
//! (`paths::translate`), then forwards to the real kernel32 function. Paths on
//! host drives pass through untouched.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::ffi::{CStr, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;

use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;

use enginehook_contract::open_failures::Asked;
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::INVALID_FILE_ATTRIBUTES;

use crate::{HleExport, HleModule, hle_export};

// Title file statistics, counted only in a measuring build (`telemetry`);
// otherwise the macros expand to nothing and the hot path pays nothing.
// `files/read` and `files/create` carry call count and time, the byte and
// small-read (<= 4 KiB) counters the units.
enginehook_telemetry::counters! {
    pub(crate) FILE_READ = "files/read";
    pub(crate) FILE_READ_BYTES = "files/read-bytes";
    pub(crate) FILE_READ_SMALL = "files/read-small";
    pub(crate) FILE_OPEN = "files/create";
}

/// Resolves a host function once, on first use, and calls it directly: the
/// title's file calls are hot, so no per-call lookup.
macro_rules! host {
    ($dll:literal, $name:literal: $ty:ty) => {{
        static ADDRESS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let address = *ADDRESS.get_or_init(|| {
            crate::host::function($dll, $name)
                .unwrap_or_else(|| panic!("the host lacks {}!{}", $dll, $name))
        });
        unsafe { std::mem::transmute::<usize, $ty>(address) }
    }};
}
pub(crate) use host;

mod create;
mod drives;
mod failed;
mod fs_ops;
mod move_copy;
mod paths;
mod protect;
mod read;
mod stdio;
#[cfg(test)]
mod tests;
mod title_io;
mod volume;

pub use create::*;
pub use drives::*;
pub use fs_ops::*;
pub use move_copy::*;
#[allow(unused_imports)]
pub use paths::*;
pub use protect::*;
pub use read::*;
pub use stdio::*;
pub use volume::*;

type Handle = *mut c_void;
type File = *mut c_void;

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "files",
        dlls: &[
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-file-*",
            "api-ms-win-core-processenvironment-*",
            "api-ms-win-core-kernel32-legacy-*",
            "api-ms-win-core-windowserrorreporting-*",
            "ucrtbase.dll",
            "api-ms-win-crt-stdio-*",
            "api-ms-win-crt-filesystem-*",
            "api-ms-win-crt-time-*",
            "msvcp140.dll",
        ],
        exports: vec![
            hle_export!(ReadFile),
            hle_export!(fread),
            hle_export!(CreateFileW),
            hle_export!(CreateFileA),
            hle_export!(CreateFile2),
            hle_export!(DeleteFileA),
            hle_export!(DeleteFileW),
            hle_export!(RemoveDirectoryW),
            hle_export!(SetFileAttributesW),
            hle_export!(GetFileAttributesA),
            hle_export!(CreateDirectoryW),
            hle_export!(GetFileAttributesW),
            hle_export!(GetFileAttributesExW),
            hle_export!(GetDiskFreeSpaceExW),
            hle_export!(WerRegisterFile),
            hle_export!(GetDiskFreeSpaceW),
            hle_export!(FindFirstFileW),
            hle_export!(FindFirstFileExW),
            hle_export!(MoveFileExW),
            hle_export!(SetCurrentDirectoryA),
            hle_export!(SetCurrentDirectoryW),
            hle_export!(CreateDirectoryA),
            hle_export!(CreateDirectoryExA),
            hle_export!(CreateDirectoryExW),
            hle_export!(RemoveDirectoryA),
            hle_export!(SetFileAttributesA),
            hle_export!(GetFileAttributesExA),
            hle_export!(GetDiskFreeSpaceA),
            hle_export!(GetDiskFreeSpaceExA),
            hle_export!(GetDriveTypeA),
            hle_export!(GetDriveTypeW),
            hle_export!(GetVolumeInformationA),
            hle_export!(GetVolumeInformationW),
            hle_export!(GetVolumePathNameA),
            hle_export!(GetVolumePathNameW),
            hle_export!(GetTempFileNameW),
            hle_export!(SearchPathA),
            hle_export!(SearchPathW),
            hle_export!(FindFirstFileA),
            hle_export!(FindFirstFileExA),
            hle_export!(MoveFileA),
            hle_export!(MoveFileW),
            hle_export!(MoveFileExA),
            hle_export!(CopyFileA),
            hle_export!(CopyFileW),
            hle_export!(CopyFileExA),
            hle_export!(CopyFileExW),
            hle_export!(CopyFile2),
            hle_export!(ReplaceFileA),
            hle_export!(ReplaceFileW),
            hle_export!(_wfopen),
            hle_export!(_wfopen_s),
            hle_export!(_wfsopen),
            hle_export!(fopen),
            hle_export!(fopen_s),
            hle_export!(_open),
            hle_export!(_wopen),
            hle_export!(_wstat64),
            hle_export!(_stat64i32),
            hle_export!(remove),
            hle_export!(_wchmod),
            hle_export!(_wutime64),
            HleExport {
                name: FIOPEN,
                address: fiopen as *const () as usize,
            },
            HleExport {
                name: FIOPEN_WIDE,
                address: fiopen_wide as *const () as usize,
            },
        ],
    }
}
