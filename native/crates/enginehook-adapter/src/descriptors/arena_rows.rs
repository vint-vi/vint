//! Rows of seams `create/descriptor-regions` and `arena/descriptor-nodes`:
//! decode, the facts they name, and the patches.
//!
//! The node arena's block reuse needs no row: the block acquire checks the
//! block's token with the engine's own function, which reads
//! `GetCompletedValue` of the queue's device slot `0x120` fence, i.e. the
//! native console fence the same native queue signals after the packet's
//! lists.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::sitetable::SiteEntry;
use enginehook_seam::{DetourError, call_site, call_stub, jump_stub, patch, patch_data, replace};

use super::constants::{constants_cbv, constants_cbv_b};
use super::arena_census;
use super::convert::{self, Site};
use super::frame_pools::{self, Parts, Tables};
use super::{pool, pool_census};
use super::regions::{self, Facts, WriteArgs, regions_create};

/// Seam of the node-arena rows (CBV alignment).
pub const SEAM_NODES: &str = "arena/descriptor-nodes";

/// Rows: entry, 11 globals, slot call, engine call, write args (regions); the
/// seven CBV alignments, the three constants rows of each context side, the
/// allocator's kind alignment table (two rows: a site row holds at most 64
/// bytes) and its reader, and the instance constants pool's unit count, two
/// free alignments, two exhaustion paths, its set-up, its two globals (limit,
/// bitmap) and the two rows of a texture's change, the frame pools' five
/// tables, their layout call and its R4 size, the six steps from a CPU address
/// to a byte of the arena, the six of the records of the batches the card
/// culls and the one of the copy recorder's texture rows (nodes).
pub const ROW_COUNT: usize = 61;
/// The allocations of those records that only change their pool number.
pub const BATCH_POOL_SITES: usize = 4;
/// The indirect draws and dispatches that read their arguments from the arena.
pub const ARGUMENT_SITES: usize = 5;
/// The pool's exhaustion paths: no free unit at all, no free run long enough.
pub const POOL_EXHAUSTED_SITES: usize = 2;
/// The pool's free alignments: the immediate free and the deferred record.
pub const POOL_FREE_SITES: usize = 2;
/// Entries of the engine's kind alignment table (kinds 0..=10).
pub const KIND_COUNT: usize = 11;
/// The CBV allocation sites: the six node sites and the context transient
/// allocation of the ped skinning constants.
pub const CBV_SITES: usize = 7;
/// D3D12's constant-buffer placement alignment.
pub const CBV_ALIGN: u32 = 0x100;
/// D3D12's alignment of a texture footprint in a buffer; the console's is 256.
pub const FOOTPRINT_ALIGN: u32 = 0x200;

/// `sub rsp, 28h; mov rax, r8`.
const CONSTANTS_ENTRY: [u8; 7] = [0x48, 0x83, 0xEC, 0x28, 0x4C, 0x89, 0xC0];

/// `add rdx, 0Fh; shr rdx, 4`: the instance constants pool's 16-byte unit
/// count of a request.
const POOL_UNITS: [u8; 8] = [0x48, 0x83, 0xC2, 0x0F, 0x48, 0xC1, 0xEA, 0x04];
/// The stub in its place: the unit count rounded up to whole 256-byte
/// blocks (`add rdx, 0FFh; shr rdx, 8; shl rdx, 4; ret`). Flags are
/// recomputed by the `test edx, edx` after the call.
const POOL_UNITS_STUB: [u8; 16] =
    [0x48, 0x81, 0xC2, 0xFF, 0x00, 0x00, 0x00, 0x48, 0xC1, 0xEA, 0x08, 0x48, 0xC1, 0xE2, 0x04, 0xC3];
/// `mov r8d, 10h`: the alignment of an immediate pool free.
const POOL_FREE_NOW: [u8; 6] = [0x41, 0xB8, 0x10, 0x00, 0x00, 0x00];
/// `mov qword [rsi+rax+18h], 10h`: the alignment of a deferred pool free
/// record.
const POOL_FREE_LATER: [u8; 9] = [0x48, 0xC7, 0x44, 0x06, 0x18, 0x10, 0x00, 0x00, 0x00];

