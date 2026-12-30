//! Site rows and installation of `frame/marks`: the row is compared with the
//! loaded image before the first write.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::detour;

use super::SEAM;

const ROWS: &str = include_str!("../../sites/frame-marks.toml");

const BAD_TABLE: Refusal = Refusal::new("frame-marks-site-table");
const BAD_IMAGE: Refusal = Refusal::new("frame-marks-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("frame-marks-site-row");
const BAD_BYTES: Refusal = Refusal::new("frame-marks-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("frame-marks-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Debug)]
pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let form = entry.fields.get("form").and_then(|f| f.as_str());
    if entry.name != "frame_mark" || form != Some("detour") || entry.bytes.len() != 7 {
        return Err(BAD_ROW);
    }
    Ok(Row { rva, bytes: &entry.bytes })
}

fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    if rows.len() == 1 { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the hook on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    for row in &rows {
        // SAFETY: the bytes were just compared with the image and the title has
        // not started (the writer refuses otherwise); they are whole
        // instructions without a relative operand, and the hook has the
        // function's signature.
        unsafe {
            detour(image_base + row.rva, row.bytes, &[], super::frame_mark as *const () as usize, &super::ORIGINAL)
        }
        .map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("frame-marks", BAD_TABLE);
    };
    crate::audit::run(
        "frame-marks",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        shape,
    )
}
