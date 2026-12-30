//! The factory `IDStorageFactoryX2`: opens files, makes queues and status
//! arrays. One for the process.

use std::ffi::c_void;
use std::sync::atomic::AtomicU32;
use std::sync::Mutex;

use enginehook_contract::open_failures::{self, Asked, Code};
use enginehook_contract::refusal::{Refusal, Value, hex};
use enginehook_telemetry::count;
use windows_sys::Win32::Foundation::{GENERIC_READ, GetLastError, INVALID_HANDLE_VALUE, SetLastError};
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, OPEN_EXISTING};

use super::file::{FILE_CLOSED, FILE_VTBL, File};
use super::queue::Queue;
use super::status::Status;
use super::{E_INVALIDARG, E_NOINTERFACE, FACTORY_X2, FILE_X, Guid, IUNKNOWN, QUEUE_X1, STATUS_X, S_OK, Vtbl, boxed, iid_in, refuse};
use crate::dstorage::paths::resolve_path;

pub(super) const QUEUE_DESC: Refusal = Refusal::new("dstorage-queue-desc");

pub(super) const FACTORY_SLOT_9_UNPORTED: Refusal = Refusal::new("dstorage-factory-slot-9-unported");

/// Max queue capacity (`DSTORAGE_MAX_QUEUE_CAPACITY`).
pub(super) const MAX_CAPACITY: u16 = 0x2000;

#[repr(C)]
pub struct Factory {
    vtbl: &'static Vtbl<11>,
}

pub(super) static FACTORY_VTBL: Vtbl<11> = Vtbl([
    factory_query as *const (),
    factory_ref as *const (),
    factory_ref as *const (),
    factory_create_queue as *const (),
    factory_open_file as *const (),
    factory_create_status as *const (),
    factory_slot_6 as *const (),
    factory_debug_flags as *const (),
    factory_staging_size as *const (),
    factory_slot_9 as *const (),
    factory_create_queue1 as *const (),
]);

pub(super) static FACTORY: Factory = Factory { vtbl: &FACTORY_VTBL };

/// The one process-wide factory (a singleton: its refcount is constant).
pub fn factory() -> *mut c_void {
    (&raw const FACTORY).cast_mut().cast()
}

pub(super) extern "system" fn factory_query(this: *mut c_void, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let ok = iid_in(iid, &[IUNKNOWN, FACTORY_X2]);
    // SAFETY: caller's out pointer.
    unsafe { out.write(if ok { this } else { std::ptr::null_mut() }) };
    if ok { S_OK } else { E_NOINTERFACE }
}

pub(super) extern "system" fn factory_ref(_: *mut c_void) -> u32 {
    1
}

/// `DSTORAGE_QUEUE_DESC1`; `DSTORAGE_QUEUE_DESC` is its prefix.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct QueueDesc1 {
    pub source_type: u64,
    pub capacity: u16,
    pub priority: i8,
    pub name: *const u8,
    pub options: u64,
}

pub(super) extern "system" fn factory_create_queue(_: *mut c_void, desc: *const QueueDesc1, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: a `DSTORAGE_QUEUE_DESC` is the 24-byte prefix of the DESC1
    // (no options field: the option-less create has options 0).
    let desc = unsafe {
        QueueDesc1 {
            source_type: (*desc).source_type,
            capacity: (*desc).capacity,
            priority: (*desc).priority,
            name: (*desc).name,
            options: 0,
        }
    };
    create_queue(&desc, iid, out)
}

pub(super) extern "system" fn factory_create_queue1(_: *mut c_void, desc: *const QueueDesc1, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: the engine's 32-byte stack descriptor.
    create_queue(unsafe { &*desc }, iid, out)
}

pub(super) fn create_queue(desc: &QueueDesc1, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if out.is_null() || !iid_in(iid, &[IUNKNOWN, QUEUE_X1]) {
        return E_NOINTERFACE;
    }
    if desc.source_type != 0 || desc.capacity == 0 || desc.capacity > MAX_CAPACITY {
        refuse(QUEUE_DESC, &[
            ("object", Value::Name("queue")),
            ("source_type", Value::U(desc.source_type)),
            ("capacity", Value::U(u64::from(desc.capacity))),
            ("max_capacity", Value::U(u64::from(MAX_CAPACITY))),
            ("priority", Value::I(i64::from(desc.priority))),
            ("options", hex(desc.options)),
            ("name", hex(desc.name as u64)),
        ]);
    }
    count!(crate::dstorage::title::QUEUES);
    let queue = boxed("storage-queue", Queue::new(*desc));
    crate::dstorage::title::inflight::add_queue(queue);
    // SAFETY: caller's out pointer.
    unsafe { out.write(queue.cast()) };
    S_OK
}

