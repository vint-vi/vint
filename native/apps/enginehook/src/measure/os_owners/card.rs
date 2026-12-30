//! The graphics kernel's memory by what our calls were for: every allocation
//! any library of the process asks Windows' graphics kernel for, card and
//! shared memory alike (the call does not say which), with the size of its
//! address mapping. This is what puts the driver's own blocks under a name.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use enginehook_telemetry::doing;

use super::Row;
use super::table::Blocks;

/// Allocations by kernel handle: the work, and the bytes mapped (0: not yet).
static HELD: Blocks<16> = Blocks::new();
/// Card memory the CPU sees, by the base of its pages: whose it is, and the
/// handle ([`HELD`] says whether it still lives). The kernel makes these pages
/// itself, so no call of `ntdll.dll` tells of them.
static SEEN: Blocks<16> = Blocks::new();
/// Resources destroyed whole: their allocations stay in the figures.
static WHOLE: AtomicU64 = AtomicU64::new(0);
static INSTALLED: AtomicU32 = AtomicU32::new(0);

static CREATE: AtomicUsize = AtomicUsize::new(0);
static MAP: AtomicUsize = AtomicUsize::new(0);
static DESTROY: AtomicUsize = AtomicUsize::new(0);
static LOCK: AtomicUsize = AtomicUsize::new(0);

const ENTRIES: [&str; 4] = ["NtGdiDdDDICreateAllocation", "NtGdiDdDDIMapGpuVirtualAddress", "NtGdiDdDDIDestroyAllocation2", "NtGdiDdDDILock2"];

/// `D3DKMT_CREATEALLOCATION`, 64-bit: what is read of it.
#[repr(C)]
struct Create {
    _head: [u8; 44],
    count: u32,
    infos: *const Info,
}

/// `D3DDDI_ALLOCATIONINFO2`.
#[repr(C)]
struct Info {
    handle: u32,
    _rest: [u8; 92],
}

/// `D3DDDI_MAPGPUVIRTUALADDRESS`.
#[repr(C)]
struct Map {
    _head: [u8; 32],
    handle: u32,
    _pad: u32,
    _first: u64,
    pages: u64,
}

/// `D3DKMT_DESTROYALLOCATION2`.
#[repr(C)]
struct Destroy {
    _device: u32,
    _resource: u32,
    handles: *const u32,
    count: u32,
}

/// `D3DKMT_LOCK2`.
#[repr(C)]
struct Lock {
    _device: u32,
    handle: u32,
    _flags: u32,
    _pad: u32,
    data: usize,
}

fn original(at: &AtomicUsize) -> unsafe extern "system-unwind" fn(*const c_void) -> i32 {
    // SAFETY: `detour_export` stored the moved entry of the very function
    // before the first call could reach the hook.
    unsafe { std::mem::transmute(at.load(Ordering::Acquire)) }
}

unsafe extern "system-unwind" fn create(call: *const c_void) -> i32 {
    // SAFETY: the caller's own argument.
    let status = unsafe { original(&CREATE)(call) };
    if status >= 0 {
        let what = doing::get() & doing::DOING;
        // SAFETY: the kernel accepted the structure and filled its handles.
        let infos = unsafe {
            let call = &*call.cast::<Create>();
            if call.infos.is_null() { &[] } else { std::slice::from_raw_parts(call.infos, call.count as usize) }
        };
        for info in infos {
            if let (true, old) = HELD.add(info.handle as usize, what as u16, 0) {
                if let Some(old) = old {
                    doing::card_moved(old.owner as usize, -1, -(old.value as i64));
                }
                doing::card_moved(what, 1, 0);
            }
        }
    }
    status
}

unsafe extern "system-unwind" fn map(call: *const c_void) -> i32 {
    // SAFETY: the caller's own argument.
    let status = unsafe { original(&MAP)(call) };
    if status >= 0 {
        // SAFETY: the kernel accepted the structure.
        let call = unsafe { &*call.cast::<Map>() };
        let bytes = call.pages << 12;
        if let Some(held) = HELD.get(call.handle as usize).filter(|h| h.value < bytes) {
            HELD.add(call.handle as usize, held.owner, bytes);
            doing::card_moved(held.owner as usize, 0, (bytes - held.value) as i64);
        }
    }
    status
}