/// `mov r14d, -1; jmp short`: the pool's wrap pass found no free unit in the
/// whole bitmap.
const POOL_FULL: [u8; 8] = [0x41, 0xBE, 0xFF, 0xFF, 0xFF, 0xFF, 0xEB, 0x14];
/// `mov r8d, -1; mov r14d, r15d`: the wrap pass ended without a free run of
/// the requested length.
const POOL_NO_RUN: [u8; 9] = [0x41, 0xB8, 0xFF, 0xFF, 0xFF, 0xFF, 0x45, 0x89, 0xFE];

/// `add rax, rcx; shl r14d, 2; lea rcx, [rsp+20h]`: where the engine starts to
/// copy a texture table a frame has used.
const RENEW: [u8; 12] = [0x48, 0x01, 0xC8, 0x41, 0xC1, 0xE6, 0x02, 0x48, 0x8D, 0x4C, 0x24, 0x20];
/// From there back to the function's epilogue.
const RENEW_DONE: i32 = 0x4f66a30 - 0x4f66a3e;
/// The first instructions of an engine function, which makes the table again
/// from the instance's textures.
const REBUILD: [u8; 16] =
    [0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x68];

/// `lea rdx, [rip+disp32]`: the allocator's read of the kind table.
const LEA_RDX: [u8; 3] = [0x48, 0x8D, 0x15];

const BAD_ROW: Refusal = Refusal::new("descriptors-site-row");
const PATCH_FAILED: Refusal = Refusal::new("descriptors-patch-failed");

const GLOBALS: [&str; 11] = [
    "r1_base", "r12_size", "r3_cpu", "r3_gpu", "r4_base", "r5_base", "device", "iid", "record", "resource",
    "resource_va",
];

/// The frame pools' tables in `.data` ([`Tables`]).
const FRAME_POOLS: [&str; 5] = ["starts", "sizes", "cursors", "offsets", "current"];

/// The context side of a page-constant wrapper.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Side {
    A,
    B,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Form {
    Entry,
    /// Index into [`GLOBALS`] and the absolute target.
    Global(usize, usize),
    /// The device slot byte offset.
    SlotCall(usize),
    /// The absolute target of `descriptor_write`.
    EngineCall(usize),
    Args(WriteArgs),
    /// `mov r8d, old` -> `mov r8d, new`.
    CbvAlign([u8; 6]),
    /// The same instruction before the node of an engine function that holds the
    /// rows of a texture written by the CPU, a footprint's place.
    FootprintAlign([u8; 6]),
    /// A span of the allocator's kind alignment table (`.rdata`, one u64 per
    /// kind): its absolute address, the kind of its first entry and the first
    /// kind the arena heaps serve. Kinds from there on become
    /// `lcm(old, 0x100)`.
    KindTable(usize, usize, usize),
    /// The absolute target of the allocator's `lea rdx` of the kind table.
    KindReader(usize),
    /// The instance constants pool's unit count, replaced by
    /// [`POOL_UNITS_STUB`].
    PoolUnits,
    /// A pool free alignment immediate rewritten 0x10 -> 0x100 (same
    /// length; the bytes after the rewrite and their length).
    PoolFree([u8; 9], usize),
    /// A pool exhaustion path, replaced by a call stub into the named
    /// refusal [`pool::exhausted`].
    PoolExhausted,
    /// Patches nothing: the layout's call of the constants pool's set-up, its
    /// absolute target.
    ConstantsSetUp(usize),
    /// The copy of a used texture table, replaced by a call of the function at
    /// this RVA and the function's own epilogue ([`renew`]).
    TextureRenew(usize),
    /// Patches nothing: that function's entry.
    TextureRebuild,
    /// Patches nothing: a load of the pool's limit (`false`, u32 units) or bitmap
    /// pointer (`true`) in an engine function, and its absolute target.
    PoolGlobal(bool, usize),
    /// Patches nothing: a `lea` of one of the frame pools' tables, its index
    /// in [`FRAME_POOLS`] and its absolute address.
    FramePools(usize, usize),
    /// The call of the pools' layout, replaced by [`frame_pools::layout`]: its
    /// absolute target and what of the pools moves.
    FramePoolsCall(usize, Parts),
    /// Patches nothing: the layout's compare with the R4 size, its absolute
    /// address.
    FramePoolsR4(usize),
    /// An allocation for a batch the card culls: pool 1 becomes pool 5.
    BatchPool,
    /// The allocation of a batch's records, whichever culls it: replaced by
    /// [`frame_pools::RECORDS_STUB`].
    BatchRecords,
    /// The one read of such a record by the CPU, replaced by
    /// [`frame_pools::COUNT_STUB`].
    BatchInstances,
    /// A step from a CPU address of the arena to its byte of the buffer,
    /// replaced by [`convert::stub`], and the absolute global it reads (must be
    /// `r3_cpu`).
    ArenaOffset(Site, usize),
    /// The page-constant wrapper's entry, replaced by the native constants CBV of
    /// its side.
    ConstantsEntry(Side),
    /// The absolute global the wrapper loads as the CBV base (must be
    /// `r3_cpu`).
    ConstantsBase(Side, usize),
    /// The absolute target of the wrapper's record writer call.
    ConstantsCall(Side, usize),
}