pub(super) extern "system" fn factory_open_file(_: *mut c_void, path: *const u16, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if out.is_null() || path.is_null() {
        return E_INVALIDARG;
    }
    // SAFETY: caller's out pointer.
    unsafe { out.write(std::ptr::null_mut()) };
    if !iid_in(iid, &[IUNKNOWN, FILE_X]) {
        return E_NOINTERFACE;
    }
    // SAFETY: a NUL-terminated wide path (at most 256 units).
    let len = (0..32768).find(|&i| unsafe { *path.add(i) } == 0).unwrap_or(32768);
    // SAFETY: `len` units read just above.
    let wide = unsafe { std::slice::from_raw_parts(path, len) };
    let host = resolve_path(wide);
    let _kept = enginehook_telemetry::hitch::work("dstorage/file-open", 0);
    // SAFETY: a NUL-terminated host path.
    let handle = unsafe {
        CreateFileW(host.as_ptr(), GENERIC_READ, FILE_SHARE_READ, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_OVERLAPPED, std::ptr::null_mut())
    };
    if handle == INVALID_HANDLE_VALUE {
        // The OS's answer, which the engine handles. SAFETY: trivially.
        let error = unsafe { GetLastError() };
        let shown = String::from_utf16_lossy(host.strip_suffix(&[0]).unwrap_or(&host));
        open_failures::failed("DirectStorage::OpenFile", Asked::Open, &shown, Code::Win32(error));
        // SAFETY: trivially; the engine finds the value the open left.
        unsafe { SetLastError(error) };
        return (0x8007_0000 | (error & 0xFFFF)) as i32;
    }
    count!(crate::dstorage::title::FILES);
    let identity = crate::dstorage::texture_store::stored::file_identity(&host);
    let path = host.split(|&c| c == 0).next().unwrap_or(&[]).into();
    let file = boxed("storage-file", File { vtbl: &FILE_VTBL, refs: AtomicU32::new(1), handle: Mutex::new(handle), reads: AtomicU32::new(0), identity, path });
    // SAFETY: caller's out pointer.
    unsafe { out.write(file.cast()) };
    S_OK
}

/// A file object over the host file `path` that the host itself reads (the
/// `pieces` store's data file): opened like the title's, never released.
pub(in crate::dstorage) fn open_host_file(path: &std::path::Path) -> Result<*const File, Refusal> {
    use std::os::windows::ffi::OsStrExt;
    let host: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: a NUL-terminated host path.
    let handle = unsafe {
        CreateFileW(host.as_ptr(), GENERIC_READ, FILE_SHARE_READ, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_OVERLAPPED, std::ptr::null_mut())
    };
    if handle == INVALID_HANDLE_VALUE {
        // SAFETY: the calling thread's last error, right after the failed open.
        let os_error = unsafe { GetLastError() };
        tracing::error!(path = %path.display(), os_error, "dstorage: the host's own data file does not open");
        return Err(FILE_CLOSED);
    }
    let path = host[..host.len() - 1].into();
    Ok(boxed("storage-file", File { vtbl: &FILE_VTBL, refs: AtomicU32::new(1), handle: Mutex::new(handle), reads: AtomicU32::new(0), identity: 0, path }))
}

pub(super) extern "system" fn factory_create_status(_: *mut c_void, capacity: u32, _name: *const u8, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if out.is_null() || !iid_in(iid, &[IUNKNOWN, STATUS_X]) {
        return E_NOINTERFACE;
    }
    if capacity == 0 || capacity > u32::from(MAX_CAPACITY) {
        refuse(QUEUE_DESC, &[
            ("object", Value::Name("status-array")),
            ("capacity", Value::U(u64::from(capacity))),
            ("max_capacity", Value::U(u64::from(MAX_CAPACITY))),
        ]);
    }
    let status = boxed("storage-status", Status::new(capacity));
    crate::dstorage::title::inflight::add_status(status);
    // SAFETY: caller's out pointer.
    unsafe { out.write(status.cast()) };
    S_OK
}

/// The engine's affinity request is not applied to the queue workers
/// ([`crate::dstorage::title::worker`]): the OS schedules them like the title's own threads.
pub(super) extern "system" fn factory_slot_6(_: *mut c_void, _: u64) -> i32 {
    S_OK
}

pub(super) extern "system" fn factory_debug_flags(_: *mut c_void, _: u32) {}

/// The title's size is not used: its reads land in place or in the source
/// buffers of the decode pool, and the loads the GPU decodes go through the
/// storage backend's own staging
/// ([`crate::dstorage::texture_store::stored::STAGING`]).
pub(super) extern "system" fn factory_staging_size(_: *mut c_void, _: u32) -> i32 {
    S_OK
}

pub(super) extern "system" fn factory_slot_9(factory: *mut c_void, out: *mut c_void) {
    refuse(FACTORY_SLOT_9_UNPORTED, &[("factory", hex(factory as u64)), ("out", hex(out as u64))]);
}
