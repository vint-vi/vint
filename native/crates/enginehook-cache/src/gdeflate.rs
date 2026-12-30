//! GDeflate through DirectStorage 1.4's own codec, so the stored bytes are
//! exactly what the DirectStorage GPU decompressor reads.
//!
//! The DLL is loaded from a directory the caller names (never the environment,
//! never the current directory); `dstoragecore.dll` must sit beside it.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use enginehook_contract::refusal::Refusal;
use parking_lot::Mutex;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LoadLibraryExW,
};
use windows::core::{GUID, HRESULT, IUnknown, Interface, PCSTR, PCWSTR};

use crate::codec::Codec;
use crate::refusals::{CACHE_ENTRY_CORRUPT, GDEFLATE_COMPRESS_FAILED, GDEFLATE_UNAVAILABLE};

/// The id stored in [`crate::Key::codec`]: it equals
/// `DSTORAGE_COMPRESSION_FORMAT_GDEFLATE` (1), the value a DirectStorage
/// request carries for these bytes.
pub const GDEFLATE_CODEC_ID: u8 = 1;
const FORMAT_GDEFLATE: u8 = 1;

/// `DSTORAGE_COMPRESSION` levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Level {
    Fastest = -1,
    Default = 0,
    BestRatio = 1,
}

#[windows::core::interface("84ef5121-9b43-4d03-b5c1-cc34606b262d")]
unsafe trait IDStorageCompressionCodec: IUnknown {
    unsafe fn CompressBuffer(
        &self,
        data: *const c_void,
        size: usize,
        level: i32,
        out: *mut c_void,
        out_cap: usize,
        out_len: *mut usize,
    ) -> HRESULT;
    unsafe fn DecompressBuffer(
        &self,
        data: *const c_void,
        size: usize,
        out: *mut c_void,
        out_cap: usize,
        out_len: *mut usize,
    ) -> HRESULT;
    unsafe fn CompressBufferBound(&self, size: usize) -> usize;
}

type CreateFn = unsafe extern "system" fn(u8, u32, *const GUID, *mut *mut c_void) -> HRESULT;

struct Inner {
    codec: IDStorageCompressionCodec,
}

// SAFETY: DirectStorage codecs are "not thread safe" (dstorage.h) but are not
// thread-affine: they may be used from any one thread at a time. `GDeflate`
// only touches the interface while holding the mutex, so moving it between
// threads and sharing the mutex is sound.
unsafe impl Send for Inner {}

/// One DirectStorage GDeflate codec. dstorage.h: "Compression codecs are not
/// thread safe so multiple instances are required if the codecs need to be
/// used by multiple threads." Calls on one instance are serialized by a mutex;
/// for parallel pre-warm, `load` one instance per worker.
pub struct GDeflate {
    // Released in `Drop` before the library is freed.
    inner: ManuallyDrop<Mutex<Inner>>,
    level: Level,
    module: HMODULE,
    core: HMODULE,
}

// SAFETY: `inner` is mutex-guarded (see `Inner`); `module` is an immutable
// handle that is only freed in `Drop`.
unsafe impl Sync for GDeflate {}
// SAFETY: as for `Sync`: the interface is only used under the mutex, and no part
// is bound to the thread that loaded the library.
unsafe impl Send for GDeflate {}

fn free(m: HMODULE) {
    // SAFETY: `m` came from `LoadLibraryExW` and is freed once by its owner.
    let _ = unsafe { FreeLibrary(m) };
}

