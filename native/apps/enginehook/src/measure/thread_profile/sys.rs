//! The Win32 and NT queries of the profiler. Every query is read-only and
//! tolerates a thread that exited since the snapshot (it answers `None`).

use std::collections::HashMap;

use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
use windows_sys::Wdk::System::Threading::NtQueryInformationThread;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows_sys::Win32::System::Memory::{MEM_FREE, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, VirtualQuery};
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, K32GetMappedFileNameW, K32GetPerformanceInfo, K32QueryWorkingSet, K32QueryWorkingSetEx, PERFORMANCE_INFORMATION,
    PROCESS_MEMORY_COUNTERS_EX2, PSAPI_WORKING_SET_EX_INFORMATION,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetProcessHandleCount, GetThreadDescription, GetThreadIdealProcessorEx, GetThreadTimes,
    OpenThread,
};
use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

use super::{ProcMem, Region, Sample};

const THREAD_QUERY_INFORMATION: u32 = 0x40;
const THREAD_QUERY_LIMITED_INFORMATION: u32 = 0x800;
const THREAD_BASIC_INFORMATION: i32 = 0;
const THREAD_WIN32_START_ADDRESS: i32 = 9;
const SYSTEM_PROCESS_INFORMATION: i32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

/// Ids of the threads of this process now.
pub fn thread_ids() -> Vec<u32> {
    let mut ids = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return ids;
        }
        let pid = GetCurrentProcessId();
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                ids.push(entry.th32ThreadID);
            }
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    ids
}

fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn description(handle: HANDLE) -> String {
    unsafe {
        let mut text: *mut u16 = std::ptr::null_mut();
        if GetThreadDescription(handle, &mut text) < 0 || text.is_null() {
            return String::new();
        }
        let mut len = 0;
        while *text.add(len) != 0 {
            len += 1;
        }
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        name
    }
}

/// Counters of thread `tid`; the context-switch count is filled by the caller.
pub fn sample(tid: u32) -> Option<Sample> {
    unsafe {
        let handle = OpenThread(THREAD_QUERY_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        let handle = if handle.is_null() {
            OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid)
        } else {
            handle
        };
        if handle.is_null() {
            return None;
        }
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        let timed = GetThreadTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        let mut cycles = 0u64;
        QueryThreadCycleTime(handle, &mut cycles);
        let mut start = 0usize;
        NtQueryInformationThread(
            handle,
            THREAD_WIN32_START_ADDRESS,
            (&mut start as *mut usize).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        );
        // x64 THREAD_BASIC_INFORMATION: affinity mask at 32, priority at 40.
        let mut basic = [0u64; 6];
        let basic_ok = NtQueryInformationThread(
            handle,
            THREAD_BASIC_INFORMATION,
            basic.as_mut_ptr().cast(),
            size_of::<[u64; 6]>() as u32,
            std::ptr::null_mut(),
        ) >= 0;
        let mut ideal = std::mem::zeroed::<windows_sys::Win32::System::Kernel::PROCESSOR_NUMBER>();
        let ideal_ok = GetThreadIdealProcessorEx(handle, &mut ideal) != 0 && ideal.Group == 0;
        let name = description(handle);
        CloseHandle(handle);
        if !timed {
            return None;
        }
        Some(Sample {
            tid,
            name,
            start,
            user: ticks(user),
            kernel: ticks(kernel),
            cycles,
            switches: 0,
            priority: if basic_ok { basic[5] as u32 as i32 } else { 0 },
            mask: if basic_ok { basic[4] as usize } else { 0 },
            ideal: ideal_ok.then_some(u16::from(ideal.Number)),
        })
    }
}