pub(super) struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub form: Form,
}

impl Row<'_> {
    /// Whether installing the row writes code.
    pub(super) fn patches(&self) -> bool {
        matches!(
            self.form,
            Form::Entry
                | Form::CbvAlign(_)
                | Form::FootprintAlign(_)
                | Form::KindTable(..)
                | Form::ConstantsEntry(_)
                | Form::PoolUnits
                | Form::PoolFree(..)
                | Form::PoolExhausted
                | Form::TextureRenew(_)
                | Form::FramePoolsCall(..)
                | Form::BatchPool
                | Form::BatchRecords
                | Form::BatchInstances
                | Form::ArenaOffset(..)
        )
    }
}

fn text<'a>(entry: &'a SiteEntry, key: &str) -> Option<&'a str> {
    entry.fields.get(key).and_then(|field| field.as_str())
}

fn int(entry: &SiteEntry, key: &str) -> Result<u32, Refusal> {
    entry
        .fields
        .get(key)
        .and_then(|field| field.as_int())
        .and_then(|value| u32::try_from(value).ok())
        .ok_or(BAD_ROW)
}

fn side(entry: &SiteEntry) -> Result<Side, Refusal> {
    match text(entry, "side") {
        Some("a") => Ok(Side::A),
        Some("b") => Ok(Side::B),
        _ => Err(BAD_ROW),
    }
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// `rva + len + disp32` of a 7-byte `REX.W op modrm(rip) disp32` store, load
/// or `lea`.
fn rip_target(image_base: usize, rva: usize, bytes: &[u8]) -> Option<usize> {
    let shape = bytes.len() == 7
        && matches!(bytes[0], 0x48 | 0x4C)
        && matches!(bytes[1], 0x89 | 0x8B | 0x8D)
        && bytes[2] & 0xC7 == 0x05;
    // The displacement is read only from a row of the full length (a
    // shorter row is a refused row, not a slice out of range).
    shape.then(|| (image_base + rva + 7).wrapping_add_signed(le32(&bytes[3..]) as i32 as isize))
}

/// The six immediates: `mov r8d, imm32; mov r9b, imm8;` then
/// `mov byte [rsp+0x38|0x30|0x28], imm8` and `mov dword [rsp+0x20], imm32`.
fn write_args(bytes: &[u8]) -> Option<WriteArgs> {
    let shape = bytes.len() == 32
        && bytes[..2] == [0x41, 0xB8]
        && bytes[6..8] == [0x41, 0xB1]
        && bytes[9..13] == [0xC6, 0x44, 0x24, 0x38]
        && bytes[14..18] == [0xC6, 0x44, 0x24, 0x30]
        && bytes[19..23] == [0xC6, 0x44, 0x24, 0x28]
        && bytes[24..28] == [0xC7, 0x44, 0x24, 0x20];
    shape.then(|| WriteArgs {
        element: le32(&bytes[2..6]),
        a3: u32::from(bytes[8]),
        s3: u32::from(bytes[13]),
        format: u32::from(bytes[18]),
        s1: u32::from(bytes[23]),
        usage: le32(&bytes[28..32]),
    })
}

/// A kind table span (first entry is kind `base`) with every kind from
/// `first` on aligned to [`CBV_ALIGN`]: `lcm(old, 0x100)`, so the title's
/// own alignment still divides the new one. `None` for an entry that is zero
/// or not a u64 the allocator could use.
pub(super) fn kind_table(bytes: &[u8], base: usize, first: usize) -> Option<Vec<u8>> {
    let mut out = bytes.to_vec();
    for (index, entry) in out.chunks_exact_mut(8).enumerate() {
        let kind = base + index;
        let old = u64::from_le_bytes(entry.try_into().ok()?);
        if old == 0 || old > u64::from(u32::MAX) {
            return None;
        }
        if kind >= first {
            let new = old / gcd(old, u64::from(CBV_ALIGN)) * u64::from(CBV_ALIGN);
            entry.copy_from_slice(&new.to_le_bytes());
        }
    }
    Some(out)
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Whether installing the row writes title data (not code).
pub(super) fn writes_data(row: &Row<'_>) -> bool {
    matches!(row.form, Form::KindTable(..))
}

/// Decodes one row of the two seams.
pub(super) fn decode(entry: &SiteEntry, image_base: usize) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let form = match (entry.seam.as_str(), text(entry, "form")) {
        (regions::SEAM, Some("regions-entry")) if bytes.len() >= 5 => Form::Entry,
        (regions::SEAM, Some("global")) => {
            let index = GLOBALS.iter().position(|name| Some(*name) == text(entry, "global")).ok_or(BAD_ROW)?;
            Form::Global(index, rip_target(image_base, rva, bytes).ok_or(BAD_ROW)?)
        }
        (regions::SEAM, Some("slot-call")) if bytes.len() == 7 && bytes[..3] == [0x41, 0xFF, 0x92] => {
            Form::SlotCall(le32(&bytes[3..]) as usize)
        }
        (regions::SEAM, Some("engine-call")) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            if text(entry, "call") != Some("descriptor_write") {
                return Err(BAD_ROW);
            }
            let rel = le32(&bytes[1..]) as i32;
            Form::EngineCall((image_base + rva + 5).wrapping_add_signed(rel as isize))
        }
        (regions::SEAM, Some("descriptor-args")) => Form::Args(write_args(bytes).ok_or(BAD_ROW)?),
        (SEAM_NODES, Some("cbv-align")) => Form::CbvAlign(align_row(entry, bytes, CBV_ALIGN)?),
        (SEAM_NODES, Some("footprint-align")) => Form::FootprintAlign(align_row(entry, bytes, FOOTPRINT_ALIGN)?),
        (SEAM_NODES, Some("kind-align-table")) if bytes.len() % 8 == 0 => {
            let (base, first) = (int(entry, "base_kind")? as usize, int(entry, "first_kind")? as usize);
            let fits = base + bytes.len() / 8 <= KIND_COUNT;
            if !fits || first == 0 || first >= KIND_COUNT || int(entry, "align")? != CBV_ALIGN {
                return Err(BAD_ROW);
            }
            kind_table(bytes, base, first).ok_or(BAD_ROW)?;
            Form::KindTable(image_base + rva, base, first)
        }
        (SEAM_NODES, Some("pool-units")) if bytes == POOL_UNITS => Form::PoolUnits,
        (SEAM_NODES, Some("pool-free-align")) if bytes == POOL_FREE_NOW || bytes == POOL_FREE_LATER => {
            if int(entry, "old")? != 0x10 || int(entry, "new")? != CBV_ALIGN {
                return Err(BAD_ROW);
            }
            // The imm32 is the instruction's last four bytes in both shapes.
            let mut new = [0u8; 9];
            new[..bytes.len()].copy_from_slice(bytes);
            new[bytes.len() - 4..bytes.len()].copy_from_slice(&CBV_ALIGN.to_le_bytes());
            Form::PoolFree(new, bytes.len())
        }
        (SEAM_NODES, Some("kind-align-reader")) if bytes.len() == 7 && bytes[..3] == LEA_RDX => {
            Form::KindReader(rip_target(image_base, rva, bytes).ok_or(BAD_ROW)?)
        }
        (SEAM_NODES, Some("pool-exhausted")) if bytes == POOL_FULL || bytes == POOL_NO_RUN => Form::PoolExhausted,
        (SEAM_NODES, Some("constants-set-up")) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::ConstantsSetUp(disp_target(image_base, rva, bytes))
        }
        (SEAM_NODES, Some("texture-renew")) if bytes == RENEW => Form::TextureRenew(int(entry, "rebuild")? as usize),
        (SEAM_NODES, Some("texture-rebuild")) if bytes == REBUILD => Form::TextureRebuild,
        (SEAM_NODES, Some("batch-pool")) if bytes == frame_pools::POOL_1 => Form::BatchPool,
        (SEAM_NODES, Some("batch-records")) if bytes == frame_pools::POOL_1 => Form::BatchRecords,
        (SEAM_NODES, Some("batch-instances")) if bytes == frame_pools::COUNT_READ => Form::BatchInstances,
        (SEAM_NODES, Some("pool-global")) => {
            let bitmap = match text(entry, "global") {
                Some("limit") => false,
                Some("bitmap") => true,
                _ => return Err(BAD_ROW),
            };
            Form::PoolGlobal(bitmap, load_target(image_base, rva, bytes).ok_or(BAD_ROW)?)
        }
        (SEAM_NODES, Some("frame-pools")) if bytes.get(1) == Some(&0x8D) => {
            let index = FRAME_POOLS.iter().position(|name| Some(*name) == text(entry, "table")).ok_or(BAD_ROW)?;
            Form::FramePools(index, rip_target(image_base, rva, bytes).ok_or(BAD_ROW)?)
        }
        (SEAM_NODES, Some("frame-pools-call")) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            let target = (image_base + rva + 5).wrapping_add_signed(le32(&bytes[1..]) as i32 as isize);
            Form::FramePoolsCall(target, parts(entry)?)
        }
        (SEAM_NODES, Some("frame-pools-r4")) if bytes.len() == 7 && bytes[..3] == [0x48, 0x3B, 0x0D] => {
            Form::FramePoolsR4(disp_target(image_base, rva, bytes))
        }
        (SEAM_NODES, Some("arena-offset")) => {
            let (site, opcode): (Site, &[u8]) = match text(entry, "site") {
                Some("function") => (Site::Function, &convert::FUNCTION),
                Some("arguments") => (Site::Arguments, &convert::ARGUMENTS),
                _ => return Err(BAD_ROW),
            };
            if bytes.len() != opcode.len() + 4 || !bytes.starts_with(opcode) {
                return Err(BAD_ROW);
            }
            Form::ArenaOffset(site, disp_target(image_base, rva, bytes))
        }
        (SEAM_NODES, Some("constants-entry")) if bytes == CONSTANTS_ENTRY => Form::ConstantsEntry(side(entry)?),
        (SEAM_NODES, Some("constants-base")) if bytes.len() == 7 && bytes[..3] == [0x4C, 0x8B, 0x05] => {
            Form::ConstantsBase(side(entry)?, rip_target(image_base, rva, bytes).ok_or(BAD_ROW)?)
        }
        (SEAM_NODES, Some("constants-call")) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            let rel = le32(&bytes[1..]) as i32;
            Form::ConstantsCall(side(entry)?, (image_base + rva + 5).wrapping_add_signed(rel as isize))
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, form })
}

