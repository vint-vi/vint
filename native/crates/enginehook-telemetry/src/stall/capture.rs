//! One sample of the process's threads: the thread list with scheduler
//! state, and each thread's stack.
//!
//! # Deadlock safety
//!
//! A suspended thread may hold any lock of the process: the heap, the
//! loader, a dbghelp or tracing lock, one of ours. While a thread is
//! suspended this module calls exactly `GetThreadContext` and
//! `ReadProcessMemory` (system calls): two words of the thread's TEB and its
//! stack, into a buffer allocated at [`Sampler::new`]; then `ResumeThread`,
//! which a drop guard also runs on any early exit. No allocation, lock, log, panic path or
//! loader call happens in between. Everything else (thread list, names,
//! start addresses, scheduler state, the unwind, symbols) runs while no
//! thread is suspended, and only one thread is suspended at a time.

use std::time::{Duration, Instant};

use enginehook_contract::stack_copy::StackCopy;

use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
use windows_sys::Wdk::System::Threading::NtQueryInformationThread;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_CONTROL_AMD64, CONTEXT_INTEGER_AMD64, GetThreadContext, IMAGE_RUNTIME_FUNCTION_ENTRY,
    ReadProcessMemory, RtlLookupFunctionEntry, RtlVirtualUnwind, UNW_FLAG_NHANDLER,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, OpenThread, ResumeThread, SuspendThread,
    THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

/// Bytes of a thread's stack copied at most (from `rsp` up).
pub const STACK_COPY: usize = 512 << 10;
/// Zeroed bytes after the copy: an unwind step reads a frame's saved
/// registers above `rsp`, so a walk stays inside the buffer.
const SLACK: usize = 64 << 10;
/// A truncated copy is walked only this far below its end: a frame larger
/// than the margin plus [`SLACK`] would read past the buffer.
const MARGIN: usize = 64 << 10;

const THREAD_BASIC_INFORMATION: i32 = 0;
const THREAD_WIN32_START_ADDRESS: i32 = 9;
const SYSTEM_PROCESS_INFORMATION: i32 = 5;
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

/// A thread's scheduler record from the system process list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sched {
    /// `KTHREAD_STATE` (5 = waiting).
    pub state: u32,
    /// `KWAIT_REASON` (meaningful when waiting).
    pub wait: u32,
    pub switches: u64,
}

/// One thread's stack: return addresses innermost first (frame 0 is the
/// thread's `rip`), and why the walk is short when it is (`note`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stack {
    pub frames: Vec<usize>,
    pub note: &'static str,
    /// How long the suspension took to come into effect and end. It waits for
    /// the thread's running kernel call: a long one names the thread that is
    /// held in the kernel, and its innermost frames name the call.
    pub held: Duration,
}

/// One thread in one sample.
#[derive(Clone, Debug, Default)]
pub struct ThreadSample {
    pub tid: u32,
    pub name: String,
    pub start: usize,
    pub sched: Option<Sched>,
    pub stack: Stack,
}

/// Gives each thread its scheduler record.
fn fill(threads: &mut [ThreadSample], sched: &[(u32, Sched)]) {
    for thread in threads {
        thread.sched = sched.iter().find(|(id, _)| *id == thread.tid).map(|(_, s)| *s);
    }
}

/// The x64 `CONTEXT` at the 16-byte alignment `GetThreadContext` needs.
#[repr(C, align(16))]
struct Context(CONTEXT);

/// Resumes the thread when dropped: the one path out of a suspension.
struct Suspended(HANDLE);

impl Drop for Suspended {
    fn drop(&mut self) {
        // SAFETY: a thread handle with THREAD_SUSPEND_RESUME that this
        // guard suspended once.
        unsafe { ResumeThread(self.0) };
    }
}

/// An open thread handle, closed when dropped.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: a handle this module opened.
        unsafe { CloseHandle(self.0) };
    }
}

/// The sampler: the stack buffer and the process-list buffer, allocated
/// once so a suspension never allocates.
pub struct Sampler {
    stack: StackCopy,
    system: Vec<u8>,
    own: u32,
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    pub fn new() -> Self {
        Self {
            stack: StackCopy::new(STACK_COPY, SLACK),
            system: vec![0u8; 1 << 20],
            // SAFETY: no arguments.
            own: unsafe { GetCurrentThreadId() },
        }
    }