unsafe extern "system-unwind" fn destroy(call: *const c_void) -> i32 {
    // SAFETY: the caller's structure, read before the kernel frees the handles
    // for others to get.
    let handles = unsafe {
        let call = &*call.cast::<Destroy>();
        if call.handles.is_null() { &[] } else { std::slice::from_raw_parts(call.handles, call.count as usize) }
    };
    if handles.is_empty() {
        WHOLE.fetch_add(1, Ordering::Relaxed);
    }
    for &handle in handles {
        if let Some(held) = HELD.take(handle as usize) {
            doing::card_moved(held.owner as usize, -1, -(held.value as i64));
        }
    }
    // SAFETY: the caller's own argument.
    unsafe { original(&DESTROY)(call) }
}

unsafe extern "system-unwind" fn lock(call: *const c_void) -> i32 {
    // SAFETY: the caller's own argument.
    let status = unsafe { original(&LOCK)(call) };
    if status >= 0 {
        // SAFETY: the kernel accepted the structure and wrote its address.
        let call = unsafe { &*call.cast::<Lock>() };
        if let (Some(held), Some(base)) = (HELD.get(call.handle as usize), super::allocation(call.data)) {
            SEEN.add(base, held.owner, u64::from(call.handle));
        }
    }
    status
}

/// What the card memory whose pages start at `base` was asked for.
pub(super) fn seen(base: usize) -> Option<&'static str> {
    let seen = SEEN.get(base)?;
    let held = HELD.get(seen.value as usize)?;
    doing::NAMES.get(held.owner as usize).copied()
}

/// The bases of the tables' own pages.
pub(super) fn own_pages() -> impl Iterator<Item = usize> {
    HELD.own_pages().into_iter().chain(SEEN.own_pages())
}

/// Leads the entries here; before the device opens.
pub(super) fn install() {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExA};
    // SAFETY: a system library the first device loads anyway.
    let library = unsafe { LoadLibraryExA(c"win32u.dll".as_ptr().cast(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if library.is_null() {
        return;
    }
    let hooks = [(create as *const () as usize, &CREATE), (map as *const () as usize, &MAP), (destroy as *const () as usize, &DESTROY), (lock as *const () as usize, &LOCK)];
    for (bit, (name, (hook, original))) in ENTRIES.iter().zip(hooks).enumerate() {
        let name = std::ffi::CString::new(*name).expect("no zero in it");
        // SAFETY: a loaded module and a terminated name.
        let Some(target) = (unsafe { GetProcAddress(library, name.as_ptr().cast()) }) else { continue };
        // SAFETY: an export's first instruction; the hook has its signature.
        if unsafe { enginehook_seam::detour_export(target as usize, hook, original) }.is_ok() {
            INSTALLED.fetch_or(1 << bit, Ordering::Relaxed);
        }
    }
}

pub(super) fn left_out() -> impl Iterator<Item = &'static str> {
    let installed = INSTALLED.load(Ordering::Relaxed);
    ENTRIES.into_iter().enumerate().filter(move |(bit, _)| installed & 1 << bit == 0).map(|(_, name)| name)
}

/// Live blocks and bytes by work, and the resources whose end was not told.
pub(super) fn rows() -> Vec<Row> {
    let all = doing::ALL.iter().zip(doing::NAMES).map(|(&what, name)| (name, doing::card(what)));
    let whole = ("resources destroyed whole (still counted)", (WHOLE.load(Ordering::Relaxed), 0));
    all.chain([whole]).filter(|(_, (blocks, _))| *blocks != 0).map(|(name, (blocks, bytes))| Row { name: name.into(), blocks, bytes }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernel_structures_lie_as_windows_has_them() {
        use std::mem::offset_of;
        assert_eq!((offset_of!(Create, count), offset_of!(Create, infos), size_of::<Info>()), (44, 48, 96));
        assert_eq!((offset_of!(Map, handle), offset_of!(Map, pages)), (32, 48));
        assert_eq!((offset_of!(Lock, handle), offset_of!(Lock, data)), (4, 16));
        assert_eq!((offset_of!(Destroy, handles), offset_of!(Destroy, count)), (8, 16));
    }
}
