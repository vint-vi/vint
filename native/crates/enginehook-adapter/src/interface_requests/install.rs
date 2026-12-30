//! Site rows and installation: each a 5-byte `call rel32` of the interface's
//! builder, verified against the loaded image before any write.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{BUILD, NUMBER, PROGRAM, REQUEST, SEAM, last_pass, program, request};

pub(super) const ROWS: &str = include_str!("../../sites/interface-requests.toml");

const BAD_TABLE: Refusal = Refusal::new("interface-requests-site-table");
const BAD_IMAGE: Refusal = Refusal::new("interface-requests-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("interface-requests-site-row");
const BAD_BYTES: Refusal = Refusal::new("interface-requests-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("interface-requests-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// What a call of the builder does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Gives a slot's number. Read for its target, not redirected.
    Number,
    /// Finds a slot's program.
    Program,
    /// Requests a pipeline.
    Request,
    /// The builder's last pass over the programs.
    LastPass,
}

impl Form {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "number-call" => Self::Number,
            "program-call" => Self::Program,
            "request-call" => Self::Request,
            "last-pass-call" => Self::LastPass,
            _ => return None,
        })
    }

    pub const ALL: [(Self, usize); 4] = [(Self::Number, 1), (Self::Program, 2), (Self::Request, 25), (Self::LastPass, 1)];
}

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
    let form = entry.fields.get("form").and_then(|f| f.as_str()).and_then(Form::named).ok_or(BAD_ROW)?;
    let target_rva =
        entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    if call_target(rva, bytes) != Some(target_rva) {
        return Err(BAD_ROW);
    }
    Ok(Row { form, rva, bytes, target_rva })
}

/// Every call of the builder, and one target for each form: a request left
/// unhooked would bring back pipelines that are then named as errors.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    for (form, calls) in Form::ALL {
        let mut found = rows.iter().filter(|row| row.form == form);
        let target = found.next().ok_or(BAD_ROW)?.target_rva;
        if found.clone().count() + 1 != calls || found.any(|row| row.target_rva != target) {
            return Err(BAD_ROW);
        }
    }
    let mut places: Vec<usize> = rows.iter().map(|row| row.rva).collect();
    places.sort_unstable();
    if places.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(BAD_ROW);
    }
    Ok(())
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let rows: Vec<Row<'_>> = install::rows(&table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // Before any write: a redirected call never finds its original unset.
    for row in &rows {
        let function = match row.form {
            Form::Number => &NUMBER,
            Form::Program => &PROGRAM,
            Form::Request => &REQUEST,
            Form::LastPass => &BUILD,
        };
        function.store(image_base + row.target_rva, Ordering::Release);
    }
    for row in &rows {
        let hook = match row.form {
            Form::Number => continue,
            Form::Program => program as *const () as usize,
            Form::Request => request as *const () as usize,
            Form::LastPass => last_pass as *const () as usize,
        };
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        unsafe { call_site(image_base + row.rva, old, hook) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("interface-requests", BAD_TABLE);
    };
    crate::audit::run(
        "interface-requests",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), row.form != Form::Number),
        shape,
    )
}
