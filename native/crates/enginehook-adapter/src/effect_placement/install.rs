//! Site row and installation of the placement note: a 5-byte `call rel32` to
//! `target_rva`, verified against the loaded image before the write.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{PLACE, SEAM, place};

pub(super) const ROWS: &str = include_str!("../../sites/effect-placement.toml");

const BAD_TABLE: Refusal = Refusal::new("effect-placement-site-table");
const BAD_IMAGE: Refusal = Refusal::new("effect-placement-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("effect-placement-site-row");
const BAD_BYTES: Refusal = Refusal::new("effect-placement-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("effect-placement-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub target_rva: usize,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let form = entry.fields.get("form").and_then(|f| f.as_str());
    let target_rva = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    if form != Some("place-call") || call_target(rva, bytes) != Some(target_rva) {
        return Err(BAD_ROW);
    }
    Ok(Row { rva, bytes, target_rva })
}

/// Exactly the one row.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    if rows.len() == 1 { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let rows: Vec<Row<'_>> = install::rows(&table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    let row = rows[0];
    let at = image_base + row.rva;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, [(row.rva, row.bytes)], REFUSALS) }?;
    // Before the write: a redirected call never finds its original unset.
    PLACE.store(image_base + row.target_rva, Ordering::Release);
    let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
    // SAFETY: bytes just compared with the image; the title has not started
    // (the patch writer refuses otherwise).
    unsafe { call_site(at, old, place as *const () as usize) }.map_err(|_| PATCH_FAILED)?;
    Ok(())
}

/// Offline audit of the compiled-in row against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("effect-placement", BAD_TABLE);
    };
    crate::audit::run(
        "effect-placement",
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
