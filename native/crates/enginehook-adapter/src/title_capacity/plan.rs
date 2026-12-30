//! Decode of the title-capacity rows into one plan. Pure: reads no code and
//! writes nothing; the installer executes the plan.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::sitetable::SiteEntry;

use super::{BAD_ROW, SEAM_ARENA, SEAM_DESCRIPTORS, SEAM_JOBS, SEAM_LIST, SEAM_RECORDS};

/// The 17-bit record index of the pool's free list: all bits set ends it.
const INDEX_END: u32 = 0x1_FFFF;
/// R4 grows in the regions' 64 KiB granules.
const GRANULE: u64 = 0x1_0000;
/// The layout rounds the carved pool's end up to 128 bytes.
const CARVE_ROUND: u64 = 127;

/// `mov eax, [rax+off]` with the config offset as its third byte.
const COUNT_READ: [u8; 2] = [0x8B, 0x40];
/// `shl eax, 4; lea ebx, [rax+rax*2]`: records x 48.
const COUNT_SCALE: [u8; 6] = [0xC1, 0xE0, 0x04, 0x8D, 0x1C, 0x40];
/// `and r15, 0FFFFFFFFFFFF0000h`.
pub(super) const R4_SITE: [u8; 7] = [0x49, 0x81, 0xE7, 0x00, 0x00, 0xFF, 0xFF];
/// `mov [rsi], eax; mov rax, rdi`.
pub(super) const FULL_SITE: [u8; 5] = [0x89, 0x06, 0x48, 0x89, 0xF8];
/// `mov [rcx], r8; pop rbx; pop rdi; pop rsi; ret`: the end of the
/// descriptor-slot allocator.
pub(super) const SLOT_ALLOC_SITE: [u8; 7] = [0x4C, 0x89, 0x01, 0x5B, 0x5F, 0x5E, 0xC3];
/// `mov rax, rcx; sub rax, [rip+disp32]`: the start of the slot release.
const SLOT_FREE: [u8; 6] = [0x48, 0x89, 0xC8, 0x48, 0x2B, 0x05];
/// `mov dword [rip+disp32], imm32`.
const STORE_IMM: [u8; 2] = [0xC7, 0x05];
/// `lock xadd [rip+disp32], rax`.
const XADD: [u8; 5] = [0xF0, 0x48, 0x0F, 0xC1, 0x05];

/// `call rel32`: the pool maker's lookup of its configured count.
const CALL: u8 = 0xE8;
/// The most job batch contexts: the pool's size stays below its 17-bit index
/// and the bytes a boot allocation may take.
const MAX_CONTEXTS: u32 = 64;

/// The most the persistent descriptor count is scaled by (as a shift): the
/// title packs a descriptor index into 24 bits at most, and the configured
/// count needs 19.
const MAX_SHIFT: u64 = 3;

/// The arena blocks the title takes when its configuration names none: fewer
/// would be a size it was never made for.
const LEAST_BLOCKS: u32 = 32;
/// `mov [rip+disp32], rax`: the pool init's store of the block records.
const STORE_RAX: [u8; 3] = [0x48, 0x89, 0x05];

/// What one row does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// The layout's read of the configured record count (config offset).
    RecordCount(u8),
    /// The regions wrapper's R4 mask: R4 grows by the plan's bytes.
    R4Room,
    /// The allocator's hand-back: a null record stops by name.
    PoolFull,
    /// The list descriptor's capacity store.
    ListCapacity,
    /// The append's locked cursor add; its rip target.
    ListAppend(usize),
    /// A rip-relative reference into the moved block: displacement offset
    /// in the instruction and its target (RVA).
    ListRef { disp_at: usize, target: usize },
    /// The second half of the persistent descriptor count (`add r32,
    /// [rip+disp32]`): the register it lands in and the count's address.
    DescriptorCount { register: Count, target: usize },
    /// The descriptor-slot allocator's hand-back: a null slot stops by name.
    SlotAlloc,
    /// The slot release's start; the address of the slots' base (RVA).
    SlotFree(usize),
    /// A read of the configured node arena block count (`mov eax|ecx,
    /// [rip+disp32]`): the `mov r32, imm32` opcode of its register and the
    /// count's address (RVA).
    ArenaBlocks { load: u8, target: usize },
    /// Patches nothing: the address of the block records' pointer (RVA).
    ArenaRecords(usize),
    /// Patches nothing: the title's check of a block's fence token (RVA).
    ArenaToken(usize),
    /// The job batch context pool's count: the lookup becomes this constant.
    JobContexts(u32),
}

