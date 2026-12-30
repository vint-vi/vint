//! Times the functions the title calls in our own system layer, where their
//! address is handed out: [`timed`] answers the address of a stub that times
//! the call and books it to the caller's role and to an [`Area`]
//! (`hle_<area>_ms`, `_n`, `_by` in `frame-cpu.tsv`); [`table`] does it for a
//! method table.
//!
//! Without `enabled` both are the identity: no stub exists. A time holds the
//! whole call: its waits, and the title callbacks it runs. Calls between our
//! own functions do not pass through a stub and are not counted twice.
//!
//! The signature is not known at the hand-out, so one assembly wrapper serves
//! all of them: it passes the registers through, copies [`STACK_ARGS`] stack
//! arguments and has unwind data like any function. Cost per call: 13 to
//! 17 ns, plus a scan of the role table on a thread that has no exact role.

/// The part of the system layer a function belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Area {
    /// Modules, threads, process.
    Kernel,
    Files,
    Input,
    Audio,
    /// The game runtime: users, task queues, store, packages, saves.
    Runtime,
    Net,
    /// Window, locale, media, RPC.
    System,
}

/// Number of areas.
pub const AREAS: usize = 7;

impl Area {
    pub const ALL: [Area; AREAS] =
        [Area::Kernel, Area::Files, Area::Input, Area::Audio, Area::Runtime, Area::Net, Area::System];

    /// The column name in `frame-cpu.tsv`.
    pub const fn name(self) -> &'static str {
        match self {
            Area::Kernel => "hle_kernel",
            Area::Files => "hle_files",
            Area::Input => "hle_input",
            Area::Audio => "hle_audio",
            Area::Runtime => "hle_runtime",
            Area::Net => "hle_net",
            Area::System => "hle_system",
        }
    }
}

#[cfg(not(all(feature = "enabled", windows, target_arch = "x86_64")))]
mod off {
    /// The function's own address.
    #[inline(always)]
    pub fn timed(_area: super::Area, function: usize) -> usize {
        function
    }

    /// The function's own address.
    #[inline(always)]
    pub fn named(_area: super::Area, _name: &'static str, function: usize) -> usize {
        function
    }

