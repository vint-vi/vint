//! Site rows and installation of `frame/start`: every row is compared with the
//! loaded image before the first write.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{detour, replace};

use super::SEAM;

const ROWS: &str = include_str!("../../sites/frame-start.toml");

const BAD_TABLE: Refusal = Refusal::new("frame-start-site-table");
const BAD_IMAGE: Refusal = Refusal::new("frame-start-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("frame-start-site-row");
const BAD_BYTES: Refusal = Refusal::new("frame-start-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("frame-start-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The state handler goes through our hook.
    State,
    /// The cap's reader is ours.
    Reader,
}

#[derive(Debug)]
pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub form: Form,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let form = entry.fields.get("form").and_then(|f| f.as_str());
    let form = match (entry.name.as_str(), form) {
        ("title_state", Some("detour")) if entry.bytes.len() == 7 => Form::State,
        ("cap_reader", Some("replace")) if entry.bytes.len() == 6 => Form::Reader,
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes: &entry.bytes, form })
}

fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    match rows {
        [a, b] if a.form == Form::State && b.form == Form::Reader => Ok(()),
        _ => Err(BAD_ROW),
    }
}

/// Installs both hooks on the image loaded at `image_base`, whose measured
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
        let at = image_base + row.rva;
        // SAFETY: the bytes were just compared with the image and the title has
        // not started (the writer refuses otherwise); they are whole
        // instructions, the detoured ones without a relative operand, and each
        // hook has its function's signature.
        match row.form {
            Form::State => unsafe {
                detour(at, row.bytes, &[], super::title_state as *const () as usize, &super::ORIGINAL)
            },
            Form::Reader => unsafe { replace(at, row.bytes, super::cap_reader as *const () as usize) },
        }
        .map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("frame-start", BAD_TABLE);
    };
    crate::audit::run(
        "frame-start",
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
