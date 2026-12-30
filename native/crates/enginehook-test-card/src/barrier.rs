//! The barrier inside the process: `d3d12.dll` itself answers a test program
//! through us.
//!
//! Before `main` the two exports of `d3d12.dll` that lead to a device,
//! `D3D12CreateDevice` and `D3D12GetInterface`, are replaced by the functions
//! here: in the DLL's export table, which `GetProcAddress` and every library
//! loaded later (AGS, FidelityFX, DirectStorage) read, and in the import
//! tables of the modules already loaded, this program's first. So it does not
//! matter who asks or how the adapter was chosen: a device on anything but a
//! software adapter ends the program, unless the user allowed this one test.
//!
//! The program is ended, not the call failed: many tests take "no device" for
//! "nothing to test", and a refusal must never look like a pass.
//!
//! Test programs only: `crate` docs.

use std::cell::Cell;
use std::ffi::{CStr, c_void};
use std::io::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::{CLSID_D3D12DeviceFactory, CLSID_D3D12SDKConfiguration};
use windows::Win32::Graphics::Dxgi::{DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter1};
use windows::core::{GUID, HRESULT, IUnknown, Interface};

type CreateDevice = unsafe extern "system" fn(*mut c_void, i32, *const GUID, *mut *mut c_void) -> HRESULT;
type GetInterface = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

/// The DLL's own functions, set once before `main`.
static CREATE_DEVICE: AtomicUsize = AtomicUsize::new(0);
static GET_INTERFACE: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// Inside [`as_the_helper`] on this thread.
    static HELPER: Cell<bool> = const { Cell::new(false) };
}

/// Runs `make`, which may ask for the runtime's device factory: the helper's
/// own way to the shipped runtime ([`crate::Open`] picks the adapter).
pub(crate) fn as_the_helper<T>(make: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            HELPER.set(false);
        }
    }
    HELPER.set(true);
    let _reset = Reset;
    make()
}

/// Whether the barrier stands: both functions, as this program and as
/// `GetProcAddress` find them, are ours.
pub fn installed() -> bool {
    let ours = [create_device as *const () as usize, get_interface as *const () as usize];
    // SAFETY: the module was loaded at start and stays.
    unsafe {
        let Some(module) = d3d12() else { return false };
        [c"D3D12CreateDevice", c"D3D12GetInterface"].iter().zip(ours).all(|(name, ours)| {
            let found = GetProcAddress(module, name.as_ptr()) as usize;
            // The export leads through a jump: `mov rax, ours; jmp rax`.
            found != 0 && (found as *const u8).add(2).cast::<usize>().read_unaligned() == ours
        }) && CREATE_DEVICE.load(Ordering::Acquire) != 0
            && !imports_hold(&[CREATE_DEVICE.load(Ordering::Acquire), GET_INTERFACE.load(Ordering::Acquire)])
    }
}

/// Whether `adapter` is a software one. No adapter means the default one,
/// the card.
unsafe fn software(adapter: *mut c_void) -> bool {
    // SAFETY: the caller's live COM pointer or null, borrowed for the calls.
    unsafe {
        IUnknown::from_raw_borrowed(&adapter)
            .and_then(|a| a.cast::<IDXGIAdapter1>().ok())
            .and_then(|a| a.GetDesc1().ok())
            .is_some_and(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0)
    }
}

unsafe extern "system" fn create_device(adapter: *mut c_void, level: i32, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: the caller's arguments, passed on unchanged.
    unsafe {
        if !software(adapter) {
            hardware("D3D12CreateDevice", "it asked for a device on an adapter that is not the software one");
        }
        std::mem::transmute::<usize, CreateDevice>(CREATE_DEVICE.load(Ordering::Acquire))(adapter, level, iid, out)
    }
}

unsafe extern "system" fn get_interface(class: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: the caller's arguments, passed on unchanged.
    unsafe {
        // The two classes that hand out a device factory, which makes devices
        // without `D3D12CreateDevice`.
        if !class.is_null() && [CLSID_D3D12SDKConfiguration, CLSID_D3D12DeviceFactory].contains(&*class) && !HELPER.get() {
            hardware("D3D12GetInterface", "it asked for a device factory; `Open::shipped` is the way");
        }
        std::mem::transmute::<usize, GetInterface>(GET_INTERFACE.load(Ordering::Acquire))(class, iid, out)
    }
}

/// Ends the program unless this one test may use the card.
fn hardware(call: &str, why: &str) {
    if !crate::granted() {
        end(&crate::permission::refusal(call, why));
    }
    if let Err(e) = alone() {
        end(&format!("needs the card: {call}: {e}"));
    }
}

/// Says `why` on the real standard error (the harness holds back what a test
/// prints, and this program will not live to show it) and ends the program.
fn end(why: &str) -> ! {
    let _ = std::io::stderr().write_all(format!("\nENDED {why}\n").as_bytes());
    // SAFETY: ends this process; nothing after it runs.
    unsafe { TerminateProcess(GetCurrentProcess(), 101) };
    std::process::abort()
}

