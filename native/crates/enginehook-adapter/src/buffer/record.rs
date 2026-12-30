//! The engine buffer record and request, read by field offset.
//!
//! Offsets are from the contract. The readers copy the fields out of a
//! byte slice (or a raw pointer wrapper over the same bytes); they keep no
//! reference to the engine memory.

use enginehook_contract::plan::Purpose;

use super::{RECORD_TRUNCATED, Refusal};

/// Offsets inside the engine record.
pub mod off {
    pub const ELEM_SIZE: usize = 0x08;
    pub const COUNT: usize = 0x0C;
    pub const BIND: usize = 0x0E;
    pub const FLAGS: usize = 0x10;
    pub const SLOT: usize = 0x12;
    /// Output: persistent CPU pointer.
    pub const BACKING: usize = 0x18;
    /// Output: the `ID3D12Resource*`.
    pub const RESOURCE: usize = 0x20;
    /// Output: the GPU virtual address.
    pub const GPU_ADDRESS: usize = 0x38;
    /// `+0x14`: the byte offset the engine's own lock adds when
    /// [`super::RECORD_OFFSET_FLAGS`] is set.
    pub const RECORD_OFFSET: usize = 0x14;
}

/// Tag (`+0x10 >> 7 & 0x3F`) of a texture record: the lock goes to the
/// texture contract (`0x980` in the engine's `& 0x1F80` test).
pub const TAG_TEXTURE: u16 = 0x13;
/// Tag 44 (`0x1600`): the engine's lock returns `+0x18 + offset` with no `Map`.
pub const TAG_DIRECT_BACKING: u16 = 0x2C;
/// `+0x10 & 0x2040`: the record carries a byte offset at `+0x14`.
pub const RECORD_OFFSET_FLAGS: u16 = 0x2040;

/// Offsets inside the engine's lock record.
pub mod lock_off {
    /// Out: the CPU pointer (u64).
    pub const PTR: usize = 0x00;
    /// Out: the pitch (u64).
    pub const PITCH: usize = 0x08;
    /// Out: the resource to unmap (u64); 0 makes the engine's unlock a no-op.
    pub const UNMAP: usize = 0x10;
    /// Out: the size (u32).
    pub const SIZE: usize = 0x18;
    /// In: the engine buffer record.
    pub const RECORD: usize = 0x30;
    /// In: the subresource passed to `Map` (generic arm) or the byte offset
    /// added to `+0x18` (tag-44 arm).
    pub const OFFSET: usize = 0x38;
    /// In: the lock byte (1 read, 2 write, 3 read-write, 4 discard, 5 no-overwrite).
    pub const MODE: usize = 0x3C;
    /// Bytes of the lock record the seam reads or writes.
    pub const LEN: usize = 0x40;
}

/// Offsets inside the create request.
pub mod req_off {
    pub const SRC: usize = 0x00;
    pub const SRC_SIZE: usize = 0x08;
    pub const BLOCK: usize = 0x10;
}

/// Bytes of the record the decode reads (through the state slot).
pub const RECORD_READ_LEN: usize = 0x14;
/// Bytes of the request the decode reads (through the `+0x10` block).
pub const REQUEST_READ_LEN: usize = 0x18;
/// Bytes of the record the write-back covers (through `+0x38`).
pub const RECORD_WRITE_LEN: usize = 0x40;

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

/// The decoded fields of the engine buffer record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    /// `+0x08` element size.
    pub elem_size: u32,
    /// `+0x0C` raw word; the element count is `& 0xFFF`.
    pub count_word: u16,
    /// `+0x0E` bind word.
    pub bind: u16,
    /// `+0x10` flags word.
    pub flags: u16,
    /// `+0x12` 1-based state slot, 0 = none.
    pub slot: u16,
}