/// The register a persistent-count read adds into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    /// The regions wrapper: the bytes of the region.
    Esi,
    /// The device create: the free list's length.
    Ecx,
}

/// One decoded row.
#[derive(Debug, Clone)]
pub struct Row<'a> {
    pub name: &'a str,
    pub rva: usize,
    pub bytes: &'a [u8],
    pub form: Form,
}

/// The record pool's new size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Records {
    pub title_records: u32,
    pub records: u32,
    pub record_bytes: u32,
    /// Bytes R4 grows by.
    pub r4_grow: u64,
}

/// The instance list's new home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct List {
    pub title_entries: u32,
    pub entries: u32,
    pub entry_bytes: u32,
    /// RVAs of the moved block's start, the array inside it and the cursor
    /// that follows the title's array (not moved).
    pub block: usize,
    pub array: usize,
    pub cursor: usize,
}

impl List {
    /// The host block: the same layout up to the array, then `entries`.
    pub fn block_bytes(&self) -> usize {
        self.array - self.block + self.entries as usize * self.entry_bytes as usize
    }

    /// The array's end inside a host block at `host`.
    pub fn host_end(&self, host: usize) -> usize {
        host + self.block_bytes()
    }
}

/// The node arena's blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arena {
    pub title_blocks: u32,
    /// The count every reader gets instead, where the title's does not fit
    /// the view heap; `None` leaves the title's code as it is.
    pub blocks: Option<u32>,
    /// RVAs: the configured count, the block records' pointer, the token check.
    pub count: usize,
    pub records: usize,
    pub token: usize,
}

/// The arena blocks of `block_slots` that fit after `before` slots in a heap
/// whose last slot of `limit` is the null view: `Some(None)` when the title's
/// own count fits, `None` when fewer than [`LEAST_BLOCKS`] do.
pub fn fitted_blocks(title_blocks: u32, block_slots: u32, before: u64, limit: u32) -> Option<Option<u32>> {
    if limit == u32::MAX {
        return Some(None);
    }
    let room = u64::from(limit - 1).checked_sub(before)?.checked_div(u64::from(block_slots))?;
    if room >= u64::from(title_blocks) {
        return Some(None);
    }
    u32::try_from(room).ok().filter(|blocks| *blocks >= LEAST_BLOCKS).map(Some)
}

/// Every fact the installer needs.
#[derive(Debug, Clone)]
pub struct Plan<'a> {
    pub records: Records,
    pub list: List,
    /// The persistent descriptor count is shifted left by this: the rows'
    /// shift, or 0 where the view heap has no room for more.
    pub descriptor_shift: u8,
    /// RVAs of the two halves of that count.
    pub descriptor_counts: [usize; 2],
    pub arena: Arena,
    pub rows: Vec<Row<'a>>,
}

fn int(entry: &SiteEntry, key: &str) -> Result<u64, Refusal> {
    entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| u64::try_from(v).ok()).ok_or(BAD_ROW)
}

fn u32_field(entry: &SiteEntry, key: &str) -> Result<u32, Refusal> {
    u32::try_from(int(entry, key)?).map_err(|_| BAD_ROW)
}

