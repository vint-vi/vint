//! Site rows and installation of the visibility target's clear: every row is
//! verified against the loaded image, then the four calls are redirected.
//!
//! - `begin-call`, `clear-call`, `make-call`, `read-call`: a 5-byte
//!   `call rel32` to `target_rva`.
//! - `entries`, `drawn-main`, `drawn-other`: an instruction that ends in a rip
//!   displacement (read only); its target must be `global_rva`.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{BEGIN, CLEAR, DRAWN, ENTRIES, MAKE, READ_CALL, SEAM, bind_and_clear, pass_begins, target_made, target_read};

const ROWS: &str = include_str!("../../sites/wide-clear.toml");

const BAD_TABLE: Refusal = Refusal::new("wide-clear-site-table");
const BAD_IMAGE: Refusal = Refusal::new("wide-clear-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("wide-clear-site-row");
const BAD_BYTES: Refusal = Refusal::new("wide-clear-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("wide-clear-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Begin,
    Clear,
    Make,
    Read,
    Entries,
    DrawnMain,
    DrawnOther,
}

const FORMS: [(&str, Form); 7] = [
    ("begin-call", Form::Begin),
    ("clear-call", Form::Clear),
    ("make-call", Form::Make),
    ("read-call", Form::Read),
    ("entries", Form::Entries),
    ("drawn-main", Form::DrawnMain),
    ("drawn-other", Form::DrawnOther),
];

impl Form {
    /// The hook of a redirected call; none for a row that is only read.
    fn hook(self) -> Option<usize> {
        Some(match self {
            Self::Begin => pass_begins as *const () as usize,
            Self::Clear => bind_and_clear as *const () as usize,
            Self::Make => target_made as *const () as usize,
            Self::Read => target_read as *const () as usize,
            Self::Entries | Self::DrawnMain | Self::DrawnOther => return None,
        })
    }

    /// Where the row's address goes.
    fn slot(self) -> &'static AtomicUsize {
        match self {
            Self::Begin => &BEGIN,
            Self::Clear => &CLEAR,
            Self::Make => &MAKE,
            Self::Read => &READ_CALL,
            Self::Entries => &ENTRIES,
            Self::DrawnMain => &DRAWN[0],
            Self::DrawnOther => &DRAWN[1],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The call's target or the global the instruction names.
    pub target_rva: usize,
}

/// The rip target of an instruction at `rva` whose last four bytes are the
/// displacement.
fn global_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    let disp = i32::from_le_bytes(*bytes.last_chunk()?);
    usize::try_from((rva + bytes.len()) as i64 + i64::from(disp)).ok()
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let name = entry.fields.get("form").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
    let (_, form) = *FORMS.iter().find(|(form, _)| *form == name).ok_or(BAD_ROW)?;
    let (key, found) = match form.hook() {
        Some(_) => ("target_rva", call_target(rva, bytes)),
        None => ("global_rva", global_target(rva, bytes)),
    };
    let named = entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    if found != Some(named) {
        return Err(BAD_ROW);
    }
    Ok(Row { form, rva, bytes, target_rva: named })
}

/// The rows' shape: each form once.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let once = FORMS.iter().all(|(_, form)| rows.iter().filter(|row| row.form == *form).count() == 1);
    if once && rows.len() == FORMS.len() { Ok(()) } else { Err(BAD_ROW) }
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
    // Addresses first: a redirected call never finds one unset.
    for row in &rows {
        row.form.slot().store(image_base + row.target_rva, Ordering::Release);
    }
    for row in &rows {
        let Some(hook) = row.form.hook() else { continue };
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
        return crate::audit::Audit::refused("wide-clear", BAD_TABLE);
    };
    crate::audit::run(
        "wide-clear",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), row.form.hook().is_some()),
        shape,
    )
}
