//! The site row and installation of the PSO-decision detour: verify the row
//! against the loaded image first, then detour.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::detour;

use super::hooks::{ORIGINAL_DECISION, pso_decision};
use super::{BAD_BYTES, BAD_IMAGE, BAD_ROW, BAD_TABLE, PATCH_FAILED, SEAM};

const ROWS: &str = include_str!("../../sites/pipeline-ps-order.toml");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

pub(super) struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let form = entry.fields.get("form").and_then(|field| field.as_str());
    if entry.seam != SEAM || form != Some("pso-detour") || entry.bytes.len() < 5 {
        return Err(BAD_ROW);
    }
    Ok(Row { rva, bytes: &entry.bytes[..] })
}

/// Exactly the contract's one row.
pub(super) fn shape_ok(rows: &[Row<'_>]) -> Result<(), Refusal> {
    if rows.len() == 1 { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape_ok(&rows)?;
    let row = &rows[0];
    let at = image_base + row.rva;
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, [(row.rva, row.bytes)], REFUSALS) }?;
    // SAFETY: the bytes were just compared with the image, they are whole
    // instructions with no rip-relative operand, and the title has not started.
    unsafe { detour(at, row.bytes, &[], pso_decision as *const () as usize, &ORIGINAL_DECISION) }
        .map_err(|_| PATCH_FAILED)?;
    Ok(())
}

/// Offline audit of the compiled-in row against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("pipeline-ps-order", BAD_TABLE);
    };
    crate::audit::run(
        "pipeline-ps-order",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        shape_ok,
    )
}
