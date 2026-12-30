//! Names for the return addresses of a stall sample. Runs only while no
//! thread is suspended.
//!
//! - a title frame: the app's describer (`title+0x<rva> va=0x<va>`);
//! - a frame of the host executable: `<exe>+0x<offset> <symbol>+0x<disp>`,
//!   the symbol from the PDB through dbghelp (its own session handle, so it
//!   never shares state with a panic backtrace);
//! - any other module: `<module>+0x<offset>`, from a module list read with
//!   `EnumProcessModules` (a PEB read, no loader lock) at the start of each
//!   stall;
//! - an address in no module (generated code): `0x<address>`.

use std::fmt::Write as _;

use windows_sys::Win32::Foundation::{HANDLE, HMODULE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    SYMBOL_INFOW, SYMOPT_DEFERRED_LOADS, SYMOPT_FAIL_CRITICAL_ERRORS, SYMOPT_NO_PROMPTS, SYMOPT_UNDNAME,
    SymFromAddrW, SymInitializeW, SymLoadModuleExW, SymSetOptions,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::ProcessStatus::{K32EnumProcessModules, K32GetModuleFileNameExW, K32GetModuleInformation, MODULEINFO};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// The dbghelp session id: dbghelp accepts any unique value in place of a
/// process handle when it does not invade the process.
const SESSION: usize = 0x5354_414c;
const NAME_CHARS: usize = 512;

#[derive(Clone, Debug)]
struct Module {
    base: usize,
    size: usize,
    name: String,
    path: Vec<u16>,
}

/// Names addresses: the module list, the host executable's symbols and the
/// app's title describer.
pub struct Places {
    modules: Vec<Module>,
    exe: usize,
    exe_name: String,
    symbols: Option<bool>,
    title: fn(usize) -> Option<String>,
    symbol_buffer: Vec<u64>,
}

impl Places {
    /// `title` names a title address (`None` outside the title).
    pub fn new(title: fn(usize) -> Option<String>) -> Self {
        // SAFETY: the executable's own module handle.
        let exe = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
        let mut places = Self {
            modules: Vec::new(),
            exe,
            exe_name: String::new(),
            symbols: None,
            title,
            symbol_buffer: vec![0u64; (size_of::<SYMBOL_INFOW>() + NAME_CHARS * 2) / 8 + 1],
        };
        places.refresh();
        places.exe_name = places.modules.iter().find(|m| m.base == exe).map(|m| m.name.clone()).unwrap_or_default();
        places
    }

    /// The host executable's file name (`enginehook.exe`).
    pub fn exe_name(&self) -> &str {
        &self.exe_name
    }

    /// Reads the module list again (modules loaded since).
    pub fn refresh(&mut self) {
        let mut handles = vec![std::ptr::null_mut::<core::ffi::c_void>(); 1024];
        let mut needed = 0u32;
        // SAFETY: the pseudo handle of this process; a writable array.
        let process = unsafe { GetCurrentProcess() };
        for _ in 0..3 {
            let bytes = (handles.len() * size_of::<HMODULE>()) as u32;
            // SAFETY: as above.
            if unsafe { K32EnumProcessModules(process, handles.as_mut_ptr(), bytes, &mut needed) } == 0 {
                return;
            }
            if needed as usize <= bytes as usize {
                handles.truncate(needed as usize / size_of::<HMODULE>());
                break;
            }
            handles.resize(needed as usize / size_of::<HMODULE>() + 64, std::ptr::null_mut());
        }
        let mut modules = Vec::with_capacity(handles.len());
        for module in handles {
            let mut info = MODULEINFO { lpBaseOfDll: std::ptr::null_mut(), SizeOfImage: 0, EntryPoint: std::ptr::null_mut() };
            // SAFETY: a module of this process; an out record of its size.
            if unsafe { K32GetModuleInformation(process, module, &mut info, size_of::<MODULEINFO>() as u32) } == 0 {
                continue;
            }
            let mut path = [0u16; 520];
            // SAFETY: as above; a writable path buffer.
            let len = unsafe { K32GetModuleFileNameExW(process, module, path.as_mut_ptr(), path.len() as u32) } as usize;
            let full = String::from_utf16_lossy(&path[..len]);
            let name = full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string();
            let mut path = path[..len].to_vec();
            path.push(0);
            modules.push(Module { base: info.lpBaseOfDll as usize, size: info.SizeOfImage as usize, name, path });
        }
        modules.sort_by_key(|m| m.base);
        self.modules = modules;
    }

    fn module(&self, address: usize) -> Option<&Module> {
        let at = self.modules.partition_point(|m| m.base <= address);
        let module = self.modules.get(at.checked_sub(1)?)?;
        (address - module.base < module.size).then_some(module)
    }

    /// One frame's text. `returned`: the address is a return address (its
    /// symbol is looked up one byte before, inside the call).
    pub fn describe(&mut self, address: usize, returned: bool) -> String {
        if let Some(text) = (self.title)(address) {
            return text;
        }
        let Some(module) = self.module(address) else {
            return format!("{address:#x}");
        };
        let mut text = format!("{}+{:#x}", module.name, address - module.base);
        if module.base == self.exe {
            let lookup = if returned { address - 1 } else { address };
            if let Some((name, disp)) = self.symbol(lookup) {
                let _ = write!(text, " {name}+{:#x}", disp + u64::from(returned));
            }
        }
        text
    }

    /// The frames of a stack, ` < `-joined (innermost first).
    pub fn chain(&mut self, frames: &[usize]) -> String {
        let parts: Vec<String> = frames.iter().enumerate().map(|(i, pc)| self.describe(*pc, i != 0)).collect();
        parts.join(" < ")
    }

    /// The host executable's symbol at `address`: name and displacement.
    fn symbol(&mut self, address: usize) -> Option<(String, u64)> {
        if self.symbols.is_none() {
            self.symbols = Some(self.load_symbols());
        }
        if self.symbols != Some(true) {
            return None;
        }
        let info = self.symbol_buffer.as_mut_ptr().cast::<SYMBOL_INFOW>();
        let mut disp = 0u64;
        // SAFETY: the buffer holds a SYMBOL_INFOW plus NAME_CHARS name
        // characters and is 8-byte aligned; the session was initialised.
        unsafe {
            (*info).SizeOfStruct = size_of::<SYMBOL_INFOW>() as u32;
            (*info).MaxNameLen = NAME_CHARS as u32;
            if SymFromAddrW(SESSION as HANDLE, address as u64, &mut disp, info) == 0 {
                return None;
            }
            let len = ((*info).NameLen as usize).min(NAME_CHARS);
            let name = std::slice::from_raw_parts((*info).Name.as_ptr(), len);
            Some((String::from_utf16_lossy(name), disp))
        }
    }

    /// Opens the dbghelp session and loads the executable's PDB (found
    /// beside it). Once.
    fn load_symbols(&self) -> bool {
        let Some(exe) = self.modules.iter().find(|m| m.base == self.exe) else {
            return false;
        };
        let dir: Vec<u16> = match exe.path.iter().rposition(|c| *c == u16::from(b'\\')) {
            Some(at) => exe.path[..at].iter().copied().chain([0]).collect(),
            None => vec![0],
        };
        // SAFETY: dbghelp calls with null-terminated paths and our session
        // id; no thread is suspended.
        unsafe {
            SymSetOptions(SYMOPT_UNDNAME | SYMOPT_DEFERRED_LOADS | SYMOPT_FAIL_CRITICAL_ERRORS | SYMOPT_NO_PROMPTS);
            if SymInitializeW(SESSION as HANDLE, dir.as_ptr(), 0) == 0 {
                return false;
            }
            SymLoadModuleExW(
                SESSION as HANDLE,
                std::ptr::null_mut(),
                exe.path.as_ptr(),
                std::ptr::null(),
                exe.base as u64,
                exe.size as u32,
                std::ptr::null(),
                0,
            ) != 0
        }
    }
}