impl Record {
    /// Reads the fields from the record's bytes (at least [`RECORD_READ_LEN`]).
    pub fn parse(bytes: &[u8]) -> Result<Self, Refusal> {
        if bytes.len() < RECORD_READ_LEN {
            return Err(RECORD_TRUNCATED);
        }
        Ok(Self {
            elem_size: u32_at(bytes, off::ELEM_SIZE),
            count_word: u16_at(bytes, off::COUNT),
            bind: u16_at(bytes, off::BIND),
            flags: u16_at(bytes, off::FLAGS),
            slot: u16_at(bytes, off::SLOT),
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

    /// Element count: `+0x0C & 0xFFF`.
    pub const fn count(&self) -> u32 {
        (self.count_word & 0xFFF) as u32
    }

    /// Kind: `+0x10` bits 0-1.
    pub const fn kind(&self) -> u16 {
        self.flags & 3
    }

    /// Owned-backing bit: `+0x10` bit 2.
    pub const fn owned(&self) -> bool {
        self.flags & 4 != 0
    }

    /// Alloc class: `+0x10` bits 3-4.
    pub const fn alloc_class(&self) -> u16 {
        (self.flags >> 3) & 3
    }

    /// Tag: `+0x10` bits 7-12.
    pub const fn tag(&self) -> u16 {
        (self.flags >> 7) & 0x3F
    }

    /// Whether the engine's lock adds the `+0x14` offset (`flags & 0x2040`).
    pub const fn has_record_offset(&self) -> bool {
        self.flags & RECORD_OFFSET_FLAGS != 0
    }

    /// The engine lock's size answer: `elem_size * count` (not rounded).
    pub const fn lock_size(&self) -> u32 {
        self.elem_size.wrapping_mul(self.count())
    }
}

/// The create request (`rdx` at the funnel, may be absent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    /// `+0x00` source pointer (valid only during the call).
    pub src: u64,
    /// `+0x08` source size.
    pub src_size: u64,
    /// `+0x10` caller block; non-zero is refused except at the content entries.
    pub block: u64,
}

impl Request {
    /// Reads the fields from the request's bytes (at least [`REQUEST_READ_LEN`]).
    pub fn parse(bytes: &[u8]) -> Result<Self, Refusal> {
        if bytes.len() < REQUEST_READ_LEN {
            return Err(RECORD_TRUNCATED);
        }
        Ok(Self {
            src: u64_at(bytes, req_off::SRC),
            src_size: u64_at(bytes, req_off::SRC_SIZE),
            block: u64_at(bytes, req_off::BLOCK),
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

/// What the seam stores into the record after the book holds the entry.
/// A value only: the stores happen in the seam.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Writeback {
    /// `+0x18`: the persistent CPU pointer for uploads, 0 for GPU-only.
    pub backing: u64,
    /// `+0x20`: the `ID3D12Resource*`.
    pub resource: u64,
    /// `+0x38`: the resource GPU virtual address.
    pub gpu_address: u64,
}

impl Writeback {
    /// What to write for a booked buffer. `mapped` must be non-zero exactly
    /// when the purpose is mapped; otherwise the shape is refused.
    pub fn new(
        purpose: Purpose,
        resource: u64,
        gpu_address: u64,
        mapped: u64,
    ) -> Result<Self, Refusal> {
        if purpose.mapped() != (mapped != 0) || resource == 0 {
            return Err(Refusal::new("buffer-writeback-inconsistent"));
        }
        Ok(Self {
            backing: mapped,
            resource,
            gpu_address,
        })
    }

    /// Stores the three outputs into a record image of [`RECORD_WRITE_LEN`]
    /// bytes (the seam does the same stores into engine memory).
    pub fn store(&self, record: &mut [u8]) -> Result<(), Refusal> {
        if record.len() < RECORD_WRITE_LEN {
            return Err(RECORD_TRUNCATED);
        }
        for (at, v) in [
            (off::BACKING, self.backing),
            (off::RESOURCE, self.resource),
            (off::GPU_ADDRESS, self.gpu_address),
        ] {
            record[at..at + 8].copy_from_slice(&v.to_le_bytes());
        }
        Ok(())
    }
}
