//! Stubs for imports nobody implements yet.
//!
//! Each unresolved import gets 32 bytes of generated code:
//!
//! ```text
//! mov rcx, <&'static ImportSite>   ; 48 B9 imm64
//! mov rax, <unimplemented_import>  ; 48 B8 imm64
//! jmp rax                          ; FF E0
//! ```
//!
//! The jump keeps the title's return address on the stack, so the handler
//! returns straight to the caller. Bring-up then shows exactly which API to
//! implement next, rather than failing at load time.

use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use windows_sys::Win32::System::Diagnostics::Debug::{
    DebugBreak, FlushInstructionCache, IsDebuggerPresent,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_READWRITE, VirtualAlloc,
    VirtualFree, VirtualProtect,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// What an unimplemented import does when called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnimplementedPolicy {
    /// Log, break into an attached debugger, then abort. The default:
    /// silently continuing usually crashes later and further from the cause.
    #[default]
    Trap,
    /// Log once per import and return 0. Useful to push through bring-up.
    ReturnZero,
}

/// Identifies one unresolved import. Leaked: lives as long as the process.
#[derive(Debug)]
pub struct ImportSite {
    pub dll: String,
    pub symbol: String,
    pub policy: UnimplementedPolicy,
    pub calls: AtomicU64,
}

extern "system" fn unimplemented_import(site: &'static ImportSite) -> u64 {
    let previous = site.calls.fetch_add(1, Ordering::Relaxed);
    match site.policy {
        UnimplementedPolicy::ReturnZero => {
            if previous == 0 {
                tracing::warn!(dll = %site.dll, symbol = %site.symbol, "unimplemented import: called, returning 0");
            }
            0
        }
        UnimplementedPolicy::Trap => {
            tracing::error!(dll = %site.dll, symbol = %site.symbol, "unimplemented import: called");
            // Into the crash log too: `abort` ends the process without
            // running the handlers that write it.
            let (dll, symbol) = (&site.dll, &site.symbol);
            let text = format!("vint: unimplemented import {dll}!{symbol} called");
            crate::log_crash(&text);
            // SAFETY: plain Win32 calls without preconditions.
            unsafe {
                if IsDebuggerPresent() != 0 {
                    DebugBreak();
                }
            }
            std::process::abort();
        }
    }
}

/// A private allocation until its address is published. Failed setup frees
/// it, but a published stub can be called for the rest of the process.
pub(crate) struct Allocation {
    base: *mut u8,
    len: usize,
}

impl Allocation {
    pub(crate) fn new(len: usize) -> std::io::Result<Self> {
        // SAFETY: fresh anonymous allocation.
        let base = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                len,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if base.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self {
            base: base.cast(),
            len,
        })
    }

    pub(crate) fn near(base: usize, size: usize, len: usize) -> Result<Self> {
        Ok(Self {
            base: crate::tls::near_block(base, size, len)?,
            len,
        })
    }

    pub(crate) fn base(&self) -> *mut u8 {
        self.base
    }

    pub(crate) fn seal(&self) -> std::io::Result<()> {
        let mut old = 0;
        // SAFETY: both operations cover only our own allocation.
        unsafe {
            if VirtualProtect(self.base.cast(), self.len, PAGE_EXECUTE_READ, &mut old) == 0
                || FlushInstructionCache(GetCurrentProcess(), self.base.cast(), self.len) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(crate) fn publish(self) -> usize {
        let address = self.base as usize;
        std::mem::forget(self);
        address
    }
}

impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: an unpublished allocation is still exclusively ours.
        unsafe { VirtualFree(self.base.cast(), 0, MEM_RELEASE) };
    }
}

pub(crate) const CALLBACK_SIZE: usize = 24;

/// Return and replay callbacks carry a site index or entry pointer in R11.
/// Keep the same register layout and padding for both kinds of callback.
pub(crate) fn callback_stub(site: usize, thunk: usize) -> [u8; CALLBACK_SIZE] {
    let mut code = [0xCC; CALLBACK_SIZE];
    code[..2].copy_from_slice(&[0x49, 0xBB]); // mov r11, site
    code[2..10].copy_from_slice(&site.to_le_bytes());
    code[10..12].copy_from_slice(&[0x48, 0xB8]); // mov rax, thunk
    code[12..20].copy_from_slice(&thunk.to_le_bytes());
    code[20..22].copy_from_slice(&[0xFF, 0xE0]); // jmp rax
    code
}

/// Prepare every unresolved import before exposing any address. The sites
/// stay in one fixed allocation so the stubs can keep their pointers.
pub(crate) fn import_stubs(
    sites: Vec<(u32, ImportSite)>,
    slots: &mut Vec<(u32, usize)>,
) -> Result<()> {
    const THUNK_SIZE: usize = 32;
    let sites = sites.into_boxed_slice();
    let block = Allocation::new(sites.len() * THUNK_SIZE).context("allocating import stubs")?;
    let handler = unimplemented_import as extern "system" fn(&'static ImportSite) -> u64;
    for (i, (_, site)) in sites.iter().enumerate() {
        let mut code = [0xCC_u8; THUNK_SIZE]; // int3 padding
        code[0..2].copy_from_slice(&[0x48, 0xB9]);
        code[2..10].copy_from_slice(&(site as *const ImportSite as u64).to_le_bytes());
        code[10..12].copy_from_slice(&[0x48, 0xB8]);
        code[12..20].copy_from_slice(&(handler as *const () as u64).to_le_bytes());
        code[20..22].copy_from_slice(&[0xFF, 0xE0]);
        // SAFETY: one slot per site in this writable allocation.
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), block.base.add(i * THUNK_SIZE), THUNK_SIZE)
        };
    }
    block.seal().context("making import stubs executable")?;
    let base = block.publish();
    for (i, (slot, _)) in Box::leak(sites).iter().enumerate() {
        slots.push((*slot, base + i * THUNK_SIZE));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unresolved_imports_keep_their_slots_and_return_policy() {
        let sites = [24, 8].map(|slot| {
            (
                slot,
                ImportSite {
                    dll: "synthetic.dll".into(),
                    symbol: format!("test_{slot}"),
                    policy: UnimplementedPolicy::ReturnZero,
                    calls: AtomicU64::new(0),
                },
            )
        });
        let mut slots = Vec::new();
        import_stubs(Vec::from(sites), &mut slots).unwrap();
        assert_eq!(slots.len(), 2);
        assert_eq!((slots[0].0, slots[1].0), (24, 8));
        assert_eq!(slots[1].1 - slots[0].1, 32);
        for (_, address) in slots {
            // SAFETY: the test has generated two zero-returning import stubs.
            let stub: extern "system" fn() -> u64 = unsafe { std::mem::transmute(address) };
            assert_eq!(stub(), 0);
        }
    }
}