fn le32(bytes: &[u8]) -> i32 {
    i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// `rva + len + disp32` of a rip-relative operand at `disp_at`.
pub fn rip_target(rva: usize, bytes: &[u8], disp_at: usize) -> Option<usize> {
    let disp = bytes.get(disp_at..disp_at + 4).map(le32)?;
    (rva + bytes.len()).checked_add_signed(disp as isize)
}

/// The displacement offset of the reference shapes the rows carry: a REX
/// `lea`/`mov` load (`48|4C|44 8D|8B modrm(rip)`) or `mov dword [rip], imm32`.
fn ref_disp_at(bytes: &[u8]) -> Option<usize> {
    match bytes {
        [0x48 | 0x4C | 0x44, 0x8D | 0x8B, modrm, ..] if bytes.len() == 7 && modrm & 0xC7 == 0x05 => Some(3),
        [0xC7, 0x05, ..] if bytes.len() == 10 => Some(2),
        _ => None,
    }
}

fn form_of(entry: &SiteEntry, rva: usize) -> Result<Form, Refusal> {
    let bytes = entry.bytes.as_slice();
    let form = entry.fields.get("form").and_then(|f| f.as_str());
    match (entry.seam.as_str(), form) {
        (SEAM_RECORDS, Some("record-count")) if bytes.len() == 9 && bytes[..2] == COUNT_READ && bytes[3..] == COUNT_SCALE => {
            Ok(Form::RecordCount(bytes[2]))
        }
        (SEAM_RECORDS, Some("r4-room")) if bytes == R4_SITE => Ok(Form::R4Room),
        (SEAM_RECORDS, Some("pool-full")) if bytes == FULL_SITE => Ok(Form::PoolFull),
        (SEAM_LIST, Some("list-capacity")) if bytes.len() == 10 && bytes[..2] == STORE_IMM => Ok(Form::ListCapacity),
        (SEAM_LIST, Some("list-append")) if bytes.len() == 9 && bytes[..5] == XADD => {
            Ok(Form::ListAppend(rip_target(rva, bytes, 5).ok_or(BAD_ROW)?))
        }
        (SEAM_LIST, Some("list-ref")) => {
            let disp_at = ref_disp_at(bytes).ok_or(BAD_ROW)?;
            let target = rip_target(rva, bytes, disp_at).ok_or(BAD_ROW)?;
            if int(entry, "target")? != target as u64 {
                return Err(BAD_ROW);
            }
            Ok(Form::ListRef { disp_at, target })
        }
        (SEAM_DESCRIPTORS, Some("descriptor-count")) => {
            let register = match bytes {
                [0x03, 0x35, _, _, _, _] => Count::Esi,
                [0x03, 0x0D, _, _, _, _] => Count::Ecx,
                _ => return Err(BAD_ROW),
            };
            Ok(Form::DescriptorCount { register, target: rip_target(rva, bytes, 2).ok_or(BAD_ROW)? })
        }
        (SEAM_DESCRIPTORS, Some("slot-alloc")) if bytes == SLOT_ALLOC_SITE => Ok(Form::SlotAlloc),
        (SEAM_DESCRIPTORS, Some("slot-free")) if bytes.len() == 10 && bytes[..6] == SLOT_FREE => {
            Ok(Form::SlotFree(rip_target(rva, bytes, 6).ok_or(BAD_ROW)?))
        }
        (SEAM_ARENA, Some("arena-blocks")) => {
            let load = match bytes {
                [0x8B, 0x05, _, _, _, _] => 0xB8,
                [0x8B, 0x0D, _, _, _, _] => 0xB9,
                _ => return Err(BAD_ROW),
            };
            Ok(Form::ArenaBlocks { load, target: rip_target(rva, bytes, 2).ok_or(BAD_ROW)? })
        }
        (SEAM_ARENA, Some("arena-records")) if bytes.len() == 7 && bytes[..3] == STORE_RAX => {
            Ok(Form::ArenaRecords(rip_target(rva, bytes, 3).ok_or(BAD_ROW)?))
        }
        (SEAM_ARENA, Some("arena-token")) if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Ok(Form::ArenaToken(rip_target(rva, bytes, 1).ok_or(BAD_ROW)?))
        }
        (SEAM_JOBS, Some("job-contexts")) if bytes.len() == 5 && bytes[0] == CALL => {
            let contexts = u32_field(entry, "contexts")?;
            let lookup = rip_target(rva, bytes, 1).ok_or(BAD_ROW)?;
            let ok = int(entry, "lookup")? == lookup as u64
                && (u32_field(entry, "title_contexts")? + 1..=MAX_CONTEXTS).contains(&contexts);
            ok.then_some(Form::JobContexts(contexts)).ok_or(BAD_ROW)
        }
        _ => Err(BAD_ROW),
    }
}

/// One row: a whole window and a known form whose bytes match it.
pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let form = form_of(entry, rva)?;
    Ok(Row { name: &entry.name, rva, bytes: &entry.bytes, form })
}

