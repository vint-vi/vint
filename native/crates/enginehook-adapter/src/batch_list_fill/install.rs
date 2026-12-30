//! Site rows and installation: the loop, its set-up and its way out are
//! compared with the loaded image first, then the start of the loop is written.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::patch;
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::{LOOP, SEAM, WRITTEN, plain_loop};

const ROWS: &str = include_str!("../../sites/batch-list-fill.toml");
/// `jmp +2; xor ecx, ecx`: what the title has between its loop and the code
/// both forms go on to.
const WAY_OUT: [u8; 4] = [0xEB, 0x02, 0x31, 0xC9];

const BAD_TABLE: Refusal = Refusal::new("batch-list-fill-site-table");
const BAD_IMAGE: Refusal = Refusal::new("batch-list-fill-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("batch-list-fill-site-row");
const BAD_BYTES: Refusal = Refusal::new("batch-list-fill-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("batch-list-fill-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Which of the three spans a row is, by its form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    SetUp,
    /// The last of the set-up, then the bytes the new loop is written over.
    Loop,
    /// The rest of the loop and [`WAY_OUT`].
    LoopEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub part: Part,
    pub rva: usize,
    pub bytes: &'a [u8],
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let part = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("set-up") => Part::SetUp,
        Some("loop") if entry.bytes.len() > WRITTEN => Part::Loop,
        // The new loop leaves by the distance from its start to the end of this row.
        Some("loop-end") if entry.bytes.len() == LOOP - WRITTEN + WAY_OUT.len() && entry.bytes.ends_with(&WAY_OUT) => Part::LoopEnd,
        _ => return Err(BAD_ROW),
    };
    Ok(Row { part, rva, bytes: &entry.bytes })
}

/// The three parts, in order and without a gap.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let parts = rows.iter().map(|row| row.part).eq([Part::SetUp, Part::Loop, Part::LoopEnd]);
    if parts && rows.windows(2).all(|two| two[0].rva + two[0].bytes.len() == two[1].rva) { Ok(()) } else { Err(BAD_ROW) }
}

/// Where the new loop is written, and what the title has there.
pub fn written<'a>(rows: &[Row<'a>]) -> Result<(usize, &'a [u8]), Refusal> {
    shape(rows)?;
    let (row, before) = (rows[1], rows[1].bytes.len() - WRITTEN);
    Ok((row.rva + before, &row.bytes[before..]))
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`. The measuring build's trial switch
/// `batch-list-plain-stores` holds the other side for a whole flight (a write
/// to the title's code is refused once it runs): the rows are then compared
/// and nothing is written.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed, enginehook_telemetry::ab_on!("batch-list-plain-stores", true))
}

/// [`install`] over a given table: every check before the one write, which is
/// made only when `plain`.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, plain: bool) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    let (at, old) = written(&rows)?;
    // SAFETY: a caller-supplied loaded image; the spans are the rows' bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    if !plain {
        tracing::info!("batch lists: the title's fill is left as it is (trial switch batch-list-plain-stores = off)");
        return Ok(());
    }
    // SAFETY: whole instructions just compared with the image, entered only at
    // their start; the title has not started (the patch writer refuses otherwise).
    unsafe { patch(image_base + at, old, &plain_loop()) }.map_err(|_| PATCH_FAILED)?;
    tracing::info!("batch lists: the title's fill writes with plain stores");
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("batch-list-fill", BAD_TABLE);
    };
    crate::audit::run("batch-list-fill", &table, image, observed, &[SEAM], REFUSALS, decode, |row| (row.rva, row.bytes.len(), row.part == Part::Loop), shape)
}
