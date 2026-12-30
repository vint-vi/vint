//! Site row and installation: the whole loop is compared with the loaded
//! image first, then one instruction of it is written.
//!
//! Form `write-back-loop`: the row's bytes are the whole function;
//! `ret_offset` and `ret_len` name the instruction that becomes `ret`. The
//! function must end in its own `ret`, and the instruction must lie before it.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::patch;
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::{RET, SEAM, early_return};

const ROWS: &str = include_str!("../../sites/write-back.toml");

const BAD_TABLE: Refusal = Refusal::new("cache-write-back-site-table");
const BAD_IMAGE: Refusal = Refusal::new("cache-write-back-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("cache-write-back-site-row");
const BAD_BYTES: Refusal = Refusal::new("cache-write-back-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("cache-write-back-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub rva: usize,
    /// The whole function.
    pub bytes: &'a [u8],
    /// The instruction that becomes `ret`: its place in the function and its
    /// length.
    pub ret_offset: usize,
    pub ret_len: usize,
}

impl<'a> Row<'a> {
    /// The instruction that becomes `ret`, as the title has it.
    pub fn old(&self) -> &'a [u8] {
        &self.bytes[self.ret_offset..self.ret_offset + self.ret_len]
    }
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    if entry.fields.get("form").and_then(|f| f.as_str()) != Some("write-back-loop") {
        return Err(BAD_ROW);
    }
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW);
    let row = Row { rva, bytes: &entry.bytes, ret_offset: int("ret_offset")?, ret_len: int("ret_len")? };
    // The function ends in its own `ret`, and the new one stands in a whole
    // instruction before it.
    let inside = row.ret_len != 0 && row.ret_offset.checked_add(row.ret_len).is_some_and(|end| end < row.bytes.len());
    if inside && row.bytes.last() == Some(&RET) { Ok(row) } else { Err(BAD_ROW) }
}

fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    if rows.len() == 1 { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`. The measuring build's trial switch
/// `write-back-skipped` holds the other side for a whole flight (a write to
/// the title's code is refused once it runs, so it cannot turn inside one):
/// the row is then compared and nothing is written.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed, enginehook_telemetry::ab_on!("write-back-skipped", true))
}

/// [`install`] over a given table: every check before the one write, which
/// is made only when `skipped`.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, skipped: bool) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    let row = &rows[0];
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, [(row.rva, row.bytes)], REFUSALS) }?;
    if !skipped {
        tracing::info!("cache write-back: the title's loop is left as it is (trial switch write-back-skipped = off)");
        return Ok(());
    }
    // SAFETY: a whole instruction of the function just compared with the
    // image; the title has not started (the patch writer refuses otherwise).
    unsafe { patch(image_base + row.rva + row.ret_offset, row.old(), &early_return(row.ret_len)) }.map_err(|_| PATCH_FAILED)?;
    tracing::info!("cache write-back: the title's loop returns before its first line (nothing to write back for a PC card)");
    Ok(())
}

/// Offline audit of the compiled-in row against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("write-back", BAD_TABLE);
    };
    crate::audit::run("write-back", &table, image, observed, &[SEAM], REFUSALS, decode, |row| (row.rva, row.bytes.len(), true), shape)
}
