//! Site rows and installation of the render phase's timers: every row is a
//! 5-byte `call rel32` to `target_rva`, verified against the loaded image
//! before the first write.

use std::sync::atomic::Ordering::Relaxed;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{BUDGET_AT, Call, Form, KIND_AT, SEAM, TITLE};

const ROWS: &str = include_str!("../../sites/record-phases.toml");

const BAD_TABLE: Refusal = Refusal::new("record-phases-site-table");
const BAD_IMAGE: Refusal = Refusal::new("record-phases-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("record-phases-site-row");
const BAD_BYTES: Refusal = Refusal::new("record-phases-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("record-phases-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Every form with its timer; one row each.
pub(super) const FORMS: [(&str, Form, Call); 9] = [
    ("recorder-start-wait", Form::RecorderStartWait, super::recorder_start_wait),
    ("recorder-own-wait", Form::RecorderOwnWait, super::recorder_own_wait),
    ("recorder-list", Form::RecorderList, super::recorder_list),
    ("recorder-done", Form::RecorderDone, super::recorder_done),
    ("render-start", Form::RenderStart, super::render_start),
    ("render-list-wait", Form::RenderListWait, super::render_list_wait),
    ("render-recorder-wait", Form::RenderRecorderWait, super::render_recorder_wait),
    ("render-serial-list", Form::RenderSerialList, super::render_serial_list),
    ("render-serial-close", Form::RenderSerialClose, super::render_serial_close),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
    pub target_rva: usize,
    /// Where the list record holds its kind: the two rows that record a
    /// list have it, no other.
    pub kind_offset: Option<usize>,
    /// Where the ring's entry holds the list's word of parts: the
    /// recorders' list row has it, no other.
    pub budget_offset: Option<usize>,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let name = entry.fields.get("form").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
    let (_, form, _) = *FORMS.iter().find(|(form, ..)| *form == name).ok_or(BAD_ROW)?;
    let int = |key: &str| entry.fields.get(key).map(|f| f.as_int().and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)).transpose();
    let target_rva = int("target_rva")?.ok_or(BAD_ROW)?;
    let kind_offset = int("kind_offset")?;
    let budget_offset = int("budget_offset")?;
    let lists = matches!(form, Form::RecorderList | Form::RenderSerialList);
    if call_target(rva, bytes) != Some(target_rva) || kind_offset.is_some() != lists || budget_offset.is_some() != (form == Form::RecorderList) {
        return Err(BAD_ROW);
    }
    Ok(Row { form, rva, bytes, target_rva, kind_offset, budget_offset })
}

/// The rows' shape: each form once.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let once = FORMS.iter().all(|(_, form, _)| rows.iter().filter(|r| r.form == *form).count() == 1);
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
    // The title's functions first: a redirected call never finds its own unset.
    for row in &rows {
        TITLE[row.form as usize].store(image_base + row.target_rva, Relaxed);
        if let Some(at) = row.kind_offset {
            KIND_AT.store(at, Relaxed);
        }
        if let Some(at) = row.budget_offset {
            BUDGET_AT.store(at, Relaxed);
        }
    }
    for row in &rows {
        let (_, _, timer) = FORMS[row.form as usize];
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        if unsafe { call_site(image_base + row.rva, old, timer as *const () as usize) }.is_err() {
            return Err(PATCH_FAILED);
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("record-phases", BAD_TABLE);
    };
    crate::audit::run(
        "record-phases",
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