/// Context switches of every thread of this process, by thread id, from the
/// system process list (x64 layout: process record 0x100 bytes, then 0x50-byte
/// thread records). Empty when the list cannot be read.
pub fn context_switches(buffer: &mut Vec<u8>) -> HashMap<u32, u64> {
    const PROCESS_ID: usize = 0x50;
    const THREADS: usize = 0x100;
    const THREAD_RECORD: usize = 0x50;
    const THREAD_ID: usize = 0x30;
    const SWITCHES: usize = 0x40;
    let mut found = HashMap::new();
    let mut needed = 0u32;
    for _ in 0..4 {
        if buffer.len() < 1 << 20 {
            buffer.resize(1 << 20, 0);
        }
        let status = unsafe {
            NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut needed)
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            buffer.resize(needed as usize + (256 << 10), 0);
            continue;
        }
        if status < 0 {
            return found;
        }
        let pid = unsafe { GetCurrentProcessId() } as usize;
        let read_u32 = |at: usize| u32::from_le_bytes(buffer[at..at + 4].try_into().unwrap());
        let read_u64 = |at: usize| u64::from_le_bytes(buffer[at..at + 8].try_into().unwrap());
        let mut at = 0usize;
        while at + THREADS <= buffer.len() {
            if read_u64(at + PROCESS_ID) as usize == pid {
                let count = read_u32(at + 4) as usize;
                for n in 0..count {
                    let record = at + THREADS + n * THREAD_RECORD;
                    if record + THREAD_RECORD > buffer.len() {
                        break;
                    }
                    found.insert(read_u64(record + THREAD_ID) as u32, u64::from(read_u32(record + SWITCHES)));
                }
                break;
            }
            match read_u32(at) {
                0 => break,
                next => at += next as usize,
            }
        }
        return found;
    }
    found
}

/// Base and file name of the host module containing `addr`.
pub fn module_of(addr: usize) -> Option<(usize, String)> {
    unsafe {
        let mut module = std::ptr::null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        if GetModuleHandleExW(flags, addr as *const u16, &mut module) == 0 || module.is_null() {
            return None;
        }
        let mut path = [0u16; 520];
        let len = GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) as usize;
        if len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&path[..len]);
        let name = full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string();
        Some((module as usize, name))
    }
}

/// The title image's base and `SizeOfImage`, from the host's recorded base.
pub fn title_range() -> Option<(usize, usize)> {
    Some(image_range(enginehook_hle::runtime::main_image()?))
}

/// This program's image: base and `SizeOfImage`.
pub fn own_image() -> (usize, usize) {
    // SAFETY: a null name answers the program's own module, always loaded.
    image_range(unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as usize)
}

/// This program's file, its link time stamp and `SizeOfImage`: which build's
/// symbols name its addresses.
pub fn own_file() -> (String, u32, usize) {
    let (base, size) = own_image();
    // SAFETY: the headers of the program's own image, always mapped.
    let stamp = unsafe {
        let header = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((header + 8) as *const u32).read_unaligned()
    };
    let file = std::env::current_exe().unwrap_or_default();
    (file.file_name().unwrap_or_default().to_string_lossy().into_owned(), stamp, size)
}

