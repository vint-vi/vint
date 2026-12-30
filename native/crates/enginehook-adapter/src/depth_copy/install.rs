//! Site rows and installation of the light-map copies: every row is
//! a 5-byte `call rel32` to `target_rva`, verified against the loaded image
//! before the first write.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{DEFERRED, DIRECT, SEAM, deferred, direct};

const ROWS: &str = include_str!("../../sites/depth-copy.toml");

const BAD_TABLE: Refusal = Refusal::new("depth-copy-site-table");
const BAD_IMAGE: Refusal = Refusal::new("depth-copy-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("depth-copy-site-row");
const BAD_BYTES: Refusal = Refusal::new("depth-copy-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("depth-copy-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The copy recorded on the caller's context.
    Direct,
    /// The copy recorded by the queued callback.
    Deferred,
}

/// Every form; each has one row.
const FORMS: [(&str, Form); 2] = [("direct-copy-call", Form::Direct), ("deferred-copy-call", Form::Deferred)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
    pub target_rva: usize,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let name = entry.fields.get("form").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
    let (_, form) = *FORMS.iter().find(|(form, _)| *form == name).ok_or(BAD_ROW)?;
    let target = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    if call_target(rva, bytes) != Some(target) {
        return Err(BAD_ROW);
    }
    Ok(Row { form, rva, bytes, target_rva: target })
}

/// The rows' shape: one of each form, on two functions.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    match rows {
        [a, b] if a.form != b.form && a.target_rva != b.target_rva => Ok(()),
        _ => Err(BAD_ROW),
    }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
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
    // Targets first: a redirected call never finds its original unset.
    for row in &rows {
        let slot = if row.form == Form::Direct { &DIRECT } else { &DEFERRED };
        slot.store(image_base + row.target_rva, Ordering::Release);
    }
    for row in &rows {
        let hook = match row.form {
            Form::Direct => direct as *const () as usize,
            Form::Deferred => deferred as *const () as usize,
        };
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        if unsafe { call_site(image_base + row.rva, old, hook) }.is_err() {
            return Err(PATCH_FAILED);
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("depth-copy", BAD_TABLE);
    };
    crate::audit::run(
        "depth-copy",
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