    /// Every thread of the process but the calling one, each with its
    /// stack (at most `frames` frames). One suspension at a time. The threads
    /// `first` come first, before the thread list and the scheduler records
    /// are read: a pass over a hundred threads takes tens of milliseconds, and
    /// the threads the question is about must be seen as they stand now.
    pub fn sample(&mut self, frames: usize, first: &[u32]) -> Vec<ThreadSample> {
        let mut out = self.stacks_of(first, frames);
        let sched = self.scheduler();
        for tid in thread_ids() {
            if tid == self.own || out.iter().any(|seen| seen.tid == tid) {
                continue;
            }
            out.push(self.one(tid, frames));
        }
        fill(&mut out, &sched);
        out
    }

    /// Only the threads `tids`, in that order: their stacks, then the
    /// scheduler records (read after, so a state is a moment younger than
    /// its stack). A few suspensions and one system call: what a frame that
    /// is only late can bear.
    pub fn sample_of(&mut self, tids: &[u32], frames: usize) -> Vec<ThreadSample> {
        let mut out = self.stacks_of(tids, frames);
        let sched = self.scheduler();
        fill(&mut out, &sched);
        out
    }

    /// The stacks of `tids` in order, each once; not the calling thread, not
    /// the id 0, not a thread that is gone.
    fn stacks_of(&mut self, tids: &[u32], frames: usize) -> Vec<ThreadSample> {
        let mut out: Vec<ThreadSample> = Vec::with_capacity(tids.len());
        for &tid in tids {
            if tid == 0 || tid == self.own || out.iter().any(|seen| seen.tid == tid) {
                continue;
            }
            let thread = self.one(tid, frames);
            if thread.stack.note != "open-failed" {
                out.push(thread);
            }
        }
        out
    }

    fn one(&mut self, tid: u32, frames: usize) -> ThreadSample {
        let stack = self.stack(tid, frames);
        let (name, start) = identity(tid);
        ThreadSample { tid, name, start, sched: None, stack }
    }

    /// The stack of thread `tid` (not the calling thread), at most `most`
    /// frames.
    pub fn stack(&mut self, tid: u32, most: usize) -> Stack {
        let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION;
        // SAFETY: plain open of a thread of this process.
        let raw = unsafe { OpenThread(access, 0, tid) };
        if raw.is_null() {
            return Stack { frames: Vec::new(), note: "open-failed", ..Stack::default() };
        }
        let handle = Handle(raw);
        let Some(teb) = teb(handle.0) else {
            return Stack { frames: Vec::new(), note: "no-teb", ..Stack::default() };
        };
        // SAFETY: a zeroed CONTEXT is a valid out record.
        let mut context = Context(unsafe { std::mem::zeroed() });
        context.0.ContextFlags = CONTEXT_CONTROL_AMD64 | CONTEXT_INTEGER_AMD64;
        let start = Instant::now();
        let copy = self.suspended_copy(handle.0, teb, &mut context);
        let held = start.elapsed();
        match copy {
            Ok(copy) => Stack { held, ..self.walk(&mut context.0, copy, most) },
            Err(note) => Stack { note, held, ..Stack::default() },
        }
    }