/// The calling thread's id.
pub fn own_thread() -> u32 {
    // SAFETY: no arguments.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// Base and `SizeOfImage` of the image loaded at `base`.
fn image_range(base: usize) -> (usize, usize) {
    unsafe {
        let pe = (base + 0x3c) as *const u32;
        let header = base + pe.read_unaligned() as usize;
        // PE signature, 20-byte file header, then SizeOfImage at +56 of the optional header.
        let size = ((header + 4 + 20 + 56) as *const u32).read_unaligned() as usize;
        (base, size)
    }
}

/// The process's memory counters.
pub fn process_memory() -> Option<ProcMem> {
    unsafe {
        let mut counters: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
        counters.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        if GetProcessMemoryInfo(GetCurrentProcess(), (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX2).cast(), counters.cb) == 0 {
            return None;
        }
        Some(ProcMem {
            private: counters.PrivateUsage as u64,
            working_set: counters.WorkingSetSize as u64,
            private_working_set: counters.PrivateWorkingSetSize as u64,
            peak_working_set: counters.PeakWorkingSetSize as u64,
            commit_peak: counters.PeakPagefileUsage as u64,
        })
    }
}

/// Every MEM_PRIVATE region of the address space (free space is skipped).
pub fn private_regions() -> Vec<Region> {
    regions().into_iter().filter(|(kind, _)| *kind == MEM_PRIVATE).map(|(_, region)| region).collect()
}

/// Every region of the address space with its type (`MEM_PRIVATE`,
/// `MEM_MAPPED` or `MEM_IMAGE`), free space skipped.
pub fn regions() -> Vec<(u32, Region)> {
    let mut regions = Vec::new();
    let mut address = 0usize;
    unsafe {
        loop {
            let mut info: MEMORY_BASIC_INFORMATION = std::mem::zeroed();
            if VirtualQuery(address as *const _, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) == 0 {
                break;
            }
            if info.State != MEM_FREE {
                regions.push((info.Type, Region {
                    base: info.BaseAddress as usize,
                    alloc_base: info.AllocationBase as usize,
                    size: info.RegionSize,
                    protect: info.Protect,
                    state: info.State,
                }));
            }
            match (info.BaseAddress as usize).checked_add(info.RegionSize) {
                Some(next) if next > address => address = next,
                _ => break,
            }
        }
    }
    regions
}

/// The sorted page addresses of the process's working set (one
/// `QueryWorkingSet`, retried with the size it reports). Empty when the
/// query fails.
pub fn resident_pages() -> Vec<usize> {
    const ERROR_BAD_LENGTH: u32 = 24;
    let estimate = process_memory().map_or(0, |m| m.working_set as usize / super::RESIDENT_PAGE);
    // Entry 0 is the count, then one entry per page.
    let mut buffer = vec![0usize; estimate + (64 << 10) + 1];
    for _ in 0..4 {
        let bytes = (buffer.len() * size_of::<usize>()) as u32;
        // SAFETY: `buffer` is writable for `bytes` bytes and outlives the call.
        let ok = unsafe { K32QueryWorkingSet(GetCurrentProcess(), buffer.as_mut_ptr().cast(), bytes) } != 0;
        let count = buffer[0];
        if ok {
            let mut pages: Vec<usize> =
                buffer[1..=count.min(buffer.len() - 1)].iter().map(|e| e & !(super::RESIDENT_PAGE - 1)).collect();
            pages.sort_unstable();
            return pages;
        }
        // SAFETY: plain thread-local error read.
        if unsafe { windows_sys::Win32::Foundation::GetLastError() } != ERROR_BAD_LENGTH {
            return Vec::new();
        }
        buffer = vec![0usize; count + (64 << 10) + 1];
    }
    Vec::new()
}

/// Bytes of `[base, base + size)` in the process's working set, and those of
/// them only this process holds. Asked [`ASKED`] pages at a time into a fixed
/// buffer, so the query holds the working set's lock briefly and adds nothing
/// to what it measures.
///
/// `kinds` is given for video memory: it gets the bytes the query calls valid,
/// by what their pages say of themselves ([`page_kind`]). Of those only the
/// ones with [`LISTED`] are counted: the others are mapped into the process
/// and are not in its working set.
pub fn resident(base: usize, size: usize, mut kinds: Option<&mut std::collections::BTreeMap<u32, u64>>) -> (u64, u64) {
    const ASKED: usize = 1024;
    // SAFETY: plain data, zero is a valid value.
    let mut pages: [PSAPI_WORKING_SET_EX_INFORMATION; ASKED] = unsafe { std::mem::zeroed() };
    let (mut held, mut own) = (0u64, 0u64);
    for first in (0..size / super::RESIDENT_PAGE).step_by(ASKED) {
        let count = (size / super::RESIDENT_PAGE - first).min(ASKED);
        for (i, page) in pages[..count].iter_mut().enumerate() {
            page.VirtualAddress = (base + (first + i) * super::RESIDENT_PAGE) as *mut _;
            page.VirtualAttributes.Flags = 0;
        }
        let bytes = (count * size_of::<PSAPI_WORKING_SET_EX_INFORMATION>()) as u32;
        // SAFETY: `pages` is writable for `bytes` bytes.
        if unsafe { K32QueryWorkingSetEx(GetCurrentProcess(), pages.as_mut_ptr().cast(), bytes) } == 0 {
            continue;
        }
        for page in &pages[..count] {
            // SAFETY: the query wrote the flags form of the union.
            let flags = unsafe { page.VirtualAttributes.Flags };
            // Bit 0: in the working set. Bit 15: a page that can be shared.
            let listed = kinds.is_none() || flags as u32 & LISTED != 0;
            held += u64::from(flags & 1 != 0 && listed);
            own += u64::from(flags & 0x8001 == 1);
            if flags & 1 != 0 && let Some(kinds) = kinds.as_deref_mut() {
                *kinds.entry(page_kind(flags as u32)).or_default() += super::RESIDENT_PAGE as u64;
            }
        }
    }
    (held * super::RESIDENT_PAGE as u64, own * super::RESIDENT_PAGE as u64)
}

/// Takes `[base, base + size)` out of the working set. Its content stays in
/// memory; the next touch of a page maps it back.
pub fn rest(base: usize, size: usize) {
    // SAFETY: changes no content or protection. For pages that were never
    // locked the call fails with `ERROR_NOT_LOCKED` and does exactly this; a
    // range freed meanwhile is refused.
    unsafe { windows_sys::Win32::System::Memory::VirtualUnlock(base as *const _, size) };
}

/// One of the bits the OS keeps for itself; no header names it. In the run the
/// valid video pages without it were, in each of eight walks and within 3 %,
/// what the rows held over the working set (3.6 GiB). If it means something
/// else elsewhere, the RAM total no longer closes.
const LISTED: u32 = 1 << 26;

/// The attributes of a page in RAM without the valid bit and the NUMA node:
/// share count (bits 1-3), protection (4-14), shared (15), locked (22), large
/// page (23), the system's own (24-30), bad (31).
pub fn page_kind(flags: u32) -> u32 {
    const NODE: u32 = 0x3F << 16;
    flags & !(1 | NODE)
}

/// The file name behind the mapping at `base`; `None` for memory no file
/// backs.
pub fn mapped_name(base: usize) -> Option<String> {
    let mut path = [0u16; 520];
    // SAFETY: a writable buffer of the length passed.
    let len = unsafe { K32GetMappedFileNameW(GetCurrentProcess(), base as *const _, path.as_mut_ptr(), path.len() as u32) } as usize;
    let full = String::from_utf16_lossy(&path[..len.min(path.len())]);
    (len != 0).then(|| full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string())
}

/// The machine's physical memory, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Physical {
    pub total: u64,
    pub available: u64,
    pub kernel_paged: u64,
    pub kernel_nonpaged: u64,
}

