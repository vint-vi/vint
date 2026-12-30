use anyhow::{Result, bail};
use windows_sys::Win32::System::Diagnostics::Debug::{
    DebugBreak, FlushInstructionCache, IsDebuggerPresent,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc, VirtualProtect,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnimplementedPolicy {
    #[default]
    Trap,
    /// Always a named stop (`STRICT STOP`), never a return value: for imports
    /// whose silent success would be a fake (the graphics and memory scope).
    Stop,
}

#[derive(Debug)]
pub struct ImportSite {
    pub dll: String,
    pub symbol: String,
    pub policy: UnimplementedPolicy,
}

/// `module+0xoffset` for a return address (the raw address when unmapped).
fn named_frame(at: usize) -> String {
    crate::report::crash::module_of(at).unwrap_or_else(|| format!("{at:#x}"))
}

extern "system" fn unimplemented_import(site: &'static ImportSite) -> u64 {
    tracing::error!(dll = %site.dll, symbol = %site.symbol, "unimplemented import called");
    let mut frames = [std::ptr::null_mut::<std::ffi::c_void>(); 16];
    let n = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(
            0,
            frames.len() as u32,
            frames.as_mut_ptr(),
            std::ptr::null_mut(),
        )
    };
    tracing::error!(
        dll = %site.dll,
        symbol = %site.symbol,
        frames = ?&frames[..usize::from(n)],
        "unimplemented import caller"
    );
    let (dll, symbol) = (&site.dll, &site.symbol);
    let callers = frames[..usize::from(n)]
        .iter()
        .map(|frame| named_frame(*frame as usize))
        .collect::<Vec<_>>()
        .join(" ");
    if site.policy == UnimplementedPolicy::Stop {
        // Through the stop's own writer: the run log has the line before the
        // abort, also when nobody reads stderr (a game the launcher started).
        enginehook_contract::sink::urgent_stop(&format!(
            "STRICT STOP seam=hle-graphics-import refusal=hle-graphics-import-{symbol} dll={dll} callers=\"{callers}\""
        ));
    }
    let text =
        format!("EngineHook: unimplemented import {dll}!{symbol} called; caller frames [{callers}]");
    crate::log_crash(&text);
    unsafe {
        if IsDebuggerPresent() != 0 {
            DebugBreak();
        }
    }
    std::process::abort();
}

const THUNK_SIZE: usize = 32;

pub(crate) struct ThunkBlock {
    base: *mut u8,
    len: usize,
    used: usize,
}

impl ThunkBlock {
    pub(crate) fn new(count: usize) -> Result<Self> {
        let len = (count.max(1) * THUNK_SIZE).next_multiple_of(4096);
        let base = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                len,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        } as *mut u8;
        if base.is_null() {
            bail!(
                "VirtualAlloc for import stubs failed: {}",
                std::io::Error::last_os_error()
            );
        }
        Ok(ThunkBlock { base, len, used: 0 })
    }

    pub(crate) fn emit(&mut self, site: &'static ImportSite) -> Result<usize> {
        if self.used + THUNK_SIZE > self.len {
            bail!("import stub block is full");
        }
        let mut code = [0xCC_u8; THUNK_SIZE];
        code[0..2].copy_from_slice(&[0x48, 0xB9]);
        code[2..10].copy_from_slice(&(site as *const ImportSite as u64).to_le_bytes());
        code[10..12].copy_from_slice(&[0x48, 0xB8]);
        let handler = unimplemented_import as extern "system" fn(&'static ImportSite) -> u64;
        code[12..20].copy_from_slice(&(handler as *const () as u64).to_le_bytes());
        code[20..22].copy_from_slice(&[0xFF, 0xE0]);
        let at = unsafe {
            let at = self.base.add(self.used);
            std::ptr::copy_nonoverlapping(code.as_ptr(), at, THUNK_SIZE);
            at
        };
        self.used += THUNK_SIZE;
        Ok(at as usize)
    }

    pub(crate) fn seal(self) -> Result<()> {
        let mut old = 0;
        let ok = unsafe { VirtualProtect(self.base as _, self.len, PAGE_EXECUTE_READ, &mut old) };
        if ok == 0 {
            bail!(
                "VirtualProtect for import stubs failed: {}",
                std::io::Error::last_os_error()
            );
        }
        unsafe { FlushInstructionCache(GetCurrentProcess(), self.base as _, self.len) };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trap_child() {
        let Some(log) = std::env::var_os("ENGINEHOOK_TRAP_LOG") else {
            return;
        };
        crate::log_crashes_to(log.into(), "test");
        let site = Box::leak(Box::new(ImportSite {
            dll: "probe.dll".into(),
            symbol: "Missing".into(),
            policy: UnimplementedPolicy::Trap,
        }));
        unimplemented_import(site);
    }

    #[test]
    fn a_trapped_import_is_in_the_crash_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("crashes.log");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "load::thunks::tests::trap_child", "--nocapture"])
            .env("ENGINEHOOK_TRAP_LOG", &log)
            .output()
            .unwrap();
        assert!(!out.status.success(), "the trap ends the process");
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        let named = text.contains("EngineHook: unimplemented import probe.dll!Missing called");
        assert!(named, "crash log: {text:?}");
    }
}
