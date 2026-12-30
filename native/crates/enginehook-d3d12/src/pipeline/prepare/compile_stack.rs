//! The stack a driver compile runs on.
//!
//! NVIDIA's compiler recurses with the depth of the program, on the thread
//! that asks for the pipeline: on an RTX 5080 `nvgpucomp64.dll` ran through a
//! thread's 2 MB (`0xc00000fd`) on some of this title's programs, and the
//! compiler refused every later one with `E_OUTOFMEMORY` (seen by VI-BR-PORT
//! and Leonida, which answer it with 64 MB compile threads). So in the NVIDIA
//! flavour ([`crate::gpu_build::COMPILE_STACK`]) every create runs on a
//! stack of that size: the backend's own compile threads are made with it, and a create
//! on any other thread (the title's) is run on one made for it, at the asking
//! thread's priority, while that thread waits. Memory is reserved, not used:
//! a page counts when the compiler touches it.
//!
//! Every other flavour calls the driver on the thread that asked.

use crate::gpu_build;

/// A thread's stack was asked for and Windows made no thread: the stop's name.
#[cfg(feature = "nvidia")]
const NO_THREAD: enginehook_contract::refusal::Refusal =
    enginehook_contract::refusal::Refusal::new("compile-thread-refused");

/// `builder` with the compile stack, for a thread that will ask the driver for
/// pipelines; as it was in a flavour without one.
pub(crate) fn sized(builder: std::thread::Builder) -> std::thread::Builder {
    if gpu_build::COMPILE_STACK == 0 { builder } else { builder.stack_size(gpu_build::COMPILE_STACK) }
}

/// Runs one driver call that may compile.
#[cfg(not(feature = "nvidia"))]
pub(in crate::pipeline) fn run<R>(call: impl FnOnce() -> R) -> R {
    call()
}

