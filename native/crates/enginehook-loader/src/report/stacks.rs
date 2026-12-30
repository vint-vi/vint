use std::ffi::c_void;

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationThread, ThreadBasicInformation, ThreadQuerySetWin32StartAddress,
};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_FULL_AMD64, GetThreadContext, ReadProcessMemory,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, OpenThread, ResumeThread,
    SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

use enginehook_contract::stack_copy::StackCopy;

use crate::report::crash::{MAX_FRAMES, locate, unwind_copy};

const COPY_BYTES: usize = 512 << 10;
const COPY_SLACK: usize = 64 << 10;

thread_local! {
    static COPY: std::cell::RefCell<StackCopy> = std::cell::RefCell::new(StackCopy::new(COPY_BYTES, COPY_SLACK));
}

pub fn dump_stacks_on_schedule() {
    let Ok(list) = std::env::var("ENGINEHOOK_STACKS") else {
        return;
    };
    let times = schedule(&list);
    let start = std::time::Instant::now();
    std::thread::spawn(move || {
        for at in times {
            std::thread::sleep(at.saturating_sub(start.elapsed()));
            dump_stacks();
        }
    });
}

fn schedule(list: &str) -> Vec<std::time::Duration> {
    let mut times: Vec<_> = list
        .split(',')
        .filter_map(|t| t.trim().parse::<f64>().ok())
        .filter(|t| !t.is_nan())
        .filter_map(|t| std::time::Duration::try_from_secs_f64(t.max(0.0)).ok())
        .collect();
    times.sort();
    times
}

#[repr(C)]
struct BasicInfo {
    exit_status: i32,
    teb: *const usize,
    client_id: [usize; 2],
    affinity: usize,
    priority: i32,
    base_priority: i32,
}

#[repr(C, align(16))]
struct Aligned(CONTEXT);

pub(crate) fn other_threads() -> Vec<u32> {
    let (me, process, snapshot) = unsafe {
        (
            GetCurrentThreadId(),
            GetCurrentProcessId(),
            CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0),
        )
    };
    if snapshot == INVALID_HANDLE_VALUE {
        return Vec::new();
    }
    let mut ids = Vec::new();
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    unsafe { CloseHandle(snapshot) };
    ids
}

pub fn dump_stacks() {
    let ids = other_threads();
    eprintln!("EngineHook: stacks of {} threads", ids.len());
    for id in ids {
        let thread = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                id,
            )
        };
        if thread.is_null() {
            continue;
        }
        let (frames, (priority, base, affinity)) = frames_of(thread);
        eprintln!(
            "  thread {id} \"{}\" start {} priority {priority} (base {base}) affinity {affinity:#x}",
            name_of(thread),
            locate(start_of(thread))
        );
        for (i, pc) in frames.into_iter().enumerate() {
            eprintln!("    #{i:<2} {}", locate(pc as usize));
        }
        unsafe { CloseHandle(thread) };
    }
}

pub(crate) fn frames_of(thread: HANDLE) -> (Vec<u64>, (i32, i32, usize)) {
    let mut frames = Vec::with_capacity(MAX_FRAMES);
    COPY.with(|_| ());
    let mut info: BasicInfo = BasicInfo {
        exit_status: 0,
        teb: std::ptr::null(),
        client_id: [0; 2],
        affinity: 0,
        priority: 0,
        base_priority: 0,
    };
    if unsafe { SuspendThread(thread) } == u32::MAX {
        return (frames, (0, 0, 0));
    }
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            ThreadBasicInformation,
            (&raw mut info).cast(),
            size_of::<BasicInfo>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status != 0 || info.teb.is_null() {
        unsafe { ResumeThread(thread) };
        return (frames, (0, 0, 0));
    }
    let (high, low) = stack_range(info.teb);
    let mut context = Aligned(unsafe { std::mem::zeroed() });
    context.0.ContextFlags = CONTEXT_FULL_AMD64;
    let _ = (low, high);
    let copied = COPY.with(|copy| {
        let mut copy = copy.borrow_mut();
        let mut got = None;
        unsafe {
            if GetThreadContext(thread, &mut context.0) != 0 {
                let rsp = context.0.Rsp as usize;
                let want = high.saturating_sub(rsp).min(copy.room());
                let to = copy.begin(rsp);
                let mut read = 0usize;
                let ok = rsp >= low
                    && want > 0
                    && ReadProcessMemory(GetCurrentProcess(), rsp as *const c_void, to.cast(), want, &mut read) != 0;
                got = Some(if ok { want } else { read });
            }
            ResumeThread(thread);
        }
        if let Some(len) = got {
            copy.end(len);
            unwind_copy(context.0, &copy, &mut frames, MAX_FRAMES);
        }
        got.is_some()
    });
    let _ = copied;
    (frames, (info.priority, info.base_priority, info.affinity))
}

/// The base and the limit of the stack of the thread with this TEB; zeros when
/// the thread is ending and its TEB is gone (an open handle does not keep it).
pub(crate) fn stack_range(teb: *const usize) -> (usize, usize) {
    let (mut range, mut read) = ([0usize; 2], 0usize);
    // SAFETY: a 16-byte out record; the call fails on an unmapped source.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), teb.wrapping_add(1).cast(), (&raw mut range).cast(), size_of_val(&range), &mut read)
    };
    if ok != 0 && read == size_of_val(&range) { (range[0], range[1]) } else { (0, 0) }
}

