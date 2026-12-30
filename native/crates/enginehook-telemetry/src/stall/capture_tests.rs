use windows_sys::Win32::System::Diagnostics::Debug::RtlAddFunctionTable;

use super::*;

/// `push rbp; mov rbp, rsp; nop...`, and its entry in the function table.
const FUNCTION: usize = 0x100;
const INFO: usize = 0x200;

/// A function that keeps its frame in `rbp`, known to the system's unwinder;
/// `chained`: through an entry that leaves the frame register to its parent.
/// Answers an address in its body.
fn function_with_frame(chained: bool) -> usize {
    let image = Box::leak(vec![0u32; 0x100].into_boxed_slice());
    let base = image.as_mut_ptr() as usize;
    let entry = |info: usize| [FUNCTION as u32, FUNCTION as u32 + 0x80, info as u32];
    // SAFETY: inside the leaked block; the table is one entry of 12 bytes.
    unsafe {
        let code = (base + FUNCTION) as *mut u8;
        code.write_bytes(0x90, 0x80);
        code.copy_from_nonoverlapping([0x55, 0x48, 0x89, 0xe5].as_ptr(), 4);
        // Version 1, prologue 4 bytes, 2 codes, frame register rbp:
        // set the frame register at 4, push rbp at 1.
        let info = [1u8, 4, 2, 5, 4, 0x03, 1, 0x50];
        ((base + INFO) as *mut u8).copy_from_nonoverlapping(info.as_ptr(), info.len());
        // Version 1, chained, no codes, no frame register; then the parent.
        ((base + INFO + 0x20) as *mut u8).copy_from_nonoverlapping([0x21u8, 0, 0, 0].as_ptr(), 4);
        ((base + INFO + 0x24) as *mut [u32; 3]).write(entry(INFO));
        let table = base as *mut [u32; 3];
        table.write(entry(if chained { INFO + 0x20 } else { INFO }));
        assert_ne!(RtlAddFunctionTable(table.cast(), 1, base as u64), 0);
    }
    base + FUNCTION + 0x40
}

/// Walks the stack `words`, which began at a made-up address, from a thread
/// that stands outside every image with `rbp` at `rbp` bytes from it.
fn walk(words: &[u64], rbp: Option<usize>) -> Stack {
    const RSP: usize = 0x7000_0000;
    let mut sampler = Sampler::new();
    let len = size_of_val(words);
    // SAFETY: the copy has room for far more.
    unsafe { std::ptr::copy_nonoverlapping(words.as_ptr().cast(), sampler.stack.begin(RSP), len) };
    // SAFETY: a plain record.
    let mut context = Context(unsafe { std::mem::zeroed() });
    context.0.Rip = 0x10;
    context.0.Rsp = RSP as u64;
    context.0.Rbp = rbp.map_or(0, |at| (RSP + at) as u64);
    sampler.walk(&mut context.0, (len, false), 32)
}

/// A thread caught in Wine's system call entry: `rbp` is already 0, `rsp` is
/// still the caller's, and the caller keeps its frame in `rbp`. Before, the
/// system's unwinder read address 0 and the process ended.
#[test]
fn a_lost_frame_register_ends_the_walk() {
    for chained in [false, true] {
        let pc = function_with_frame(chained);
        let stack = walk(&[pc as u64, 0, 0, 0], None);
        assert_eq!((stack.frames, stack.note), (vec![0x10, pc], "frame-lost"), "chained {chained}");
    }
}

#[test]
fn a_frame_register_on_the_stack_is_followed() {
    for chained in [false, true] {
        let pc = function_with_frame(chained);
        // The return address, two locals, the saved rbp, the caller, the end.
        let stack = walk(&[pc as u64, 0, 0, 0x55, 0x20, 0, 0], Some(24));
        assert_eq!((stack.frames, stack.note), (vec![0x10, pc, 0x20], "no-unwind"), "chained {chained}");
    }
}

/// A thread that ends between two looks has given its TEB back while the open
/// handle still answers: the sample says so and touches nothing.
#[test]
fn a_thread_without_its_teb_is_reported_not_read() {
    let (stop, wait) = std::sync::mpsc::channel::<()>();
    let (tell, told) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        // SAFETY: no arguments.
        tell.send(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }).unwrap();
        let _ = wait.recv();
    });
    let tid = told.recv().unwrap();
    let mut sampler = Sampler::new();
    assert!(!sampler.stack(tid, 8).frames.is_empty(), "a live thread has a stack");
    // SAFETY: plain open of a thread of this process, a plain record.
    let (handle, mut context) = unsafe {
        let rights = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION;
        (Handle(OpenThread(rights, 0, tid)), Context(std::mem::zeroed()))
    };
    context.0.ContextFlags = CONTEXT_CONTROL_AMD64;
    // The first 64 KiB of a process are never mapped.
    assert_eq!(sampler.suspended_copy(handle.0, 0x1000, &mut context), Err("thread-ended"));
    drop(stop);
    thread.join().expect("the thread runs on after the sample");
}