/// What the row of the layout's call moves.
fn parts(entry: &SiteEntry) -> Result<Parts, Refusal> {
    Parts::new(int(entry, "lists_kib")?, int(entry, "constants_kib")?, int(entry, "scale")?)
        .and_then(|parts| {
            parts.with_batches(int(entry, "pool5_kib").ok()?, int(entry, "batches_kib").ok()?, int(entry, "spare_kib").ok()?)
        })
        .ok_or(BAD_ROW)
}

/// The code over [`RENEW`] at `rva`: `mov rcx, rbx; call rebuild; jmp epilogue`
/// and no-ops. rbx is the instance there and the function's frame is open, so
/// the call has its shadow space. `None` past a 32-bit displacement.
pub(super) fn renew(rva: usize, rebuild: usize) -> Option<[u8; RENEW.len()]> {
    let mut code = [0x90; RENEW.len()];
    code[..4].copy_from_slice(&[0x48, 0x89, 0xD9, 0xE8]);
    code[4..8].copy_from_slice(&i32::try_from(rebuild as i64 - (rva as i64 + 8)).ok()?.to_le_bytes());
    code[8..10].copy_from_slice(&[0xEB, (RENEW_DONE - 10) as u8]);
    Some(code)
}

/// The absolute target of a row that ends with its `rip` displacement.
fn disp_target(image_base: usize, rva: usize, bytes: &[u8]) -> usize {
    let disp = le32(&bytes[bytes.len() - 4..]) as i32 as isize;
    (image_base + rva + bytes.len()).wrapping_add_signed(disp)
}