    /// Suspends, reads the context and copies the stack, resumes. Answers
    /// `(bytes copied, truncated)`; 0 bytes when `rsp` is not on
    /// the thread's stack. The only code that runs with a thread suspended:
    /// no allocation, lock or call other than `GetThreadContext` and
    /// `ReadProcessMemory` (module doc).
    fn suspended_copy(&mut self, handle: HANDLE, teb: usize, context: &mut Context) -> Result<(usize, bool), &'static str> {
        // SAFETY: a handle with THREAD_SUSPEND_RESUME.
        if unsafe { SuspendThread(handle) } == u32::MAX {
            return Err("suspend-failed");
        }
        let guard = Suspended(handle);
        // SAFETY: a suspended thread and an aligned CONTEXT out record. The
        // call also waits until the suspension took effect.
        if unsafe { GetThreadContext(handle, &mut context.0) } == 0 {
            drop(guard);
            return Err("no-context");
        }
        // NT_TIB: StackBase at +8, StackLimit at +0x10. The open handle keeps
        // the thread object, not its TEB and stack: a thread that is ending has
        // given them back. Both are read through the system.
        let (Some(base), Some(limit)) = (read_word::<usize>(teb + 8), read_word::<usize>(teb + 0x10)) else {
            drop(guard);
            return Err("thread-ended");
        };
        let rsp = context.0.Rsp as usize;
        let mut copied = (0, false);
        if rsp.is_multiple_of(8) && rsp >= limit && rsp < base {
            let len = (base - rsp).min(STACK_COPY);
            let mut read = 0usize;
            // SAFETY: the buffer holds STACK_COPY + SLACK bytes; the call fails
            // on a source that is no longer mapped.
            let ok = unsafe {
                ReadProcessMemory(GetCurrentProcess(), rsp as *const _, self.stack.begin(rsp).cast(), len, &mut read)
            };
            if ok == 0 || read != len {
                drop(guard);
                return Err("thread-ended");
            }
            copied = (len, base - rsp > STACK_COPY);
        }
        drop(guard);
        Ok(copied)
    }

    /// Unwinds the copied stack (the thread runs again): rebases the stack
    /// pointers of the copy and the context into the buffer, then
    /// `RtlLookupFunctionEntry` / `RtlVirtualUnwind` frame by frame.
    ///
    /// The registers are those of any instruction, so a frame register may
    /// hold something else than its frame: Wine's system call entry clears
    /// `rbp` while the thread is still on its own stack. The system's unwinder
    /// follows it without a check, so the walk ends there (`frame-lost`).
    fn walk(&mut self, context: &mut CONTEXT, (len, truncated): (usize, bool), most: usize) -> Stack {
        let mut frames = Vec::with_capacity(most.min(64));
        if context.Rip != 0 && most != 0 {
            frames.push(context.Rip as usize);
        }
        if len == 0 {
            return Stack { frames, note: if context.Rsp == 0 { "no-rsp" } else { "off-stack" }, ..Stack::default() };
        }
        self.stack.end(len);
        self.stack.move_words();
        let copy = self.stack.low();
        for reg in [
            &mut context.Rsp,
            &mut context.Rbp,
            &mut context.Rbx,
            &mut context.Rsi,
            &mut context.Rdi,
            &mut context.R12,
            &mut context.R13,
            &mut context.R14,
            &mut context.R15,
        ] {
            *reg = self.stack.moved(*reg);
        }
        let walkable = if truncated { len.saturating_sub(MARGIN) } else { len };
        let end = copy + walkable;
        let mut note = "";
        while frames.len() < most {
            let rsp = context.Rsp as usize;
            if rsp < copy || rsp >= end || !rsp.is_multiple_of(8) {
                note = if truncated && rsp >= end { "truncated" } else { "" };
                break;
            }
            let pc = context.Rip;
            let mut image = 0u64;
            // SAFETY: a lookup by address; the walk runs with no thread
            // suspended.
            let entry = unsafe { RtlLookupFunctionEntry(pc, &mut image, std::ptr::null_mut()) };
            if entry.is_null() {
                if frames.len() > 1 {
                    note = "no-unwind";
                    break;
                }
                // A leaf at the sampled rip: its return address is at rsp.
                // SAFETY: rsp lies inside the copy (checked above).
                context.Rip = unsafe { (rsp as *const u64).read() };
                context.Rsp += 8;
            } else {
                // SAFETY: the entry just found for `pc`, of the image at `image`.
                if let Some(register) = unsafe { frame_register(image as usize, entry) } {
                    // The step takes the stack pointer from this register.
                    let at = context_register(context, register) as usize;
                    if at < copy || at >= end {
                        note = if truncated && at >= end { "truncated" } else { "frame-lost" };
                        break;
                    }
                }
                let mut handler = std::ptr::null_mut();
                let mut frame = 0u64;
                // SAFETY: the context's stack pointers point into the copy;
                // the step reads saved registers above rsp, inside the
                // buffer (walkable + SLACK).
                unsafe {
                    RtlVirtualUnwind(UNW_FLAG_NHANDLER, image, pc, entry, context, &mut handler, &mut frame, std::ptr::null_mut())
                };
            }
            if context.Rip == 0 {
                break;
            }
            frames.push(context.Rip as usize);
        }
        Stack { frames, note, ..Stack::default() }
    }

    /// Page faults of this process that were read from disk, since its start.
    pub fn hard_faults(&mut self) -> Option<u32> {
        self.read_system().then(|| hard_faults_of(&self.system, own_pid())).flatten()
    }

    /// Scheduler records of this process's threads, by thread id: one
    /// `NtQuerySystemInformation` into the buffer kept from the last call.
    fn scheduler(&mut self) -> Vec<(u32, Sched)> {
        if self.read_system() { threads_of(&self.system, own_pid()) } else { Vec::new() }
    }

    /// Reads the system process list; false when it was refused.
    fn read_system(&mut self) -> bool {
        let mut needed = 0u32;
        for _ in 0..4 {
            // SAFETY: the buffer is writable for its length.
            let status = unsafe {
                NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, self.system.as_mut_ptr().cast(), self.system.len() as u32, &mut needed)
            };
            if status == STATUS_INFO_LENGTH_MISMATCH {
                self.system.resize(needed as usize + (256 << 10), 0);
                continue;
            }
            return status >= 0;
        }
        false
    }
}

