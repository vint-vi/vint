//! The rows of the title's submit ring, compared with the image; nothing is
//! written.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::{RING, Ring, SEAM};

const ROWS: &str = include_str!("../../sites/group-ahead.toml");

const BAD_TABLE: Refusal = Refusal::new("group-ahead-site-table");
const BAD_IMAGE: Refusal = Refusal::new("group-ahead-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("group-ahead-site-row");
const BAD_BYTES: Refusal = Refusal::new("group-ahead-site-bytes");
const BOUND: Refusal = Refusal::new("group-ahead-bound");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// What a row says of the ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fact {
    Context { rva: usize },
    Records { at: usize },
    Index { read_at: usize, places: usize },
    Record { size: usize, queue_at: usize, entries_at: usize, room_at: usize, first_at: usize, entry_count_at: usize },
    Count { at: usize },
    Walk { entry_size: usize, kind_at: usize, flag_at: usize },
    List { at: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub fact: Fact,
}

fn word(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// A row whose fields are what its own instructions say.
pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW);
    let bytes = &entry.bytes[..];
    let byte = |at: usize| bytes.get(at).map(|b| usize::from(*b));
    let (fact, told) = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("context") => {
            let named = int("context_rva")?;
            // lea rax, [rip+disp32]
            (Fact::Context { rva: named }, word(bytes, 3).and_then(|to| (rva + 7 + to).checked_sub(named)) == Some(0) && named % 8 == 0)
        }
        Some("records") => {
            let at = int("records_at")?;
            (Fact::Records { at }, byte(3) == Some(at))
        }
        Some("index") => {
            let (read_at, places) = (int("read_at")?, int("places")?);
            // mov eax, [rbx+disp32] first; cmp eax, imm8
            (Fact::Index { read_at, places }, word(bytes, 2) == Some(read_at) && byte(16) == Some(places))
        }
        Some("record") => {
            let (size, queue_at) = (int("record_size")?, int("queue_at")?);
            let (entries_at, room_at) = (int("entries_at")?, int("room_at")?);
            let (first_at, entry_count_at) = (int("first_at")?, int("entry_count_at")?);
            // lea rax, [rax+rax*8], then [rcx+rax*8+disp8]; the queue's load has no displacement.
            let scaled = bytes.starts_with(&[0x48, 0x8D, 0x04, 0xC0]) && size == 9 * 8;
            let queue = bytes.get(18..22) == Some(&[0x4C, 0x8B, 0x3C, 0xC1]) && queue_at == 0;
            let rest = [(12, entries_at), (25, room_at), (29, first_at), (47, entry_count_at)].iter().all(|(at, told)| byte(*at) == Some(*told));
            (Fact::Record { size, queue_at, entries_at, room_at, first_at, entry_count_at }, scaled && queue && rest)
        }
        Some("count") => {
            let at = int("count_at")?;
            // dec dword [rbx+disp32]
            (Fact::Count { at }, word(bytes, 2) == Some(at))
        }
        Some("walk") => {
            let (entry_size, flag_at) = (int("entry_size")?, int("flag_at")?);
            (Fact::Walk { entry_size, kind_at: int("kind_at")?, flag_at }, byte(6) == Some(entry_size) && byte(45) == Some(flag_at))
        }
        Some("list") => {
            let at = int("list_at")?;
            (Fact::List { at }, byte(4) == Some(at))
        }
        _ => return Err(BAD_ROW),
    };
    if told { Ok(Row { rva, bytes: &entry.bytes, fact }) } else { Err(BAD_ROW) }
}

/// The ring the rows describe, in an image loaded at `image_base`.
pub(super) fn ring(rows: &[Row<'_>], image_base: usize) -> Result<Ring, Refusal> {
    let [
        Row { fact: Fact::Context { rva }, .. },
        Row { fact: Fact::Records { at }, .. },
        Row { fact: Fact::Index { read_at, places }, .. },
        Row { fact: Fact::Record { size, queue_at, entries_at, room_at, first_at, entry_count_at }, .. },
        Row { fact: Fact::Count { at: count_at }, .. },
        Row { fact: Fact::Walk { entry_size, kind_at, flag_at }, .. },
        Row { fact: Fact::List { at: list_at }, .. },
    ] = *rows
    else {
        return Err(BAD_ROW);
    };
    let context = image_base + rva;
    Ok(Ring {
        read: context + read_at,
        count: context + count_at,
        records: context + at,
        places: u32::try_from(places).map_err(|_| BAD_ROW)?,
        record_size: size,
        queue_at,
        entries_at,
        room_at,
        first_at,
        entry_count_at,
        entry_size,
        kind_at,
        flag_at,
        list_at,
    })
}

/// Checks the rows on the image loaded at `image_base`, whose measured
/// identity is `observed`, and gives the direct queue the ring's reader.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let ring = checked(&table, image_base, observed)?;
    RING.set(ring).map_err(|_| BOUND)?;
    enginehook_d3d12::console::queue::bind_look_ahead(super::look).map_err(|_| BOUND)
}

/// The ring of a given table, once every row is what the image holds.
pub(super) fn checked(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<Ring, Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    let ring = ring(&rows, image_base)?;
    // SAFETY: a caller-supplied loaded image; the spans are the rows' bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    Ok(ring)
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("group-ahead", BAD_TABLE);
    };
    crate::audit::run("group-ahead", &table, image, observed, &[SEAM], REFUSALS, decode, |row| (row.rva, row.bytes.len(), false), |rows| ring(rows, 0).map(drop))
}