/// One process at a time on the card: takes the mutex for the process's life,
/// or says that another test program has it.
pub(crate) fn alone() -> Result<(), String> {
    static TAKEN: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    TAKEN
        .get_or_init(|| {
            // SAFETY: a NUL-terminated name; the handle stays open for good, and
            // its existence is the lock.
            let (handle, error) = unsafe { (CreateMutexA(std::ptr::null(), 0, c"Local\\enginehook-card-test".as_ptr()), GetLastError()) };
            match (handle.is_null(), error) {
                (true, e) => Err(format!("the card's lock cannot be made (error {e})")),
                (false, ERROR_ALREADY_EXISTS) => Err("another test program is using the card".to_owned()),
                _ => Ok(()),
            }
        })
        .clone()
}

/// Asks for a device on the default adapter as a library does, through
/// `GetProcAddress`. Only with the barrier standing.
#[cfg(test)]
pub(crate) fn looked_up_create() {
    assert!(installed());
    let mut out = std::ptr::null_mut();
    // SAFETY: the export's own signature; our function ends the program.
    unsafe {
        let found = GetProcAddress(d3d12().expect("d3d12.dll"), c"D3D12CreateDevice".as_ptr());
        let create: CreateDevice = std::mem::transmute(found);
        let iid = windows::Win32::Graphics::Direct3D12::ID3D12Device::IID;
        let _ = create(std::ptr::null_mut(), 0xB000, &iid, &mut out);
    }
}

/// The C runtime calls every pointer of this section before `main`.
#[used]
#[unsafe(link_section = ".CRT$XCU")]
static AT_START: extern "C" fn() = at_start;

extern "C" fn at_start() {
    // SAFETY: before `main`, on the program's only thread of ours.
    if let Err(e) = unsafe { install() } {
        end(&format!("the barrier in front of the card cannot be put up: {e}. No test runs without it"));
    }
    if !crate::granted() {
        // The shader crate's test host has its own switch for the software
        // adapter, off by default: on here, for this program and its children.
        // SAFETY: NUL-terminated literals.
        unsafe { SetEnvironmentVariableA(c"ENGINEHOOK_WARP".as_ptr(), c"1".as_ptr()) };
    }
}