    /// The table itself.
    #[inline(always)]
    pub fn table<T>(_area: super::Area, table: &'static T) -> &'static T {
        table
    }

    /// The list itself.
    #[inline(always)]
    pub fn methods(_area: super::Area, methods: &'static [usize]) -> &'static [usize] {
        methods
    }
}
#[cfg(not(all(feature = "enabled", windows, target_arch = "x86_64")))]
pub use off::{methods, named, table, timed};
#[cfg(all(feature = "enabled", windows, target_arch = "x86_64"))]
pub use on::{methods, named, table, timed};

#[cfg(all(feature = "enabled", windows, target_arch = "x86_64"))]
mod on {
    use std::collections::HashMap;
    use std::sync::{Mutex, PoisonError};

    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

    use super::Area;

    /// Stack arguments the wrapper copies: a function of up to 4 + this many.
    pub const STACK_ARGS: usize = 12;
    /// Bytes of one stub, and of the page run stubs are cut from.
    const STUB: usize = 32;
    const RUN: usize = 64 << 10;

    /// What a stub hands the wrapper in `r10`. Never freed.
    #[repr(C)]
    struct Target {
        function: usize,
        area: Area,
        name: &'static str,
    }

    // Frame: home space (0x20), the copied stack arguments (0x60), rax (0x80),
    // xmm0 (0x90), then rsi and rbx. The caller's fifth argument is above the
    // two saved registers, the return address and its home space.
    std::arch::global_asm!(
        ".globl enginehook_timed_entry",
        ".seh_proc enginehook_timed_entry",
        "enginehook_timed_entry:",
        "push rbx",
        ".seh_pushreg rbx",
        "push rsi",
        ".seh_pushreg rsi",
        "sub rsp, 0xa8",
        ".seh_stackalloc 0xa8",
        ".seh_endprologue",
        "mov rbx, r10",
        "i = 0",
        ".rept {args}",
        "mov rax, [rsp + 0xe0 + 8*i]",
        "mov [rsp + 0x20 + 8*i], rax",
        "i = i + 1",
        ".endr",
        "mov r11, rdx",
        "rdtsc",
        "shl rdx, 32",
        "or rax, rdx",
        "mov rsi, rax",
        "mov rdx, r11",
        "call [rbx]",
        "mov [rsp + 0x80], rax",
        "movaps [rsp + 0x90], xmm0",
        "mov rcx, rbx",
        "mov rdx, rsi",
        "call {done}",
        "mov rax, [rsp + 0x80]",
        "movaps xmm0, [rsp + 0x90]",
        "add rsp, 0xa8",
        "pop rsi",
        "pop rbx",
        "ret",
        ".seh_endproc",
        args = const STACK_ARGS,
        done = sym done,
    );
    unsafe extern "system" {
        fn enginehook_timed_entry();
    }

    /// The call that started at TSC `start` returned. Changes no last error.
    extern "system" fn done(target: &Target, start: u64) {
        crate::frame_cpu::area_call(target.area, target.name, start);
    }

    #[derive(Default)]
    struct Stubs {
        /// Function or table address and area to what was handed out for it.
        known: HashMap<(usize, u8), usize>,
        next: usize,
        end: usize,
    }

    static STUBS: Mutex<Option<Stubs>> = Mutex::new(None);

    fn with<R>(f: impl FnOnce(&mut Stubs) -> R) -> R {
        f(STUBS.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default())
    }

    impl Stubs {
        fn stub(&mut self, area: Area, name: &'static str, function: usize) -> usize {
            if let Some(&known) = self.known.get(&(function, area as u8)) {
                return known;
            }
            if self.next == self.end {
                // SAFETY: a fresh private run; it stays for the process.
                let run = unsafe { VirtualAlloc(std::ptr::null(), RUN, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) };
                if run.is_null() {
                    // A measurement lost, not a call.
                    return function;
                }
                (self.next, self.end) = (run as usize, run as usize + RUN);
            }
            let target: &'static Target = Box::leak(Box::new(Target { function, area, name }));
            // mov r10, target; mov r11, wrapper; jmp r11
            let mut code = vec![0x49, 0xba];
            code.extend((target as *const Target as u64).to_le_bytes());
            code.extend([0x49, 0xbb]);
            code.extend((enginehook_timed_entry as *const () as u64).to_le_bytes());
            code.extend([0x41, 0xff, 0xe3]);
            let at = self.next;
            // SAFETY: `at` is the free part of a run this owns, `STUB` bytes long.
            unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), at as *mut u8, code.len()) };
            self.next += STUB;
            self.known.insert((function, area as u8), at);
            at
        }
    }

    /// The address to hand out for `function`, with the Windows x64
    /// convention and at most 4 + [`STACK_ARGS`] arguments. The same function
    /// always gets the same address.
    pub fn timed(area: Area, function: usize) -> usize {
        named(area, area.name(), function)
    }

    /// [`timed`], with the function's own name for the hitch report.
    pub fn named(area: Area, name: &'static str, function: usize) -> usize {
        with(|stubs| stubs.stub(area, name, function))
    }

    /// A copy of a method table whose methods are [`timed`] (a null one stays
    /// null). The same table always gets the same copy.
    pub fn methods(area: Area, methods: &'static [usize]) -> &'static [usize] {
        let key = (methods.as_ptr() as usize, area as u8);
        let copy = with(|stubs| {
            if let Some(&known) = stubs.known.get(&key) {
                return known;
            }
            let copy: Vec<usize> =
                methods.iter().map(|&method| if method == 0 { 0 } else { stubs.stub(area, area.name(), method) }).collect();
            let copy = copy.leak().as_ptr() as usize;
            stubs.known.insert(key, copy);
            copy
        });
        // SAFETY: the leaked copy of the table at this address, as long as it.
        unsafe { std::slice::from_raw_parts(copy as *const usize, methods.len()) }
    }

    /// [`methods`] for a table type that is nothing but method addresses.
    pub fn table<T>(area: Area, table: &'static T) -> &'static T {
        const { assert!(size_of::<T>().is_multiple_of(8) && align_of::<T>() == 8) };
        // SAFETY: `T` is `size / 8` addresses (asserted size, documented content).
        let list = unsafe { std::slice::from_raw_parts((table as *const T).cast::<usize>(), size_of::<T>() / 8) };
        // SAFETY: a leaked array with the size and alignment of `T`.
        unsafe { &*methods(area, list).as_ptr().cast::<T>() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "system" fn sum(a: u32, b: f32, c: *const u8, d: u64, e: i16, f: f64, g: u8) -> f64 {
        f64::from(a) + f64::from(b) + c as usize as f64 + d as f64 + f64::from(e) + f + f64::from(g)
    }
    type Sum = extern "system" fn(u32, f32, *const u8, u64, i16, f64, u8) -> f64;

    #[repr(C)]
    #[derive(Debug, PartialEq)]
    struct Wide(u64, u64, u64);

    extern "system" fn wide(a: Wide, b: u64) -> Wide {
        Wide(a.0 + b, a.1, a.2)
    }

    #[test]
    fn a_timed_function_gets_its_arguments_and_returns_its_value() {
        let at = timed(Area::Net, sum as *const () as usize);
        // SAFETY: the stub has the signature of the function behind it.
        let call: Sum = unsafe { std::mem::transmute(at) };
        assert_eq!(call(1, 0.5, 16 as *const u8, 1 << 40, -3, 2.25, 7), 23.75 + (1u64 << 40) as f64);
        // SAFETY: as above; a value returned through a hidden pointer.
        let call: extern "system" fn(Wide, u64) -> Wide =
            unsafe { std::mem::transmute(timed(Area::Net, wide as *const () as usize)) };
        assert_eq!(call(Wide(1, 2, 3), 10), Wide(11, 2, 3));
        assert_eq!(timed(Area::Net, sum as *const () as usize), at, "one address per function");
    }

    #[cfg(all(feature = "enabled", windows, target_arch = "x86_64"))]
    #[test]
    fn a_call_is_counted_once_and_a_panic_unwinds_through_the_stub() {
        extern "system-unwind" fn fails(n: u32) {
            assert_eq!(n, 0, "expected by the test");
        }
        let at = timed(Area::System, fails as *const () as usize);
        assert_ne!(at, fails as *const () as usize);
        // SAFETY: the stub has the signature of the function behind it.
        let call: extern "system-unwind" fn(u32) = unsafe { std::mem::transmute(at) };
        let before = crate::frame_cpu::area_calls(Area::System);
        call(0);
        assert_eq!(crate::frame_cpu::area_calls(Area::System), before + 1);
        assert!(std::panic::catch_unwind(|| call(1)).is_err());
    }

    #[cfg(all(feature = "enabled", windows, target_arch = "x86_64"))]
    #[test]
    fn the_last_error_of_the_call_survives() {
        use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
        extern "system" fn sets() {
            // SAFETY: a thread-local value.
            unsafe { SetLastError(1234) };
        }
        // SAFETY: the stub has the signature of the function behind it.
        let call: extern "system" fn() = unsafe { std::mem::transmute(timed(Area::Files, sets as *const () as usize)) };
        call();
        // SAFETY: a thread-local value.
        assert_eq!(unsafe { GetLastError() }, 1234);
    }

    #[test]
    fn a_timed_table_calls_the_same_methods() {
        extern "system" fn one(n: u32) -> u32 {
            n + 1
        }
        #[repr(C)]
        struct Table([usize; 3]);
        let methods: &'static Table = Box::leak(Box::new(Table([one as *const () as usize, 0, one as *const () as usize])));
        let got = table(Area::Input, methods);
        assert_eq!(got.0[1], 0);
        // SAFETY: the stub has the signature of the function behind it.
        let call: extern "system" fn(u32) -> u32 = unsafe { std::mem::transmute(got.0[2]) };
        assert_eq!(call(4), 5);
        assert!(std::ptr::eq(got, table(Area::Input, methods)));
    }

    #[test]
    fn areas_are_listed_in_their_number_order() {
        assert!(Area::ALL.iter().enumerate().all(|(i, a)| *a as usize == i));
    }
}
