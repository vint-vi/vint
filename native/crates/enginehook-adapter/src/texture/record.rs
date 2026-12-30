//! The engine texture record and request, read by field offset.
//!
//! Offsets are from the contract. The readers copy the fields out of a
//! byte slice (or a raw pointer over the same bytes); they keep no reference
//! to the engine memory.

use super::{RECORD_TRUNCATED, Refusal};

/// Offsets inside the engine record.
pub mod off {
    pub const BIND: usize = 0x0E;
    pub const FLAGS: usize = 0x10;
    /// u16 state slot (1-based, 0 = none): the engine's state entry, which
    /// holds a target's optimized clear value ([`super::super::clear`]).
    pub const STATE_SLOT: usize = 0x12;
    /// Output: the engine backing; 0 natively.
    pub const BACKING: usize = 0x18;
    /// Output: the `ID3D12Resource*`.
    pub const RESOURCE: usize = 0x20;
    /// The compact descriptor (14 bytes).
    pub const WIDTH: usize = 0x38;
    pub const HEIGHT: usize = 0x3A;
    pub const DEPTH_OR_ARRAY: usize = 0x3C;
    pub const KIND: usize = 0x3E;
    pub const FORMAT: usize = 0x3F;
    pub const SELECTOR: usize = 0x40;
    pub const MSAA: usize = 0x41;
    pub const MIPS: usize = 0x42;
    pub const FLAGS_C: usize = 0x44;
    pub const FLAGS_D: usize = 0x45;
    /// The view format the engine declares for the texture (top byte of the
    /// dword at `+0x48`; read for a format-override view). 0 = none.
    pub const VIEW_FORMAT: usize = 0x4B;
}

/// Offsets inside the create request (`rdx`, may be absent).
pub mod req_off {
    /// Linear source pointer (valid only during the call).
    pub const SRC: usize = 0x00;
    /// Window: backing that already holds console-tiled bytes.
    pub const WINDOW: usize = 0x10;
    /// Window size in bytes.
    pub const WINDOW_LEN: usize = 0x18;
    /// Non-zero u32 selects arm A (alias). The create tests a dword; the callers
    /// write a dword here and a byte at `+0x24`, and `+0x25..+0x27` is stack
    /// padding.
    pub const ALIAS: usize = 0x20;
}

/// Tag (`+0x10 >> 7 & 0x3F`) of a texture record (`0x980` in the engine's
/// `& 0x1F80` test).
pub const TAG_TEXTURE: u16 = 0x13;

/// Bytes of the record the decode reads (through `+0x4B`).
pub const RECORD_READ_LEN: usize = 0x4C;
/// Bytes of the request the decode reads (through the u32 alias word).
pub const REQUEST_READ_LEN: usize = 0x24;
/// Bytes of the record the write-back covers (through `+0x20`).
pub const RECORD_WRITE_LEN: usize = 0x28;

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

/// The decoded fields of the engine texture record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Record {
    /// `+0x0E` bind word: 0x08 SRV, 0x20 RT, 0x40 DS, 0x80 UAV, 0x100/0x200
    /// CPU access.
    pub bind: u16,
    /// `+0x10` flags word.
    pub flags: u16,
    pub width: u16,
    pub height: u16,
    /// Array size (1D/2D/cube faces) or depth (3D).
    pub depth_or_array: u16,
    /// 0 = 1D, 1 = 2D, 2 = cube, 3 = 3D.
    pub kind: u8,
    /// DXGI format number (console numbering).
    pub format: u8,
    /// Swizzle selector: 0 linear, 0xFF XG-suggested, n mode.
    pub selector: u8,
    /// MSAA index into the engine's sample table; 0 = one sample.
    pub msaa: u8,
    pub mips: u8,
    /// `+0x44`: bit 3 display target, bit 4 placed at window.
    pub flags_c: u8,
    /// `+0x45`: bit 4 UAV on display targets.
    pub flags_d: u8,
    /// `+0x4B`: declared view format (console numbering), 0 = none.
    pub view_format: u8,
    /// `+0x12`: state slot (1-based), 0 = none.
    pub state_slot: u16,
}