pub fn physical() -> Option<Physical> {
    // SAFETY: plain data; the call writes a record of the size passed.
    unsafe {
        let mut info: PERFORMANCE_INFORMATION = std::mem::zeroed();
        let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
        info.cb = size;
        (K32GetPerformanceInfo(&mut info, size) != 0).then(|| {
            let bytes = |pages: usize| (pages * info.PageSize) as u64;
            Physical {
                total: bytes(info.PhysicalTotal),
                available: bytes(info.PhysicalAvailable),
                kernel_paged: bytes(info.KernelPaged),
                kernel_nonpaged: bytes(info.KernelNonpaged),
            }
        })
    }
}

/// The handle of the process's own heap.
pub fn process_heap() -> usize {
    // SAFETY: no arguments; answers this process's heap.
    unsafe { windows_sys::Win32::System::Memory::GetProcessHeap() as usize }
}

/// The first `N` words at `base`, `None` when they cannot be read. The OS
/// copies them, so an allocation freed meanwhile is an answer, not a fault.
pub fn read_words<const N: usize>(base: usize) -> Option<[usize; N]> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    let mut words = [0usize; N];
    // SAFETY: `words` is writable for its size; the OS checks the source.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), base as *const _, words.as_mut_ptr().cast(), size_of_val(&words), std::ptr::null_mut())
    };
    (ok != 0).then_some(words)
}

/// Open handles of the process (files, events, threads, mappings).
pub fn handle_count() -> u64 {
    let mut count = 0u32;
    // SAFETY: `count` is writable.
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
    u64::from(count)
}

/// `(allocated, committed)` bytes of the heap `heap`. Walks it under its
/// lock (tens of milliseconds for a large heap).
pub fn heap_summary(heap: usize) -> Option<(u64, u64)> {
    use windows_sys::Win32::System::Memory::{HEAP_SUMMARY, HeapSummary};
    let mut summary = HEAP_SUMMARY { cb: size_of::<HEAP_SUMMARY>() as u32, cbAllocated: 0, cbCommitted: 0, cbReserved: 0, cbMaxReserve: 0 };
    // SAFETY: `heap` is a live heap of this process and `summary` is writable.
    (unsafe { HeapSummary(heap as HANDLE, 0, &mut summary) } != 0).then_some((summary.cbAllocated as u64, summary.cbCommitted as u64))
}
