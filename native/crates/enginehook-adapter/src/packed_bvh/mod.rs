//! `rt/packed-bvh-facts`: the title's prebuilt acceleration structures, of
//! which only what its CPU code asks is kept.
//!
//! The archives ship them in the console's own layout, which no PC driver
//! takes: the port builds each one natively from the geometry when the title
//! asks for its rehydrate (`xdxr`). The title still looks at three words of
//! every packed one. The conversion keeps those ([`table`]); the chunk that
//! would hold the bytes is a token without memory
//! ([`crate::streamed_chunks::fill::Piece::Facts`]), its pieces are not read
//! ([`piece`]), and its readers get their answer here.
//!
//! A small one (at most 0x800 bytes) shares the RAM slab with every store and
//! is loaded as before: the readers then compute what the title did.

mod install;
pub mod table;
#[cfg(test)]
mod tests;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use enginehook_contract::refusal::{Refusal, hex, stop_with};
use enginehook_telemetry::count;

use crate::streamed_chunks::gpu;
pub use install::{audit, install, install_table};
use table::Table;

pub const SEAM: &str = "rt/packed-bvh-facts";

enginehook_telemetry::counters! {
    // Pieces of a packed structure's chunk, not read (units = their bytes).
    pub PIECES_SKIPPED = "packed-bvh/pieces-skipped";
    // Structures asked for by the title's readers: from the table, and in the slab.
    pub READS_TABLE = "packed-bvh/reads-table";
    pub READS_SLAB = "packed-bvh/reads-slab";
}

/// A piece no row of the table holds.
pub const RESOURCE_UNKNOWN: Refusal = Refusal::new("packed-bvh-resource-unknown");
/// A piece whose place in the chunk is not its place in the resource.
pub const PIECE_PLACE: Refusal = Refusal::new("packed-bvh-piece-place");
/// A structure read before any piece of its chunk was asked.
pub const CHUNK_UNBOUND: Refusal = Refusal::new("packed-bvh-chunk-unbound");
/// An address in the chunk that starts no structure.
pub const STRUCTURE_UNKNOWN: Refusal = Refusal::new("packed-bvh-structure-unknown");
pub const INSTALLED_TWICE: Refusal = Refusal::new("packed-bvh-installed-twice");

static TABLE: OnceLock<Table> = OnceLock::new();

/// Puts the archives' records in place (boot, before the title runs).
pub fn set_table(table: Table) -> Result<(), Refusal> {
    TABLE.set(table).map_err(|_| INSTALLED_TWICE)
}

/// Per token slot, the row of the resource its chunk holds, plus one (0: none).
struct Bound(OnceLock<Box<[AtomicU32]>>);

static BOUND: Bound = Bound(OnceLock::new());

impl Bound {
    fn slot(&self, address: usize) -> &AtomicU32 {
        &self.0.get_or_init(|| (0..gpu::SLOTS).map(|_| AtomicU32::new(0)).collect())[gpu::slot_of(address)]
    }

    /// Binds the chunk to `row`. One bound to another row stays bound to it.
    fn bind(&self, address: usize, row: u32) -> Result<(), Refusal> {
        match self.slot(address).compare_exchange(0, row + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => Ok(()),
            Err(have) if have == row + 1 => Ok(()),
            Err(_) => Err(PIECE_PLACE),
        }
    }

    fn row(&self, address: usize) -> Option<u32> {
        self.slot(address).load(Ordering::Acquire).checked_sub(1)
    }
}

/// The chunk at the token `base` was given back.
pub(crate) fn unbind(base: usize) {
    BOUND.slot(base).store(0, Ordering::Release);
}

/// Whether the archive's byte at `offset` is of a packed structure without
/// an entry of its own in the store.
pub(crate) fn holds(archive: u64, offset: u64) -> bool {
    TABLE.get().is_some_and(|t| t.find(archive, offset).is_some())
}

/// The title asks the piece at `file_offset` of `archive`, `bytes` long
/// inflated, into the chunk at the token `base`, `at` bytes in: the chunk is
/// that resource's from here on, and nothing is read.
pub(crate) fn piece(archive: u64, file_offset: u64, _bytes: u32, base: usize, at: u64) -> Result<(), Refusal> {
    piece_of(TABLE.get().ok_or(RESOURCE_UNKNOWN)?, archive, file_offset, base, at)?;
    count!(PIECES_SKIPPED, _bytes);
    Ok(())
}

fn piece_of(table: &Table, archive: u64, file_offset: u64, base: usize, at: u64) -> Result<(), Refusal> {
    let (row, first) = table.find(archive, file_offset).ok_or(RESOURCE_UNKNOWN)?;
    if first != (at == 0) {
        return Err(PIECE_PLACE);
    }
    BOUND.bind(base, row)
}

/// What the readers use of a structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Packed {
    /// Where its header is, from its start.
    header: u64,
    /// Its word at `+0x28`.
    size: u64,
    /// The header's first dword.
    word: u32,
}