/// `rva + 7 + disp32` of a 7-byte `REX op=8B modrm(rip) disp32` load into a
/// 32- or 64-bit register (`44 8B` / `4C 8B`).
fn load_target(image_base: usize, rva: usize, bytes: &[u8]) -> Option<usize> {
    let shape = bytes.len() == 7 && matches!(bytes[0], 0x44 | 0x4C) && bytes[1] == 0x8B && bytes[2] & 0xC7 == 0x05;
    shape.then(|| (image_base + rva + 7).wrapping_add_signed(le32(&bytes[3..]) as i32 as isize))
}

/// `mov r8d, new` for a row that holds `mov r8d, old`.
fn align_row(entry: &SiteEntry, bytes: &[u8], wanted: u32) -> Result<[u8; 6], Refusal> {
    let (old, new) = (int(entry, "old")?, int(entry, "new")?);
    if bytes.len() != 6 || bytes[..2] != [0x41, 0xB8] || le32(&bytes[2..]) != old || new != wanted {
        return Err(BAD_ROW);
    }
    let mut patched = [0x41, 0xB8, 0, 0, 0, 0];
    patched[2..].copy_from_slice(&new.to_le_bytes());
    Ok(patched)
}

/// The facts the rows name when the table has exactly the contract's rows.
pub(super) fn facts(rows: &[Row<'_>]) -> Result<Facts, Refusal> {
    let mut globals = [None; GLOBALS.len()];
    let (mut entry, mut slot, mut call, mut args, mut cbv, mut footprint) = (0, None, None, None, 0, 0);
    // Per side (a, b): the entry count, the base global, the record writer.
    let (mut constants_entry, mut constants_base, mut constants_call) = ([0; 2], [None; 2], [None; 2]);
    let (mut reader, mut spans) = (None, Vec::with_capacity(2));
    let (mut pool_units, mut pool_free, mut pool_exhausted) = (0, 0, 0);
    let (mut set_up, mut renews, mut rebuilds) = (Vec::new(), Vec::new(), Vec::new());
    let (mut batch_pool, mut batch_records, mut batch_instances) = (0, 0, 0);
    let (mut pool_limit, mut pool_bitmap) = (None, None);
    let mut tables = [None; FRAME_POOLS.len()];
    let (mut layout, mut r4_size, mut offset_sites) = (None, None, [0; 2]);
    let mut offset_base = Vec::with_capacity(1 + ARGUMENT_SITES);
    for row in rows {
        match row.form {
            Form::Entry => entry += 1,
            Form::Global(index, at) => {
                if globals[index].replace(at).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::SlotCall(offset) => {
                if slot.replace(offset).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::EngineCall(at) => {
                if call.replace(at).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::Args(value) => {
                if args.replace(value).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::CbvAlign(_) => cbv += 1,
            Form::FootprintAlign(_) => footprint += 1,
            Form::ConstantsEntry(side) => constants_entry[side as usize] += 1,
            Form::KindTable(at, base, first) => spans.push((at, base, row.bytes.len() / 8, first)),
            Form::PoolUnits => pool_units += 1,
            Form::PoolFree(..) => pool_free += 1,
            Form::PoolExhausted => pool_exhausted += 1,
            Form::ConstantsSetUp(at) => set_up.push(at),
            Form::TextureRenew(rebuild) => renews.push(rebuild),
            Form::TextureRebuild => rebuilds.push(row.rva),
            Form::BatchPool => batch_pool += 1,
            Form::BatchRecords => batch_records += 1,
            Form::BatchInstances => batch_instances += 1,
            Form::PoolGlobal(bitmap, at) => {
                let slot = if bitmap { &mut pool_bitmap } else { &mut pool_limit };
                if slot.replace(at).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::FramePools(index, at) => {
                if tables[index].replace(at).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::FramePoolsCall(target, parts) => {
                if layout.replace((target, parts)).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::FramePoolsR4(at) => {
                if r4_size.replace(at).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::ArenaOffset(site, base) => {
                offset_sites[site as usize] += 1;
                offset_base.push(base);
            }
            Form::KindReader(at) => {
                if reader.replace(at).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::ConstantsBase(side, at) => {
                if constants_base[side as usize].replace(at).is_some() {
                    return Err(BAD_ROW);
                }
            }
            Form::ConstantsCall(side, at) => {
                if constants_call[side as usize].replace(at).is_some() {
                    return Err(BAD_ROW);
                }
            }
        }
    }
    let globals: Option<Vec<usize>> = globals.into_iter().collect();
    let (Some(g), Some(slot), Some(write), Some(args)) = (globals, slot, call, args) else {
        return Err(BAD_ROW);
    };
    let ([Some(base_a), Some(base_b)], [Some(record), Some(record_b)]) = (constants_base, constants_call) else {
        return Err(BAD_ROW);
    };
    // The bitmap pointer is the first field of the bitmap record whose bit count
    // is the limit (`+0xC` bits).
    let (Some(pool_limit), Some(pool_bitmap)) = (pool_limit, pool_bitmap) else {
        return Err(BAD_ROW);
    };
    if pool_limit != pool_bitmap + 0xC {
        return Err(BAD_ROW);
    }
    // Six pools of three buffer starts (u64), then their six sizes (u32): the
    // sizes begin where the starts end, and the cursors where the six current
    // starts (u64) end.
    let ([Some(starts), Some(sizes), Some(cursors), Some(offsets), Some(current)], Some((layout, parts)), Some(r4_size)) =
        (tables, layout, r4_size)
    else {
        return Err(BAD_ROW);
    };
    if sizes != starts + arena_census::POOLS * arena_census::TURNS * 8 || cursors != current + arena_census::POOLS * 8 {
        return Err(BAD_ROW);
    }
    // Every step subtracts R3's CPU address, and none is left to the title.
    if offset_sites != [1, ARGUMENT_SITES] || offset_base.iter().any(|&at| at != g[2]) {
        return Err(BAD_ROW);
    }
    // Both wrappers' CBV base is the R3 CPU base (the console's unified VA):
    // the defect the constants entries correct.
    // The table spans are the one table the allocator reads: contiguous
    // from its `lea` target, every kind 0..KIND_COUNT once, one first kind.
    spans.sort_unstable_by_key(|span| span.1);
    let mut next = 0;
    let table_ok = reader.is_some_and(|table| {
        spans.iter().all(|&(at, base, entries, first)| {
            let ok = base == next && at == table + 8 * base && first == spans[0].3;
            next = base + entries;
            ok
        })
    }) && next == KIND_COUNT;
    // The pool's request and both frees change together: a block is freed
    // with the unit count it was allocated with.
    // Both exhaustion paths stop by name: none is left to the title.
    let &[set_up] = &set_up[..] else {
        return Err(BAD_ROW);
    };
    // The one copy of a table calls the one function that makes it again.
    let texture_ok = renews.len() == 1 && renews == rebuilds;
    let pool_ok =
        pool_units == 1 && pool_free == POOL_FREE_SITES && pool_exhausted == POOL_EXHAUSTED_SITES && texture_ok;
    // The records move together with their one read.
    let batches_ok = (batch_pool, batch_records, batch_instances) == (BATCH_POOL_SITES, 1, 1);
    let constants_ok = base_a == g[2] && base_b == g[2] && constants_entry == [1, 1] && record != record_b;
    if !constants_ok || !table_ok || !pool_ok || !batches_ok {
        return Err(BAD_ROW);
    }
    let slot_ok = slot == enginehook_d3d12::console::device::slot::PLACED_RESOURCE_X;
    if rows.len() != ROW_COUNT || entry != 1 || cbv != CBV_SITES || footprint != 1 || !slot_ok {
        return Err(BAD_ROW);
    }
    Ok(Facts {
        r1_base: g[0],
        r12_size: g[1],
        r3_cpu: g[2],
        r3_gpu: g[3],
        r4_base: g[4],
        r5_base: g[5],
        device: g[6],
        iid: g[7],
        record: g[8],
        resource: g[9],
        resource_va: g[10],
        slot,
        descriptor_write: write,
        args,
        constants_record: record,
        constants_record_b: record_b,
        pool_limit,
        pool_bitmap,
        frame_pools: Tables { starts, sizes, cursors, offsets, current, r4_size, layout, constants_set_up: set_up, parts },
    })
}

/// Patches one verified row; `None` for a row that patches nothing.
///
/// # Safety
/// `image_base + row.rva` holds `row.bytes` and no thread executes them.
pub(super) unsafe fn apply(image_base: usize, row: &Row<'_>) -> Result<Option<Vec<u8>>, Refusal> {
    let at = image_base + row.rva;
    let failed = |_: DetourError| PATCH_FAILED;
    // SAFETY: by this function's contract.
    unsafe {
        match row.form {
            Form::Entry => replace(at, row.bytes, regions_create as *const () as usize).map_err(failed)?,
            Form::CbvAlign(new) | Form::FootprintAlign(new) => patch(at, row.bytes, &new).map_err(failed)?,
            Form::PoolFree(new, len) => patch(at, row.bytes, &new[..len]).map_err(failed)?,
            // A measuring build counts every request on its way
            // (`pool_census`); the product build only rounds.
            Form::PoolUnits if enginehook_telemetry::enabled() => {
                jump_stub(at, row.bytes, &pool_census::stub(at + row.bytes.len(), &POOL_UNITS_STUB[..15]))
                    .map_err(failed)?;
                pool_census::start();
            }
            Form::PoolUnits => call_stub(at, row.bytes, &POOL_UNITS_STUB).map_err(failed)?,
            Form::KindTable(_, base, first) => {
                let new = kind_table(row.bytes, base, first).ok_or(BAD_ROW)?;
                patch_data(at, row.bytes, &new).map_err(failed)?;
            }
            Form::ConstantsEntry(Side::A) => replace(at, row.bytes, constants_cbv as *const () as usize).map_err(failed)?,
            Form::ConstantsEntry(Side::B) => {
                replace(at, row.bytes, constants_cbv_b as *const () as usize).map_err(failed)?
            }
            Form::PoolExhausted => call_stub(at, row.bytes, &pool::exhausted_stub()).map_err(failed)?,
            Form::TextureRenew(rebuild) => {
                patch(at, row.bytes, &renew(row.rva, rebuild).ok_or(BAD_ROW)?).map_err(failed)?;
            }
            Form::FramePoolsCall(..) => {
                let old = row.bytes.try_into().map_err(|_| BAD_ROW)?;
                call_site(at, old, frame_pools::layout as *const () as usize).map_err(failed)?;
            }
            Form::BatchPool => patch(at, row.bytes, &frame_pools::POOL_5).map_err(failed)?,
            Form::BatchRecords => call_stub(at, row.bytes, &frame_pools::RECORDS_STUB).map_err(failed)?,
            Form::BatchInstances => call_stub(at, row.bytes, &frame_pools::COUNT_STUB).map_err(failed)?,
            Form::ArenaOffset(site, base) => convert::install(site, at, row.bytes, base).map_err(failed)?,
            Form::Global(..)
            | Form::SlotCall(_)
            | Form::EngineCall(_)
            | Form::Args(_)
            | Form::ConstantsBase(..)
            | Form::ConstantsCall(..)
            | Form::KindReader(_)
            | Form::PoolGlobal(..)
            | Form::FramePools(..)
            | Form::FramePoolsR4(_)
            | Form::ConstantsSetUp(_)
            | Form::TextureRebuild => return Ok(None),
        }
        Ok(Some(std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec()))
    }
}