/// The record pool's size from its count row and R4 row: larger than the
/// title's, inside the release list, the init's free-list bound and the
/// 17-bit index; R4 grows by whole granules that hold the larger carve.
fn records(count: &SiteEntry, room: &SiteEntry) -> Result<Records, Refusal> {
    let title_records = u32_field(count, "title_records")?;
    let records = u32_field(count, "records")?;
    let record_bytes = u32_field(count, "record_bytes")?;
    let release_places = int(count, "release_places")?;
    let init_max = int(count, "init_max_bytes")?;
    let r4_grow = int(room, "grow")?;
    let bytes = u64::from(records) * u64::from(record_bytes);
    let extra = u64::from(records.saturating_sub(title_records)) * u64::from(record_bytes);
    let ok = records > title_records
        && record_bytes != 0
        && u64::from(records) <= release_places
        && records < INDEX_END
        && bytes <= init_max
        && bytes <= i32::MAX as u64
        && r4_grow % GRANULE == 0
        && r4_grow >= extra + CARVE_ROUND
        && r4_grow <= i32::MAX as u64;
    ok.then_some(Records { title_records, records, record_bytes, r4_grow }).ok_or(BAD_ROW)
}

/// The list's layout from its capacity row: the cursor follows the title's
/// array; the capacity store holds the title's entry count.
fn list(capacity: &SiteEntry) -> Result<List, Refusal> {
    let field = |key| int(capacity, key).and_then(|v| usize::try_from(v).map_err(|_| BAD_ROW));
    let list = List {
        title_entries: u32_field(capacity, "title_entries")?,
        entries: u32_field(capacity, "entries")?,
        entry_bytes: u32_field(capacity, "entry_bytes")?,
        block: field("block")?,
        array: field("array")?,
        cursor: field("cursor")?,
    };
    let title_end = list.array + list.title_entries as usize * list.entry_bytes as usize;
    let imm = u32::from_le_bytes([capacity.bytes[6], capacity.bytes[7], capacity.bytes[8], capacity.bytes[9]]);
    let ok = list.entries > list.title_entries
        && list.entry_bytes != 0
        && list.block <= list.array
        && title_end == list.cursor
        && imm == list.title_entries
        && list.block_bytes() <= i32::MAX as usize;
    ok.then_some(list).ok_or(BAD_ROW)
}

