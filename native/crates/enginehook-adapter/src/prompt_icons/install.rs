//! Site rows and installation of the prompt-icons seam: all rows are verified
//! against the loaded image, then the lookup's entry and the text's two calls
//! lead to the hooks.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target, detour};

use super::{CREATE, LOOKUP, READ, SEAM, class_lookup, text_mark, text_picture};

const ROWS: &str = include_str!("../../sites/prompt-icons.toml");

const BAD_TABLE: Refusal = Refusal::new("prompt-icons-site-table");
const BAD_IMAGE: Refusal = Refusal::new("prompt-icons-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("prompt-icons-site-row");
const BAD_BYTES: Refusal = Refusal::new("prompt-icons-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("prompt-icons-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// What a row's site becomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Form {
    /// The lookup's entry leads to `class_lookup`.
    Lookup,
    /// The call that makes a text picture, of the function at this offset,
    /// calls `text_picture`.
    Text(usize),
    /// The call that reads a text's mark, of the function at this offset,
    /// calls `text_mark`.
    Mark(usize),
}

pub struct Row<'a> {
    pub(super) rva: usize,
    pub(super) bytes: &'a [u8],
    pub(super) form: Form,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let form = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("detour") => Form::Lookup,
        Some("call-redirect") => {
            let named = |field: &str| entry.fields.get(field).and_then(|v| v.as_int()).and_then(|v| usize::try_from(v).ok());
            let target = call_target(rva, &entry.bytes).ok_or(BAD_ROW)?;
            match (named("create_rva"), named("read_rva")) {
                (Some(create), None) if create == target => Form::Text(target),
                (None, Some(read)) if read == target => Form::Mark(target),
                _ => return Err(BAD_ROW),
            }
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes: &entry.bytes, form })
}

/// One row of each form, in the order of the table.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    match rows {
        [Row { form: Form::Lookup, .. }, Row { form: Form::Text(_), .. }, Row { form: Form::Mark(_), .. }] => Ok(()),
        _ => Err(BAD_ROW),
    }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table: every check before the write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let redirect = |row: &Row<'_>, target: usize, original: &AtomicUsize, hook: usize| {
        // Before the patch: the hook never finds it unset.
        original.store(image_base + target, Ordering::Release);
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: the call just compared; `hook` has the signature of the
        // function it names; the title has not started (the patch writer
        // refuses otherwise).
        unsafe { call_site(image_base + row.rva, old, hook) }.map_err(|_| PATCH_FAILED)
    };
    for row in &rows {
        let at = image_base + row.rva;
        match row.form {
            // SAFETY: the bytes just compared are the function's first whole
            // instructions, none of them relative; `class_lookup` has its
            // signature; the title has not started (the patch writer refuses
            // otherwise).
            Form::Lookup => unsafe { detour(at, row.bytes, &[], class_lookup as *const () as usize, &LOOKUP) }.map_err(|_| PATCH_FAILED)?,
            Form::Text(target) => redirect(row, target, &CREATE, text_picture as *const () as usize)?,
            Form::Mark(target) => redirect(row, target, &READ, text_mark as *const () as usize)?,
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("prompt-icons", BAD_TABLE);
    };
    crate::audit::run(
        "prompt-icons",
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