/// Loads `<dir>\<name>` with dependency lookup limited to that directory plus
/// the system directories. Needs an absolute path with backslashes only;
/// rebuilding from components normalizes `/`.
fn load_module(dir: &Path, name: &str) -> Result<HMODULE, Refusal> {
    let mut path: std::path::PathBuf = dir.components().collect();
    path.push(name);
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call.
    unsafe {
        LoadLibraryExW(
            PCWSTR(wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    }
    .map_err(|_| GDEFLATE_UNAVAILABLE)
}

impl GDeflate {
    /// Loads `dstorage.dll` from `dll_dir` (must be absolute; `dstoragecore.dll` must be in the same directory) and creates a
    /// codec using at most `threads` threads (0 = DirectStorage's choice).
    /// `level` is used by `compress`. Missing DLL or export is
    /// `gdeflate-unavailable`.
    pub fn load(dll_dir: &Path, threads: u32, level: Level) -> Result<Self, Refusal> {
        // `dstorage.dll` is a thin loader; it returns E_NOTIMPL unless
        // `dstoragecore.dll` is already loaded in the process, so load the core
        // from the same caller-named directory first.
        let core = load_module(dll_dir, "dstoragecore.dll")?;
        let module = match load_module(dll_dir, "dstorage.dll") {
            Ok(m) => m,
            Err(r) => {
                free(core);
                return Err(r);
            }
        };
        match Self::create(module, core, threads, level) {
            Ok(g) => Ok(g),
            Err(r) => {
                free(module);
                free(core);
                Err(r)
            }
        }
    }

    fn create(module: HMODULE, core: HMODULE, threads: u32, level: Level) -> Result<Self, Refusal> {
        // SAFETY: `module` is a live module; the name is NUL-terminated.
        let proc = unsafe { GetProcAddress(module, PCSTR(c"DStorageCreateCompressionCodec".as_ptr().cast())) }
            .ok_or(GDEFLATE_UNAVAILABLE)?;
        // SAFETY: the export has this signature in dstorage.h
        // (`HRESULT WINAPI DStorageCreateCompressionCodec(format, UINT32, REFIID, void**)`).
        let create: CreateFn = unsafe { std::mem::transmute(proc) };
        let mut raw: *mut c_void = std::ptr::null_mut();
        // SAFETY: `raw` is a valid out pointer; the IID is the interface we bind.
        let hr = unsafe { create(FORMAT_GDEFLATE, threads, &IDStorageCompressionCodec::IID, &mut raw) };
        if hr.is_err() || raw.is_null() {
            return Err(GDEFLATE_UNAVAILABLE);
        }
        // SAFETY: on success the function returned an owned reference to the
        // requested interface.
        let codec = unsafe { IDStorageCompressionCodec::from_raw(raw) };
        Ok(Self { inner: ManuallyDrop::new(Mutex::new(Inner { codec })), level, module, core })
    }

    pub fn level(&self) -> Level {
        self.level
    }
}

impl Drop for GDeflate {
    fn drop(&mut self) {
        // SAFETY: `inner` is dropped exactly once, here, and never used again;
        // the codec must be released before its implementation is unloaded.
        unsafe { ManuallyDrop::drop(&mut self.inner) };
        // SAFETY (free): both modules were loaded by `load` and are freed once.
        free(self.module);
        free(self.core);
    }
}

impl Codec for GDeflate {
    fn id(&self) -> u8 {
        GDEFLATE_CODEC_ID
    }

    /// Empty input stores zero bytes (DirectStorage refuses a 0-byte buffer).
    fn compress(&self, raw: &[u8], out: &mut Vec<u8>) -> Result<(), Refusal> {
        if raw.is_empty() {
            return Ok(());
        }
        let g = self.inner.lock();
        // SAFETY: plain call on a live interface.
        let bound = unsafe { g.codec.CompressBufferBound(raw.len()) };
        let start = out.len();
        enginehook_telemetry::zeroed!(GDEFLATE_OUT, bound, out.resize(start + bound, 0));
        let mut written = 0usize;
        // SAFETY: `raw` and the `bound`-byte tail of `out` are valid for the
        // sizes passed; `written` is a valid out pointer.
        let hr = unsafe {
            g.codec.CompressBuffer(
                raw.as_ptr().cast(),
                raw.len(),
                self.level as i32,
                out.as_mut_ptr().add(start).cast(),
                bound,
                &mut written,
            )
        };
        if hr.is_err() || written > bound {
            out.truncate(start);
            return Err(GDEFLATE_COMPRESS_FAILED);
        }
        out.truncate(start + written);
        Ok(())
    }

    /// `stored` must come from `Cache::read_stored`: its checksum is the
    /// integrity check. DirectStorage's CPU decoder does not honour the
    /// compressed size as a bound (a truncated slice decodes from the bytes
    /// after it), so unchecked bytes must never reach this function. This
    /// enforces the produced length.
    fn decompress_cpu(&self, stored: &[u8], raw_len: usize, out: &mut Vec<u8>) -> Result<(), Refusal> {
        if raw_len == 0 {
            return if stored.is_empty() { Ok(()) } else { Err(CACHE_ENTRY_CORRUPT) };
        }
        if stored.is_empty() {
            return Err(CACHE_ENTRY_CORRUPT);
        }
        let g = self.inner.lock();
        let start = out.len();
        enginehook_telemetry::zeroed!(GDEFLATE_RAW, raw_len, out.resize(start + raw_len, 0));
        let mut written = 0usize;
        // SAFETY: `stored` and the `raw_len`-byte tail of `out` are valid for
        // the sizes passed; `written` is a valid out pointer.
        let hr = unsafe {
            g.codec.DecompressBuffer(
                stored.as_ptr().cast(),
                stored.len(),
                out.as_mut_ptr().add(start).cast(),
                raw_len,
                &mut written,
            )
        };
        if hr.is_err() || written != raw_len {
            out.truncate(start);
            return Err(CACHE_ENTRY_CORRUPT);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "gdeflate/tests.rs"]
mod tests;
