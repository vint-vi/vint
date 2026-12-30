//! `Purpose::CpuOnly`: plain host RAM, no D3D12 object.

use std::ffi::c_void;

use enginehook_contract::refusal::Refusal;
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

/// The CPU-only resource has no size the host can commit.
pub const CPU_ALLOC: Refusal = Refusal::new("cpu-alloc");

/// One committed block of ordinary host RAM, released on drop. The engine
/// writes it through the published pointer; nothing here ever copies it to the
/// GPU (the book refuses an upload to a `CpuOnly` entry).
pub struct CpuBlock {
    ptr: *mut c_void,
    size: u64,
}

// SAFETY: the block uniquely owns its allocation; the pointer is only handed
// out as a raw address (the engine's own writes are its business) and the
// release happens once, on drop, from any thread.
unsafe impl Send for CpuBlock {}
unsafe impl Sync for CpuBlock {}

impl CpuBlock {
    /// Commits `size` bytes of zero-initialised read/write memory.
    pub fn new(size: u64) -> Result<Self, Refusal> {
        let len = usize::try_from(size).map_err(|_| CPU_ALLOC)?;
        if len == 0 {
            return Err(CPU_ALLOC);
        }
        // SAFETY: a fresh anonymous allocation; the result is checked below.
        let ptr = enginehook_telemetry::zeroed!(PAGES_CPU_BUFFER, len, unsafe { VirtualAlloc(None, len, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) });
        if ptr.is_null() {
            return Err(CPU_ALLOC);
        }
        Ok(Self { ptr, size })
    }

    pub fn as_ptr(&self) -> *mut c_void {
        self.ptr
    }

    pub const fn size(&self) -> u64 {
        self.size
    }
}

impl Drop for CpuBlock {
    fn drop(&mut self) {
        // SAFETY: `ptr` came from `VirtualAlloc`; size 0 with MEM_RELEASE is
        // the only valid release form, and it runs exactly once.
        let _ = unsafe { VirtualFree(self.ptr, 0, MEM_RELEASE) };
    }
}

impl std::fmt::Debug for CpuBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CpuBlock").field("size", &self.size).finish()
    }
}
