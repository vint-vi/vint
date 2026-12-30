//! The pure CPU-lock decision of a booked buffer.
//!
//! The lock byte values match `D3D11_MAP`: the engine maps caller flag 8 to 4,
//! 0x10 to 5, 2 to `2 | (flag & 1)`, else 1.
//!
//! **Discard and NoOverwrite return the same persistent mapping, like the
//! engine's own lock.**
//!
//! The answer writes 0 to the resource-to-unmap slot, so nothing is
//! unmapped. The unlock itself is a seam of its own, shared with the
//! textures (`texture::lock::resource_unlock`): it ends a CPU write
//! (`cpu_write::unlock`).

use enginehook_contract::plan::Purpose;
use enginehook_contract::refusal::Refusal;

use super::{
    CPU_READ_OF_GPU_UPLOAD, LOCK_ON_GPU_ONLY, LOCK_PURPOSE_UNPORTED, LOCK_RANGE_OVERFLOW,
    LOCK_UNKNOWN_MODE,
};

/// The lock byte at `lockrec+0x3c`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockMode {
    Read,
    Write,
    ReadWrite,
    Discard,
    NoOverwrite,
}

impl LockMode {
    pub const fn from_byte(byte: u8) -> Result<Self, Refusal> {
        match byte {
            1 => Ok(Self::Read),
            2 => Ok(Self::Write),
            3 => Ok(Self::ReadWrite),
            4 => Ok(Self::Discard),
            5 => Ok(Self::NoOverwrite),
            _ => Err(LOCK_UNKNOWN_MODE),
        }
    }

    /// Whether the CPU reads through this lock.
    pub const fn reads(self) -> bool {
        matches!(self, Self::Read | Self::ReadWrite)
    }
}

/// What the seam stores into the lock record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockAnswer {
    /// `lockrec+0x00` out CPU pointer: `mapped + offset`.
    pub ptr: usize,
    /// `lockrec+0x08` out pitch: 0.
    pub pitch: u32,
    /// `lockrec+0x18` out size.
    pub size: u64,
    /// `lockrec+0x10` resource to unmap: 0.
    pub unmap: usize,
}

/// Answers a lock of a booked buffer from its purpose. `mapped` is the
/// persistent mapping the book published; `offset`/`size` come from the lock
/// record.
pub fn lock(
    mode_byte: u8,
    purpose: Purpose,
    mapped: usize,
    offset: u64,
    size: u64,
) -> Result<LockAnswer, Refusal> {
    let mode = LockMode::from_byte(mode_byte)?;
    match purpose {
        Purpose::GpuOnly => Err(LOCK_ON_GPU_ONLY),
        Purpose::Upload {
            persistent_map: true,
        } if mapped != 0 => {
            if mode.reads() {
                return Err(CPU_READ_OF_GPU_UPLOAD);
            }
            let ptr = usize::try_from(offset)
                .ok()
                .and_then(|o| mapped.checked_add(o))
                .ok_or(LOCK_RANGE_OVERFLOW)?;
            Ok(LockAnswer {
                ptr,
                pitch: 0,
                size,
                unmap: 0,
            })
        }
        _ => Err(LOCK_PURPOSE_UNPORTED),
    }
}