/// The register the function of `entry` keeps its frame in, `None` when it
/// unwinds from `rsp`. A chained entry may leave it to the one it goes on in.
///
/// # Safety
/// `entry` is a function table entry of the image mapped at `image`.
unsafe fn frame_register(image: usize, entry: *const IMAGE_RUNTIME_FUNCTION_ENTRY) -> Option<u8> {
    const CHAINED: u8 = 4;
    let mut entry = entry;
    // More links than any compiler writes: a table that goes round ends here.
    for _ in 0..32 {
        // SAFETY: by contract; UNWIND_INFO is a 4-byte head (flags in the high
        // bits of byte 0, count of codes, frame register in the low half of
        // byte 3), the 2-byte codes, an even number of them, then the chained
        // entry.
        unsafe {
            let info = (image + (*entry).Anonymous.UnwindInfoAddress as usize) as *const u8;
            match info.add(3).read() & 0xf {
                0 if info.read() >> 3 & CHAINED != 0 => {
                    let codes = usize::from(info.add(2).read()).next_multiple_of(2);
                    entry = info.add(4 + codes * 2).cast();
                }
                0 => return None,
                register => return Some(register),
            }
        }
    }
    None
}

/// Register `n` of an unwind table (0 is `rax`, 15 `r15`).
fn context_register(c: &CONTEXT, n: u8) -> u64 {
    [c.Rax, c.Rcx, c.Rdx, c.Rbx, c.Rsp, c.Rbp, c.Rsi, c.Rdi, c.R8, c.R9, c.R10, c.R11, c.R12, c.R13, c.R14, c.R15][usize::from(n & 15)]
}

fn own_pid() -> u64 {
    // SAFETY: no arguments.
    u64::from(unsafe { GetCurrentProcessId() })
}

/// The hard page faults of process `pid` in a `SystemProcessInformation`
/// buffer (x64: `HardFaultCount` at 0x10 of the process record). Pure.
pub fn hard_faults_of(buffer: &[u8], pid: u64) -> Option<u32> {
    let mut at = 0usize;
    loop {
        let record = buffer.get(at..at + 0x100)?;
        let u32_at = |at: usize| u32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]]);
        if u64::from(u32_at(0x50)) | u64::from(u32_at(0x54)) << 32 == pid {
            return Some(u32_at(0x10));
        }
        match u32_at(0) {
            0 => return None,
            next => at += next as usize,
        }
    }
}

