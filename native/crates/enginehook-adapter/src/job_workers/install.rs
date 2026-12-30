//! Site row and installation of the queue-1 worker count: the row and the
//! title's reader of it are verified against the loaded image first, then
//! the one dword is written.
//!
//! Form `queue-workers-row`: the row's bytes are the whole 24-byte queue
//! configuration `{priorities, workers, thread priority, pad, affinity list}`;
//! `workers_offset` names the worker dword, `max_workers` the build's bound,
//! and `reader_rva` the title's `lea rdx, [rip+rel32]` that hands this row to
//! the queue-1 construction (its target must be the row itself).

use enginehook_contract::refusal::Refusal;
use enginehook_seam::patch_data;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::{SEAM, worker_count};

const ROWS: &str = include_str!("../../sites/job-workers.toml");

const BAD_TABLE: Refusal = Refusal::new("queue1-workers-row-table");
const BAD_IMAGE: Refusal = Refusal::new("queue1-workers-row-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("queue1-workers-row");
const BAD_BYTES: Refusal = Refusal::new("queue1-workers-row-bytes");
const NO_HOST_COUNT: Refusal = Refusal::new("queue1-workers-host-processors");
const PATCH_FAILED: Refusal = Refusal::new("queue1-workers-row-write-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `lea rdx, [rip+rel32]`: the reader's opcode bytes.
const LEA_RDX: [u8; 3] = [0x48, 0x8D, 0x15];

pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The title's reader: `lea rdx` whose target is the row.
    pub reader_rva: usize,
    /// Byte offset of the worker dword inside the row.
    pub workers_offset: usize,
    /// The title's own worker count (from the row's bytes).
    pub title_workers: u32,
    /// The build's maximum worker count for any queue.
    pub max_workers: u32,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let field = |key: &str| entry.fields.get(key);
    let int = |key: &str| field(key).and_then(|f| f.as_int());
    if field("form").and_then(|f| f.as_str()) != Some("queue-workers-row") {
        return Err(BAD_ROW);
    }
    let reader_rva = int("reader_rva").and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    let workers_offset = int("workers_offset").and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    let max_workers = int("max_workers").and_then(|v| u32::try_from(v).ok()).ok_or(BAD_ROW)?;
    let word: [u8; 4] = entry
        .bytes
        .get(workers_offset..workers_offset + 4)
        .and_then(|b| b.try_into().ok())
        .ok_or(BAD_ROW)?;
    let title_workers = u32::from_le_bytes(word);
    if title_workers == 0 || max_workers < title_workers {
        return Err(BAD_ROW);
    }
    Ok(Row { rva, bytes: &entry.bytes, reader_rva, workers_offset, title_workers, max_workers })
}

/// The RVA a 7-byte `lea rdx, [rip+rel32]` at `rva` reaches.
pub fn lea_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    let (op, rel) = bytes.split_at_checked(3)?;
    if op != LEA_RDX {
        return None;
    }
    let rel: [u8; 4] = rel.try_into().ok()?;
    usize::try_from(rva as i64 + 7 + i64::from(i32::from_le_bytes(rel))).ok()
}

fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    if rows.len() == 1 { Ok(()) } else { Err(BAD_ROW) }
}

/// Checks the row's bytes and its reader in `image` (the mapped title).
fn verify_live(row: &Row<'_>, image: impl Fn(usize, usize) -> Option<Vec<u8>>) -> Result<(), Refusal> {
    if image(row.rva, row.bytes.len()).as_deref() != Some(row.bytes) {
        return Err(BAD_BYTES);
    }
    let reader = image(row.reader_rva, 7).ok_or(BAD_BYTES)?;
    if lea_target(row.reader_rva, &reader) != Some(row.rva) {
        return Err(BAD_BYTES);
    }
    Ok(())
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`, with the host's logical processor count.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let logical = std::thread::available_parallelism().map_err(|_| NO_HOST_COUNT)?.get();
    install_table(&table, image_base, observed, logical)
}

/// [`install`] over a given table and processor count: every check before
/// the one write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, logical: usize) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    let row = &rows[0];
    verify_live(row, |rva, len| {
        // SAFETY: a caller-supplied loaded image; the span is a verified row
        // or its reader instruction inside it.
        Some(unsafe { std::slice::from_raw_parts((image_base + rva) as *const u8, len) }.to_vec())
    })?;
    let workers = worker_count(logical, row.title_workers, row.max_workers);
    if workers == row.title_workers {
        tracing::info!(
            title = row.title_workers,
            logical,
            max = row.max_workers,
            "job queue 1 (graphics PSO jobs): worker count kept at the title's; the host has no more processors to give it"
        );
        return Ok(());
    }
    let at = image_base + row.rva + row.workers_offset;
    let old = &row.bytes[row.workers_offset..row.workers_offset + 4];
    // SAFETY: the dword just compared with the image as part of the row; the
    // title has not started (the writer refuses otherwise).
    unsafe { patch_data(at, old, &workers.to_le_bytes()) }.map_err(|_| PATCH_FAILED)?;
    tracing::info!(
        title = row.title_workers,
        host = workers,
        logical,
        max = row.max_workers,
        "job queue 1 (graphics PSO jobs): worker count set from the host's processors"
    );
    Ok(())
}

/// Offline audit of the compiled-in row against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("job-workers", BAD_TABLE);
    };
    let reader_ok = |row: &Row<'_>| {
        verify_live(row, |rva, len| image.get(rva..rva + len).map(<[u8]>::to_vec)).is_ok()
    };
    crate::audit::run(
        "job-workers",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        |entry| {
            let row = decode(entry)?;
            if reader_ok(&row) { Ok(row) } else { Err(BAD_BYTES) }
        },
        |row| (row.rva, row.bytes.len(), true),
        shape,
    )
}