unsafe fn d3d12() -> Option<*mut u8> {
    // SAFETY: a system DLL by name, from System32 only.
    let module = unsafe { LoadLibraryExA(c"d3d12.dll".as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    (!module.is_null()).then_some(module.cast())
}

/// The app's program names the runtime it ships beside itself
/// (`D3D12SDKVersion`), and `d3d12.dll` reads that name when it is loaded: here,
/// before the app can correct it. A test program has no runtime beside it, and
/// every call would answer `D3D12_ERROR_INVALID_REDIST`, so it asks for
/// Windows' own.
unsafe fn ask_for_a_runtime_that_is_there() {
    // SAFETY: modules by name; the exported version is a static `u32`,
    // writable in the app's program, read-only in Windows' runtime.
    unsafe {
        let named = GetProcAddress(GetModuleHandleA(std::ptr::null()), c"D3D12SDKVersion".as_ptr()).cast::<u32>();
        let shipped = std::env::current_exe().is_ok_and(|exe| exe.with_file_name("D3D12").join("D3D12Core.dll").exists());
        if named.is_null() || shipped {
            return;
        }
        let core = LoadLibraryExA(c"D3D12Core.dll".as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
        let own = if core.is_null() { std::ptr::null() } else { GetProcAddress(core.cast(), c"D3D12SDKVersion".as_ptr()).cast::<u32>().cast_const() };
        named.write(if own.is_null() { 4 } else { own.read().min(named.read()) });
    }
}

unsafe fn install() -> Result<(), String> {
    // SAFETY: the module and its export table, as the loader mapped them; the
    // writes go to pages made writable for them.
    unsafe {
        ask_for_a_runtime_that_is_there();
        let module = d3d12().ok_or("no d3d12.dll")?;
        for (name, ours, original) in [
            (c"D3D12CreateDevice", create_device as *const () as usize, &CREATE_DEVICE),
            (c"D3D12GetInterface", get_interface as *const () as usize, &GET_INTERFACE),
        ] {
            let entry = export(module, name).ok_or_else(|| format!("{name:?} is not exported"))?;
            let theirs = module.add(entry.read() as usize) as usize;
            original.store(theirs, Ordering::Release);
            let jump = jump_after(module, ours)?;
            write(entry, (jump - module as usize) as u32)?;
            let mut failed = Ok(());
            each_import(&mut |slot| {
                if slot.read() == theirs
                    && let Err(e) = write(slot, ours)
                {
                    failed = Err(e);
                }
            });
            failed?;
        }
    }
    Ok(())
}

unsafe fn write<T>(at: *mut T, value: T) -> Result<(), String> {
    let mut old = 0;
    // SAFETY: the caller's address in a mapped module.
    unsafe {
        if VirtualProtect(at.cast(), size_of::<T>(), PAGE_READWRITE, &mut old) == 0 {
            return Err(format!("VirtualProtect error {}", GetLastError()));
        }
        at.write(value);
        VirtualProtect(at.cast(), size_of::<T>(), old, &mut old);
    }
    Ok(())
}

/// A jump to `target` within 4 GiB above `module`: an export is a 32-bit
/// distance from its module.
unsafe fn jump_after(module: *mut u8, target: usize) -> Result<usize, String> {
    const STEP: usize = 1 << 16;
    let mut at = (module as usize).next_multiple_of(STEP) + STEP;
    let last = module as usize + (u32::MAX as usize & !(STEP - 1)) - STEP;
    while at < last {
        // SAFETY: asks for free pages at an address; the answer says if it got them.
        let page = unsafe { VirtualAlloc(at as *mut c_void, 4096, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) }.cast::<u8>();
        if page.is_null() {
            at += STEP;
            continue;
        }
        let mut old = 0;
        // SAFETY: the page just taken, 12 bytes of it.
        unsafe {
            page.cast::<[u8; 2]>().write([0x48, 0xB8]); // mov rax, target
            page.add(2).cast::<usize>().write_unaligned(target);
            page.add(10).cast::<[u8; 2]>().write([0xFF, 0xE0]); // jmp rax
            if VirtualProtect(page.cast(), 4096, PAGE_EXECUTE_READ, &mut old) == 0 {
                return Err(format!("VirtualProtect error {}", GetLastError()));
            }
        }
        return Ok(page as usize);
    }
    Err("no free page after d3d12.dll".to_owned())
}

/// The data directory `index` of a mapped 64-bit module: its address and size.
unsafe fn directory(module: *const u8, index: usize) -> Option<(*const u8, usize)> {
    // SAFETY: a module the loader mapped has valid headers.
    unsafe {
        let headers = module.add(module.add(0x3C).cast::<u32>().read_unaligned() as usize);
        let entry = headers.add(0x88 + index * 8).cast::<[u32; 2]>().read_unaligned();
        (entry[0] != 0).then(|| (module.add(entry[0] as usize), entry[1] as usize))
    }
}

/// The export table's slot of `name`.
unsafe fn export(module: *mut u8, name: &CStr) -> Option<*mut u32> {
    // SAFETY: the export directory of a mapped module.
    unsafe {
        let (table, _) = directory(module, 0)?;
        let field = |at: usize| table.add(at).cast::<u32>().read_unaligned() as usize;
        let (count, functions, names, ordinals) = (field(0x18), field(0x1C), field(0x20), field(0x24));
        let at = (0..count).find(|&i| {
            let text = module.add(module.add(names + i * 4).cast::<u32>().read_unaligned() as usize);
            CStr::from_ptr(text.cast()) == name
        })?;
        let ordinal = module.add(ordinals + at * 2).cast::<u16>().read_unaligned() as usize;
        Some(module.add(functions + ordinal * 4).cast())
    }
}

/// Every bound import of every loaded module.
unsafe fn each_import(visit: &mut dyn FnMut(*mut usize)) {
    let mut modules = [std::ptr::null_mut::<c_void>(); 1024];
    let mut bytes = 0;
    // SAFETY: the array's own size; then the import directories of mapped modules.
    unsafe {
        if K32EnumProcessModules(GetCurrentProcess(), modules.as_mut_ptr(), size_of_val(&modules) as u32, &mut bytes) == 0 {
            end("the loaded modules cannot be listed");
        }
        for &module in &modules[..(bytes as usize / 8).min(modules.len())] {
            let module = module.cast::<u8>();
            let Some((mut table, _)) = directory(module, 1) else { continue };
            loop {
                let first = table.add(16).cast::<u32>().read_unaligned() as usize;
                if first == 0 {
                    break;
                }
                let mut slot = module.add(first).cast::<usize>();
                while slot.read() != 0 {
                    visit(slot);
                    slot = slot.add(1);
                }
                table = table.add(20);
            }
        }
    }
}

/// Whether any module still calls one of `functions` directly.
unsafe fn imports_hold(functions: &[usize]) -> bool {
    let mut found = false;
    // SAFETY: as `each_import`; the slots are only read.
    unsafe { each_import(&mut |slot| found |= functions.contains(&slot.read())) };
    found
}

const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x800;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READ: u32 = 0x20;
const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const ERROR_ALREADY_EXISTS: u32 = 183;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExA(name: *const std::ffi::c_char, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetModuleHandleA(name: *const std::ffi::c_char) -> *mut u8;
    fn GetProcAddress(module: *mut u8, name: *const std::ffi::c_char) -> *mut c_void;
    fn VirtualProtect(at: *mut c_void, bytes: usize, new: u32, old: *mut u32) -> i32;
    fn VirtualAlloc(at: *mut c_void, bytes: usize, kind: u32, protect: u32) -> *mut c_void;
    fn K32EnumProcessModules(process: *mut c_void, modules: *mut *mut c_void, bytes: u32, needed: *mut u32) -> i32;
    fn GetCurrentProcess() -> *mut c_void;
    fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
    fn CreateMutexA(security: *const c_void, owned: i32, name: *const std::ffi::c_char) -> *mut c_void;
    fn GetLastError() -> u32;
    fn SetEnvironmentVariableA(name: *const std::ffi::c_char, value: *const std::ffi::c_char) -> i32;
}
