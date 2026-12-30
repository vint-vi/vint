use super::*;

pub fn engine_time_ms() -> Option<u32> {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return None;
    }
    Some(unsafe { ((base + ENGINE_TIME_MS) as *const u32).read_unaligned() })
}

pub(super) fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

pub(super) fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

/// A value any bytes make.
pub(super) trait Plain: Copy + Default {}
impl Plain for u8 {}
impl Plain for u16 {}
impl Plain for u32 {}
impl Plain for u64 {}
impl<T: Plain, const N: usize> Plain for [T; N] where [T; N]: Default {}

/// A copy of what is at `at`; `None` where no memory is. The input thread
/// follows pointers of the title that the title may free meanwhile: a plain
/// read of one would end the process. A system call: for that thread's one look
/// per poll, not for a hook of the title's frame.
pub(super) fn peek<T: Plain>(at: u64) -> Option<T> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut value = T::default();
    let mut read = 0;
    // SAFETY: `value` takes `size_of::<T>()` bytes and any bytes make a `T`; the
    // system checks the source itself.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), at as usize as *const _, (&raw mut value).cast(), size_of::<T>(), &mut read)
    };
    (ok != 0 && read == size_of::<T>()).then_some(value)
}

/// [`peek`] for a pointer that has to be a likely one.
pub(super) fn peek_ptr(at: u64) -> Option<u64> {
    peek(at).filter(|&to| ptr_ok(to))
}

/// [`peek`] at an address of the title's image.
pub(super) fn global<T: Plain>(base: usize, rva: usize) -> Option<T> {
    peek((base + rva) as u64)
}

pub(super) fn bytes(base: usize, rva: usize, n: usize) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, n) }.to_vec()
}

/// Stops the process when a call-return hook finds no entry to return to.
///
/// The look, auto-center and map-camera hooks replace the title's return
/// address with their own on entry and push the original on a per-thread
/// stack; the return half pops it back. An empty stack means the original
/// address is lost and no return target is valid, so the process ends here,
/// after a line in the log naming the hook.
#[cold]
pub(super) fn lost_return(hook: &str) -> ! {
    enginehook_host::logging::write_now(&format!(
        "STRICT STOP seam=mousehook/{hook} refusal=return-without-entry: \
         the hook returned on thread {:?} with no recorded entry, so the \
         title's return address is lost\n",
        std::thread::current().id()
    ));
    std::process::abort()
}