pub(crate) fn start_of(thread: HANDLE) -> usize {
    let mut start = 0usize;
    unsafe {
        NtQueryInformationThread(
            thread,
            ThreadQuerySetWin32StartAddress,
            (&raw mut start).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    start
}

pub(crate) fn name_of(thread: HANDLE) -> String {
    let mut name = std::ptr::null_mut();
    unsafe {
        if GetThreadDescription(thread, &mut name) < 0 || name.is_null() {
            return String::new();
        }
        let len = (0..).take_while(|&i| *name.add(i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
        LocalFree(name.cast::<c_void>());
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Saves XMM6 on its stack, loads a known value, then calls
    // `rcx(rdx, slot)`, `slot` being the address of the saved register.
    std::arch::global_asm!(
        ".globl enginehook_test_saves_xmm",
        ".seh_proc enginehook_test_saves_xmm",
        "enginehook_test_saves_xmm:",
        "push rbx",
        ".seh_pushreg rbx",
        "sub rsp, 0x40",
        ".seh_stackalloc 0x40",
        "movaps [rsp + 0x20], xmm6",
        ".seh_savexmm xmm6, 0x20",
        ".seh_endprologue",
        "mov rax, rcx",
        "mov rcx, rdx",
        "lea rdx, [rsp + 0x20]",
        "call rax",
        "nop",
        "movaps xmm6, [rsp + 0x20]",
        "add rsp, 0x40",
        "pop rbx",
        "ret",
        ".seh_endproc",
    );
    unsafe extern "system" {
        fn enginehook_test_saves_xmm(f: extern "system" fn(*const core::ffi::c_void, usize), park: *const core::ffi::c_void);
    }

    struct Park {
        ready: std::sync::mpsc::Sender<(u32, usize)>,
        go_on: std::sync::mpsc::Receiver<()>,
    }

    extern "system" fn park(park: *const core::ffi::c_void, slot: usize) {
        // SAFETY: the parked thread's own value, alive around the call.
        let park = unsafe { &*park.cast::<Park>() };
        // SAFETY: no arguments.
        park.ready.send((unsafe { GetCurrentThreadId() }, slot)).unwrap();
        park.go_on.recv().ok();
    }

    /// A blocked thread's stack pointer is 8 modulo 16, and a function up
    /// its stack saved an XMM register: in the copy the slot is still
    /// aligned, and the walk goes through that function to its caller.
    #[test]
    fn a_saved_xmm_register_stays_aligned_in_the_copy() {
        let (ready, parked) = std::sync::mpsc::channel();
        let (release, go_on) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let state = Park { ready, go_on };
            // SAFETY: the function above, with the callback it calls.
            unsafe { enginehook_test_saves_xmm(park, (&raw const state).cast()) };
        });
        let (id, slot) = parked.recv().unwrap();
        assert_eq!(slot % 16, 0);
        std::thread::sleep(std::time::Duration::from_millis(50));
        // SAFETY: a thread of this process.
        let handle = unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id) };
        assert!(!handle.is_null());
        let (frames, _) = frames_of(handle);
        COPY.with_borrow(|copy| {
            let (rsp, len) = copy.original();
            assert_eq!(rsp % 16, 8, "blocked in a system call");
            assert_eq!(copy.low() % 16, rsp % 16);
            let at = copy.moved(slot as u64);
            assert!(len > slot - rsp && at != slot as u64, "the slot is in the copy");
            assert_eq!(at % 16, 0);
        });
        let function = enginehook_test_saves_xmm as *const () as u64;
        let inside = frames.iter().position(|pc| (function..function + 0x40).contains(pc)).expect("the function is on the walk");
        assert!(frames.len() > inside + 3, "its callers too: {frames:x?}");
        // SAFETY: opened above.
        unsafe { CloseHandle(handle) };
        release.send(()).unwrap();
        thread.join().unwrap();
    }

    #[test]
    fn another_threads_stack_unwinds_to_its_start() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let parked = std::thread::spawn(move || {
            tx.send(unsafe { GetCurrentThreadId() }).unwrap();
            stop_rx.recv().ok();
        });
        let id = rx.recv().unwrap();
        let thread = unsafe {
            OpenThread(
                THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                0,
                id,
            )
        };
        assert!(!thread.is_null());
        let (frames, _) = frames_of(thread);
        assert!(frames.len() >= 3, "{frames:?}");
        assert!(start_of(thread) != 0);
        unsafe { CloseHandle(thread) };
        dump_stacks();
        stop_tx.send(()).unwrap();
        parked.join().unwrap();
    }

    #[test]
    fn schedules_skip_times_out_of_range() {
        let secs = |list| {
            schedule(list)
                .iter()
                .map(|d| d.as_secs_f64())
                .collect::<Vec<_>>()
        };
        assert_eq!(secs("30, 5,x,-2,inf,NaN,1e20"), [0.0, 5.0, 30.0]);
        assert!(schedule("").is_empty());
    }
}
