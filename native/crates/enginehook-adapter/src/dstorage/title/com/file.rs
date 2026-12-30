//! The file `IDStorageFileX`: a native handle, counted, closed only when no
//! read uses it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use enginehook_contract::refusal::{Refusal, Value, hex};
use enginehook_d3d12::machine::memory::live_objects;
use windows_sys::Win32::Foundation::{CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::{E_INVALIDARG, E_NOINTERFACE, FILE_X, Guid, IUNKNOWN, S_OK, Vtbl, iid_in, refuse};

pub(in crate::dstorage::title) const FILE_CLOSED: Refusal = Refusal::new("dstorage-file-closed");

/// `Close` on a file while a submitted wave still reads its handle: closing
/// it would let the handle number be reused under the read.
pub(super) const FILE_CLOSE_IN_FLIGHT: Refusal = Refusal::new("dstorage-file-close-in-flight");

#[repr(C)]
pub struct File {
    pub(super) vtbl: &'static Vtbl<5>,
    pub(super) refs: AtomicU32,
    /// The read handle; `INVALID_HANDLE_VALUE` after `Close`.
    pub(super) handle: Mutex<HANDLE>,
    /// Reads of a running wave holding the handle ([`File::begin_read`]);
    /// raised under the handle lock, so `Close` sees every one.
    pub(super) reads: AtomicU32,
    /// The archive's stable identity (host path, size, write time): the
    /// converted-asset cache keys on it, never on the handle.
    pub(super) identity: u64,
    /// The host path the file was opened with (no NUL): the converted-asset
    /// list names it so `enginehook prewarm` reads the same archive.
    pub(super) path: Box<[u16]>,
}

// SAFETY: the handle is a kernel handle usable from any thread; access is
// under the mutex.
unsafe impl Sync for File {}

pub(super) static FILE_VTBL: Vtbl<5> = Vtbl([
    file_query as *const (),
    file_add_ref as *const (),
    file_release as *const (),
    file_close as *const (),
    file_get_handle as *const (),
]);

impl File {
    /// A closed file of archive `identity` at `path` (tests of the keys:
    /// the identity and path play reads, no handle).
    #[cfg(test)]
    pub(crate) fn closed(identity: u64, path: &[u16]) -> File {
        File { vtbl: &FILE_VTBL, refs: AtomicU32::new(1), handle: Mutex::new(INVALID_HANDLE_VALUE), reads: AtomicU32::new(0), identity, path: path.into() }
    }

    /// The archive's stable identity across runs.
    pub fn identity(&self) -> u64 {
        self.identity
    }

    /// The host path the file was opened with (wide, no NUL).
    pub fn path(&self) -> &[u16] {
        &self.path
    }

    /// The open handle for one read, or the closed refusal. The read holds it
    /// until [`File::end_read`]; `Close` meanwhile stops by name.
    pub(in crate::dstorage::title) fn begin_read(&self) -> Result<HANDLE, Refusal> {
        let handle = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        if *handle == INVALID_HANDLE_VALUE {
            return Err(FILE_CLOSED);
        }
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok(*handle)
    }

    /// The read of a [`File::begin_read`] finished (waited out).
    pub(in crate::dstorage::title) fn end_read(&self) {
        self.reads.fetch_sub(1, Ordering::Release);
    }

    pub(super) fn add_ref(&self) {
        self.refs.fetch_add(1, Ordering::Relaxed);
    }

    /// `Close`: closes the handle once; refused by name while a wave reads it.
    pub(in crate::dstorage::title) fn close(&self) {
        let mut handle = self.handle.lock().unwrap_or_else(|e| e.into_inner());
        let reads = self.reads.load(Ordering::Acquire);
        if reads != 0 {
            let open = *handle != INVALID_HANDLE_VALUE;
            drop(handle);
            refuse(FILE_CLOSE_IN_FLIGHT, &[
                ("file", hex(std::ptr::from_ref(self) as u64)),
                ("reads_in_flight", Value::U(u64::from(reads))),
                ("refs", Value::U(u64::from(self.refs.load(Ordering::Relaxed)))),
                ("handle_open", Value::Bool(open)),
                ("identity", hex(self.identity)),
            ]);
        }
        if *handle != INVALID_HANDLE_VALUE {
            // SAFETY: our handle, closed once.
            unsafe { CloseHandle(*handle) };
            *handle = INVALID_HANDLE_VALUE;
        }
    }
}

/// `file` as our object, or `None` for anything else (identity by vtable).
pub fn our_file<'a>(file: *mut c_void) -> Option<&'a File> {
    // SAFETY: a COM object starts with its vtable pointer.
    (!file.is_null() && unsafe { *file.cast::<*const Vtbl<5>>() } == &raw const FILE_VTBL)
        .then(|| unsafe { &*file.cast::<File>() })
}

pub(super) extern "system" fn file_query(this: *mut File, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let ok = iid_in(iid, &[IUNKNOWN, FILE_X]);
    if ok {
        file_add_ref(this);
    }
    // SAFETY: caller's out pointer.
    unsafe { out.write(if ok { this.cast() } else { std::ptr::null_mut() }) };
    if ok { S_OK } else { E_NOINTERFACE }
}

pub(super) extern "system" fn file_add_ref(this: *mut File) -> u32 {
    // SAFETY: a live object of ours.
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

pub(super) extern "system" fn file_release(this: *mut File) -> u32 {
    // SAFETY: a live object of ours.
    let left = unsafe { &*this }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        file_close(this);
        // SAFETY: the last reference; made by `Box::into_raw`.
        drop(unsafe { Box::from_raw(this) });
        live_objects::freed("storage-file");
    }
    left
}

pub(super) extern "system" fn file_close(this: *mut File) {
    // SAFETY: a live object of ours.
    unsafe { &*this }.close();
}

/// A fresh duplicate the caller closes.
pub(super) extern "system" fn file_get_handle(this: *mut File) -> HANDLE {
    // SAFETY: a live object of ours.
    let handle = unsafe { &*this }.handle.lock().unwrap_or_else(|e| e.into_inner());
    if *handle == INVALID_HANDLE_VALUE {
        return INVALID_HANDLE_VALUE;
    }
    let mut out: HANDLE = INVALID_HANDLE_VALUE;
    // SAFETY: duplicating our own open handle into this process, under the
    // lock `Close` takes, so it cannot be closed meanwhile.
    let ok = unsafe { DuplicateHandle(GetCurrentProcess(), *handle, GetCurrentProcess(), &mut out, 0, 0, DUPLICATE_SAME_ACCESS) };
    if ok == 0 { INVALID_HANDLE_VALUE } else { out }
}