impl Record {
    /// Reads the fields from the record's bytes (at least [`RECORD_READ_LEN`]).
    pub fn parse(bytes: &[u8]) -> Result<Self, Refusal> {
        if bytes.len() < RECORD_READ_LEN {
            return Err(RECORD_TRUNCATED);
        }
        Ok(Self {
            bind: u16_at(bytes, off::BIND),
            flags: u16_at(bytes, off::FLAGS),
            width: u16_at(bytes, off::WIDTH),
            height: u16_at(bytes, off::HEIGHT),
            depth_or_array: u16_at(bytes, off::DEPTH_OR_ARRAY),
            kind: bytes[off::KIND],
            format: bytes[off::FORMAT],
            selector: bytes[off::SELECTOR],
            msaa: bytes[off::MSAA],
            mips: bytes[off::MIPS],
            flags_c: bytes[off::FLAGS_C],
            flags_d: bytes[off::FLAGS_D],
            view_format: bytes[off::VIEW_FORMAT],
            state_slot: u16_at(bytes, off::STATE_SLOT),
        })
    }

    /// Reads the fields through a raw record pointer.
    ///
    /// # Safety
    /// `ptr` must be valid for reads of [`RECORD_READ_LEN`] bytes.
    pub unsafe fn read(ptr: *const u8) -> Self {
        // SAFETY: the caller guarantees RECORD_READ_LEN readable bytes.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, RECORD_READ_LEN) };
        Self::parse(bytes).expect("slice has RECORD_READ_LEN bytes")
    }

    /// Alloc class: `+0x10` bits 3-4.
    pub const fn alloc_class(&self) -> u16 {
        (self.flags >> 3) & 3
    }

    /// Tag: `+0x10` bits 7-12.
    pub const fn tag(&self) -> u16 {
        (self.flags >> 7) & 0x3F
    }

    /// Arm C: compact `+0xC & 0x10` (record `+0x44`).
    pub const fn placed_at_window(&self) -> bool {
        self.flags_c & 0x10 != 0
    }

    /// Arm E: compact `+0xC & 8` (record `+0x44`).
    pub const fn display(&self) -> bool {
        self.flags_c & 8 != 0
    }

    /// `+0x45` bit 4: the builder adds UAV to a display target.
    pub const fn display_uav(&self) -> bool {
        self.flags_d & 0x10 != 0
    }
}

/// What the request's `+0x10` window is, as stated by the engine decision
/// that built the request. The create seam cannot tell it from the bytes; a
/// caller seam that knows it states it ([`super::backing`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowRole {
    /// The window holds the texture's console image.
    #[default]
    Content,
    Backing,
    /// As [`Self::Backing`], for the slots of an engine function: the UAV of these
    /// D16 targets has one user, the title's depth copy (`crate::depth_copy`), so
    /// they need no UAV companion.
    CopiedBacking,
    /// As [`Self::Backing`], for a texture that is no target: the GPU fills it by
    /// copies only.
    GpuCopied,
    /// The window is the console memory of a Bink video plane the decoder writes
    /// every video frame: no content at create; the texture gets a persistent CPU
    /// plane and its copy at the frame-ready decision.
    PlaneMemory,
}

/// The create request (`rdx`, may be absent).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// `+0x00` linear source pointer.
    pub src: u64,
    /// `+0x10` window holding console-tiled bytes.
    pub window: u64,
    /// `+0x18` bytes readable at the window.
    pub window_len: u64,
    /// `+0x20` u32 alias word (arm A).
    pub alias: u32,
    /// Not a request byte: the caller seam's statement about the window.
    pub window_role: WindowRole,
}

impl Request {
    /// Reads the fields from the request's bytes (at least [`REQUEST_READ_LEN`]).
    pub fn parse(bytes: &[u8]) -> Result<Self, Refusal> {
        if bytes.len() < REQUEST_READ_LEN {
            return Err(RECORD_TRUNCATED);
        }
        Ok(Self {
            src: u64_at(bytes, req_off::SRC),
            window: u64_at(bytes, req_off::WINDOW),
            window_len: u64_at(bytes, req_off::WINDOW_LEN),
            alias: u32_at(bytes, req_off::ALIAS),
            window_role: WindowRole::Content,
        })
    }

    /// Reads the fields through a raw request pointer.
    ///
    /// # Safety
    /// `ptr` must be valid for reads of [`REQUEST_READ_LEN`] bytes.
    pub unsafe fn read(ptr: *const u8) -> Self {
        // SAFETY: the caller guarantees REQUEST_READ_LEN readable bytes.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, REQUEST_READ_LEN) };
        Self::parse(bytes).expect("slice has REQUEST_READ_LEN bytes")
    }
}