/// Runs one driver call that may compile on a thread with the compile stack:
/// this one when it has it, else one made for the call.
#[cfg(feature = "nvidia")]
pub(in crate::pipeline) fn run<R>(call: impl FnOnce() -> R) -> R {
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY};

    if stack_bytes() >= gpu_build::COMPILE_STACK {
        return call();
    }
    /// Carries the call and its answer over the thread's edge.
    struct Carried<T>(T);
    // SAFETY: the asking thread waits in `scope` for the whole call, so what
    // the call borrows is used by one thread at a time; what it captures are
    // D3D12 devices, libraries and pipelines, which are free-threaded, and
    // descriptions that are only read.
    unsafe impl<T> Send for Carried<T> {}
    impl<T> Carried<T> {
        // Taken through a method, so that a closure captures the whole.
        fn take(self) -> T {
            self.0
        }
    }

    // SAFETY: the pseudo handle names this thread; both calls only schedule.
    let priority = unsafe { GetThreadPriority(GetCurrentThread()) };
    let call = Carried(call);
    std::thread::scope(|scope| {
        let work = move || {
            // SAFETY: as above; a failure leaves the normal priority.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(priority)) };
            Carried(call.take()())
        };
        let thread = match sized(std::thread::Builder::new().name("enginehook-compile".into())).spawn_scoped(scope, work) {
            Ok(thread) => thread,
            Err(_) => enginehook_contract::refusal::stop("pipeline", NO_THREAD),
        };
        match thread.join() {
            Ok(answer) => answer.take(),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// How much of its thread's stack a refused compile could use, and how much of
/// it was touched: by this compile, or on a thread made for compiles by the
/// deepest one so far.
#[derive(Clone, Copy, Debug)]
pub(in crate::pipeline) struct Stack {
    pub(in crate::pipeline) reserved: usize,
    pub(in crate::pipeline) used: usize,
}

/// [`run`] for a create: a refusal comes with the stack of the thread the
/// compiler ran on. A create that goes through measures nothing.
pub(in crate::pipeline) fn measured<T>(call: impl FnOnce() -> windows::core::Result<T>) -> Result<T, (windows::core::Error, Stack)> {
    run(|| call().map_err(|error| (error, stack_used())))
}

/// The ends of this thread's stack.
fn stack_limits() -> (usize, usize) {
    let (mut low, mut high) = (0usize, 0usize);
    // SAFETY: the call writes the two words.
    unsafe { windows::Win32::System::Threading::GetCurrentThreadStackLimits(&mut low, &mut high) };
    (low, high)
}

/// The bytes reserved for this thread's stack.
#[cfg(feature = "nvidia")]
fn stack_bytes() -> usize {
    let (low, high) = stack_limits();
    high - low
}

/// This thread's stack: Windows commits its pages from the top as they are
/// touched and gives none back. The few pages it keeps ready below them count too.
#[cold]
fn stack_used() -> Stack {
    use windows::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery};
    let (low, high) = stack_limits();
    let mut at = low;
    while at < high {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: the call reads the map of this thread's own stack range and
        // writes `info`.
        let got = unsafe { VirtualQuery(Some(at as *const _), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.RegionSize == 0 || info.State == MEM_COMMIT {
            break;
        }
        at = info.BaseAddress as usize + info.RegionSize;
    }
    Stack { reserved: high - low, used: high.saturating_sub(at) }
}

#[cfg(all(test, feature = "nvidia"))]
mod tests {
    use super::*;

    /// Uses `depth` frames of at least 16 KB each.
    #[inline(never)]
    fn recurse(depth: usize) -> usize {
        let frame = std::hint::black_box([depth as u8; 16 << 10]);
        if depth == 0 { frame[0] as usize } else { recurse(depth - 1) + usize::from(std::hint::black_box(&frame)[1] == depth as u8) }
    }

    #[test]
    fn a_call_on_a_small_stack_gets_the_compile_stack_and_its_answer_back() {
        let small = std::thread::Builder::new().stack_size(256 << 10).spawn(|| {
            assert!(stack_bytes() < gpu_build::COMPILE_STACK);
            // 8 MB of frames at the least: past any thread with 2 MB.
            let borrowed = vec![7u32; 4];
            let answer = run(|| (stack_bytes(), recurse(512), borrowed.iter().sum::<u32>()));
            (answer, std::thread::current().id())
        });
        let ((bytes, frames, sum), _) = small.unwrap().join().unwrap();
        assert!(bytes >= gpu_build::COMPILE_STACK, "{bytes}");
        assert_eq!((frames, sum), (512, 28));
    }

    #[test]
    fn a_refused_compile_tells_the_stack_it_used() {
        let refused = |depth: usize| {
            let answer = measured(|| -> windows::core::Result<()> {
                std::hint::black_box(recurse(depth));
                Err(windows::Win32::Foundation::E_OUTOFMEMORY.into())
            });
            answer.unwrap_err().1
        };
        let (shallow, deep) = (refused(0), refused(512));
        assert!(shallow.reserved >= gpu_build::COMPILE_STACK);
        assert!(shallow.used < 1 << 20, "{shallow:?}");
        assert!((8 << 20..deep.reserved).contains(&deep.used), "{deep:?}");
    }

    #[test]
    fn a_thread_made_for_compiles_makes_the_call_itself() {
        let own = sized(std::thread::Builder::new()).spawn(|| {
            let here = std::thread::current().id();
            run(|| std::thread::current().id()) == here
        });
        assert!(own.unwrap().join().unwrap());
    }

    #[test]
    fn the_call_keeps_the_asking_threads_priority() {
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY_LOWEST};
        std::thread::spawn(|| {
            // SAFETY: the pseudo handle names this thread.
            unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) }.unwrap();
            // SAFETY: as above.
            let seen = run(|| unsafe { GetThreadPriority(GetCurrentThread()) });
            assert_eq!(seen, THREAD_PRIORITY_LOWEST.0);
        })
        .join()
        .unwrap();
    }
}