/// The shift of the persistent descriptor count and the count's two halves:
/// one row per reader (the region's bytes and the free list), the same count
/// and the same shift, or the list would run past its region.
fn descriptor_count(rows: &[(&SiteEntry, Row<'_>)]) -> Result<(u8, [usize; 2]), Refusal> {
    let of = |wanted: Count| {
        let entry = one(rows, |form| matches!(form, Form::DescriptorCount { register, .. } if *register == wanted))?;
        let Form::DescriptorCount { target, .. } = decode(entry)?.form else { return Err(BAD_ROW) };
        Ok((int(entry, "shift")?, int(entry, "first_half")?, target))
    };
    let (region, list) = (of(Count::Esi)?, of(Count::Ecx)?);
    if region != list || !(1..=MAX_SHIFT).contains(&region.0) {
        return Err(BAD_ROW);
    }
    let first = usize::try_from(region.1).map_err(|_| BAD_ROW)?;
    Ok((region.0 as u8, [first, region.2]))
}

/// The node arena: its three readers name one count, and the row of the
/// regions wrapper (the one that carries the numbers) says what comes before
/// it in the view heap. The answer has the shift of the persistent slots:
/// `shift` where the title's own blocks still fit under `limit` after it, else
/// 0. They share the heap, and at 1,000,000 twice the persistent slots would
/// leave the arena 76 of its 216 blocks, the title's own count leaves it 156.
fn arena(rows: &[(&SiteEntry, Row<'_>)], shift: u8, limit: u32) -> Result<(Arena, u8), Refusal> {
    let counts: Vec<usize> = rows
        .iter()
        .filter_map(|(_, row)| match row.form {
            Form::ArenaBlocks { target, .. } => Some(target),
            _ => None,
        })
        .collect();
    let [count, second, third] = counts[..] else { return Err(BAD_ROW) };
    let mut sizes = rows.iter().filter(|(entry, _)| entry.fields.contains_key("title_blocks"));
    let (Some((sizes, _)), None) = (sizes.next(), sizes.next()) else { return Err(BAD_ROW) };
    let title_blocks = u32_field(sizes, "title_blocks")?;
    let (persistent, sets, block) = (int(sizes, "persistent_slots")?, int(sizes, "set_slots")?, u32_field(sizes, "block_slots")?);
    let fitted = |shift: u8| fitted_blocks(title_blocks, block, (persistent << shift) + sets, limit);
    let (blocks, shift) = match fitted(shift) {
        Some(None) => (None, shift),
        _ => (fitted(0).ok_or(BAD_ROW)?, 0),
    };
    let target = |pick: fn(&Form) -> Option<usize>| {
        let mut found = rows.iter().filter_map(|(_, row)| pick(&row.form));
        found.next().filter(|_| found.next().is_none()).ok_or(BAD_ROW)
    };
    let records = target(|form| if let Form::ArenaRecords(at) = form { Some(*at) } else { None })?;
    let token = target(|form| if let Form::ArenaToken(at) = form { Some(*at) } else { None })?;
    if second != count || third != count {
        return Err(BAD_ROW);
    }
    Ok((Arena { title_blocks, blocks, count, records, token }, shift))
}

fn one<'a>(rows: &[(&'a SiteEntry, Row<'a>)], pick: impl Fn(&Form) -> bool) -> Result<&'a SiteEntry, Refusal> {
    let mut found = rows.iter().filter(|(_, row)| pick(&row.form));
    match (found.next(), found.next()) {
        (Some((entry, _)), None) => Ok(entry),
        _ => Err(BAD_ROW),
    }
}

/// The plan of the whole table: one count, R4, full, capacity and append
/// row, both persistent descriptor counts, the slot allocator's and release's
/// rows, the node arena's, the job context count, at least one reference, every reference inside the moved block and
/// the append's target the list's cursor. `limit` is the most views the heap
/// may have (`gpu_build::view_slots`).
pub fn plan<'a>(entries: &[&'a SiteEntry], limit: u32) -> Result<Plan<'a>, Refusal> {
    let rows: Vec<(&SiteEntry, Row<'_>)> =
        entries.iter().map(|entry| decode(entry).map(|row| (*entry, row))).collect::<Result<_, _>>()?;
    let count = one(&rows, |form| matches!(form, Form::RecordCount(_)))?;
    let room = one(&rows, |form| *form == Form::R4Room)?;
    one(&rows, |form| *form == Form::PoolFull)?;
    let capacity = one(&rows, |form| *form == Form::ListCapacity)?;
    one(&rows, |form| matches!(form, Form::ListAppend(_)))?;
    let records = records(count, room)?;
    let list = list(capacity)?;
    let (shift, descriptor_counts) = descriptor_count(&rows)?;
    // Both readers get one shift, so the list still ends with its region.
    let (arena, descriptor_shift) = arena(&rows, shift, limit)?;
    one(&rows, |form| *form == Form::SlotAlloc)?;
    one(&rows, |form| matches!(form, Form::SlotFree(_)))?;
    one(&rows, |form| matches!(form, Form::JobContexts(_)))?;
    let mut refs = 0usize;
    for (_, row) in &rows {
        match row.form {
            Form::ListAppend(target) if target != list.cursor => return Err(BAD_ROW),
            Form::ListRef { target, .. } => {
                if !(list.block..list.cursor).contains(&target) {
                    return Err(BAD_ROW);
                }
                refs += 1;
            }
            _ => {}
        }
    }
    if refs == 0 {
        return Err(BAD_ROW);
    }
    Ok(Plan { records, list, descriptor_shift, descriptor_counts, arena, rows: rows.into_iter().map(|(_, row)| row).collect() })
}

/// The displacement that aims a reference at `rva` (`len` bytes, original
/// `target`) at the same offset of a host block at `host`, from an image at
/// `image_base`; `None` past a 32-bit displacement.
pub fn aimed(image_base: usize, rva: usize, len: usize, target: usize, list: &List, host: usize) -> Option<i32> {
    let to = host.checked_add(target.checked_sub(list.block)?)?;
    let next = image_base.checked_add(rva + len)?;
    i32::try_from(to as i64 - next as i64).ok()
}