/// Bits of the header's dword.
const FLAG_18: u32 = 1 << 18;
const FLAG_19: u32 = 1 << 19;
const REHYDRATE: u32 = 1 << 24;

/// The structure at `address` of a chunk without memory.
fn from_table(table: &Table, address: usize) -> Result<Packed, Refusal> {
    let row = BOUND.row(address).ok_or(CHUNK_UNBOUND)?;
    let offset = (address - gpu::base_of(address)) as u64;
    let r = table.record(row, offset).ok_or(STRUCTURE_UNKNOWN)?;
    Ok(Packed { header: u64::from(r.header), size: u64::from(r.size), word: r.word })
}

/// The structure at `address` in memory, as the title computed it.
///
/// # Safety
/// `address` is a packed structure the title reads.
unsafe fn from_memory(address: usize) -> Packed {
    // SAFETY: by this function's contract, the reads the title made here.
    unsafe {
        let end = ((address + 0x20) as *const u64).read_unaligned();
        let size = ((address + 0x28) as *const u64).read_unaligned();
        let header = end.checked_sub(size).unwrap_or(0x38);
        let word = (address.wrapping_add(header as usize) as *const u32).read_unaligned();
        Packed { header, size, word }
    }
}

/// The structure one of the title's readers asks for.
///
/// # Safety
/// As [`from_memory`], or `address` is a token.
unsafe fn packed(address: usize) -> Packed {
    if !gpu::is_token(address) {
        count!(READS_SLAB);
        // SAFETY: by this function's contract.
        return unsafe { from_memory(address) };
    }
    count!(READS_TABLE);
    TABLE.get().ok_or(CHUNK_UNBOUND).and_then(|t| from_table(t, address)).unwrap_or_else(|refusal| stop_with(SEAM, refusal, &[("structure", hex(address as u64))]))
}

/// Whether header bit 19 is clear; `out` is bit 18.
///
/// # Safety
/// The title's call: a packed structure and a byte to write.
pub unsafe extern "system" fn usable(structure: usize, out: *mut u8) -> u8 {
    // SAFETY: by this function's contract.
    unsafe {
        let p = packed(structure);
        out.write(u8::from(p.word & FLAG_18 != 0));
        u8::from(p.word & FLAG_19 == 0)
    }
}

/// Whether it asks for a rehydrate and header bit 19 is clear.
///
/// # Safety
/// The title's call: a packed structure.
pub unsafe extern "system" fn asks_rehydrate(structure: usize) -> u8 {
    // SAFETY: by this function's contract.
    let p = unsafe { packed(structure) };
    u8::from(p.word & (REHYDRATE | FLAG_19) == REHYDRATE)
}

/// The header's address, `out` the size rounded up to 256; null, `out`
/// untouched, for none or header bit 19.
///
/// # Safety
/// The title's call: a packed structure or null, and a word to write.
pub unsafe extern "system" fn header(out: *mut u64, structure: usize) -> usize {
    if structure == 0 {
        return 0;
    }
    // SAFETY: by this function's contract.
    unsafe {
        let p = packed(structure);
        if p.word & FLAG_19 != 0 {
            return 0;
        }
        out.write_unaligned(p.size.wrapping_add(0xFF) & !0xFF);
        structure.wrapping_add(p.header as usize)
    }
}

/// The header's offset in the low half, whether it asks for a rehydrate in
/// the high one.
///
/// # Safety
/// `structure` is the packed structure the title's rehydrate loop is at.
unsafe extern "system" fn rehydrate_header(structure: usize) -> u64 {
    // SAFETY: by this function's contract.
    let p = unsafe { packed(structure) };
    p.header & 0xFFFF_FFFF | u64::from(p.word & REHYDRATE != 0) << 32
}

/// The stub in place of the four instructions of each rehydrate loop that
/// read the structure at `rbx`: `rdi` is the header's offset and ZF whether
/// it does not ask for a rehydrate, as they left them; every other register
/// stays. Entered on the title's 16-byte aligned stack with the return
/// address at `[rsp]`.
#[unsafe(naked)]
pub extern "system" fn rehydrate_entry() {
    core::arch::naked_asm!(
        "push rax",
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "sub rsp, 0x80",
        "movdqu [rsp+0x20], xmm0",
        "movdqu [rsp+0x30], xmm1",
        "movdqu [rsp+0x40], xmm2",
        "movdqu [rsp+0x50], xmm3",
        "movdqu [rsp+0x60], xmm4",
        "movdqu [rsp+0x70], xmm5",
        "mov rcx, rbx",
        "call {host}",
        "movdqu xmm0, [rsp+0x20]",
        "movdqu xmm1, [rsp+0x30]",
        "movdqu xmm2, [rsp+0x40]",
        "movdqu xmm3, [rsp+0x50]",
        "movdqu xmm4, [rsp+0x60]",
        "movdqu xmm5, [rsp+0x70]",
        "mov edi, eax",
        "shr rax, 32",
        "test eax, eax",
        // Nothing from here on changes the flags.
        "lea rsp, [rsp+0x80]",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "ret",
        host = sym rehydrate_header,
    )
}