/// The scheduler records of process `pid` in a `SystemProcessInformation`
/// buffer (x64: process record 0x100 bytes, unique id at 0x50, thread
/// count at 4; then 0x50-byte thread records: thread id at 0x30, context
/// switches at 0x40, state at 0x44, wait reason at 0x48). Pure.
pub fn threads_of(buffer: &[u8], pid: u64) -> Vec<(u32, Sched)> {
    const PROCESS_ID: usize = 0x50;
    const THREADS: usize = 0x100;
    const RECORD: usize = 0x50;
    let u32_at = |at: usize| buffer.get(at..at + 4).map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap_or([0; 4])));
    let u64_at = |at: usize| buffer.get(at..at + 8).map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])));
    let mut at = 0usize;
    let mut out = Vec::new();
    while at + THREADS <= buffer.len() {
        if u64_at(at + PROCESS_ID) == pid {
            for n in 0..u32_at(at + 4) as usize {
                let record = at + THREADS + n * RECORD;
                if record + RECORD > buffer.len() {
                    break;
                }
                out.push((
                    u64_at(record + 0x30) as u32,
                    Sched { state: u32_at(record + 0x44), wait: u32_at(record + 0x48), switches: u64::from(u32_at(record + 0x40)) },
                ));
            }
            break;
        }
        match u32_at(at) {
            0 => break,
            next => at += next as usize,
        }
    }
    out
}

/// Ids of the threads of this process now.
fn thread_ids() -> Vec<u32> {
    let mut ids = Vec::new();
    // SAFETY: a toolhelp walk over a snapshot this function owns.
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

/// The thread's TEB address (`THREAD_BASIC_INFORMATION.TebBaseAddress`).
fn teb(handle: HANDLE) -> Option<usize> {
    let mut basic = [0u64; 6];
    // SAFETY: a 48-byte out record for a handle with query access.
    let status = unsafe {
        NtQueryInformationThread(handle, THREAD_BASIC_INFORMATION, basic.as_mut_ptr().cast(), 48, std::ptr::null_mut())
    };
    (status >= 0 && basic[1] != 0).then_some(basic[1] as usize)
}

/// The dword at `offset` in slot `slot` of thread `tid`'s implicit
/// thread-local storage (`TEB.ThreadLocalStoragePointer`). Read through the
/// system: the thread may end meanwhile.
pub fn tls_word(tid: u32, slot: usize, offset: usize) -> Option<u32> {
    const TLS_POINTER: usize = 0x58;
    // SAFETY: plain open of a thread of this process.
    let raw = unsafe { OpenThread(THREAD_QUERY_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION, 0, tid) };
    if raw.is_null() {
        return None;
    }
    let handle = Handle(raw);
    let array = read_word::<usize>(teb(handle.0)? + TLS_POINTER)?;
    let block = read_word::<usize>(array.checked_add(slot * 8)?)?;
    read_word::<u32>(block.checked_add(offset)?)
}

/// A value of this process at `address`, `None` when it is not readable.
fn read_word<T: Copy + Default>(address: usize) -> Option<T> {
    let mut value = T::default();
    let mut read = 0usize;
    // SAFETY: a live out value of `size_of::<T>()` bytes; the call fails on an
    // unreadable source.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const _, (&raw mut value).cast(), size_of::<T>(), &mut read)
    };
    (ok != 0 && read == size_of::<T>()).then_some(value)
}

/// The thread's description and start address (empty / 0 when unreadable).
fn identity(tid: u32) -> (String, usize) {
    // SAFETY: plain open, queries and close of a thread of this process.
    unsafe {
        let raw = OpenThread(THREAD_QUERY_INFORMATION | THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        if raw.is_null() {
            return (String::new(), 0);
        }
        let handle = Handle(raw);
        let mut start = 0usize;
        NtQueryInformationThread(
            handle.0,
            THREAD_WIN32_START_ADDRESS,
            (&mut start as *mut usize).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        );
        let mut text: *mut u16 = std::ptr::null_mut();
        let mut name = String::new();
        if GetThreadDescription(handle.0, &mut text) >= 0 && !text.is_null() {
            let mut len = 0;
            while *text.add(len) != 0 {
                len += 1;
            }
            name = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
        }
        (name, start)
    }
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;
