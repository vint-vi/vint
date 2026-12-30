//! Site rows and installation of the culling counts: every row is verified
//! against the loaded image, then the calls are redirected.
//!
//! - `flush-close-call` / `pyramid-call`: a 5-byte `call rel32` to
//!   `target_rva`.
//! - `ring-load` / `totals-load` / `lod-scale-load`: an instruction that ends
//!   in a rip displacement (read only); its target must be `global_rva`.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{CLOSE, LOD_SCALE, PYRAMID, RING, SEAM, TOTALS, build_pyramid, close_flush, place};

const ROWS: &str = include_str!("../../sites/cull-count.toml");

const BAD_TABLE: Refusal = Refusal::new("cull-count-site-table");
const BAD_IMAGE: Refusal = Refusal::new("cull-count-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("cull-count-site-row");
const BAD_BYTES: Refusal = Refusal::new("cull-count-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("cull-count-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    FlushClose,
    Pyramid,
    Ring,
    Totals,
    LodScale,
}

/// Every form with its number of rows.
const FORMS: [(&str, Form, usize); 5] = [
    ("flush-close-call", Form::FlushClose, 5),
    ("pyramid-call", Form::Pyramid, 3),
    ("ring-load", Form::Ring, 1),
    ("totals-load", Form::Totals, 1),
    ("lod-scale-load", Form::LodScale, 1),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The call's target or the global the instruction reads.
    pub target_rva: usize,
}

impl Row<'_> {
    /// Whether install writes this row.
    pub fn writes(&self) -> bool {
        matches!(self.form, Form::FlushClose | Form::Pyramid)
    }
}

/// The rip target of an instruction at `rva` whose last four bytes are the
/// displacement.
pub fn global_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    let disp = i32::from_le_bytes(*bytes.last_chunk()?);
    usize::try_from((rva + bytes.len()) as i64 + i64::from(disp)).ok()
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let name = entry.fields.get("form").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
    let (_, form, _) = *FORMS.iter().find(|(form, ..)| *form == name).ok_or(BAD_ROW)?;
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW);
    let mut row = Row { form, rva, bytes, target_rva: 0 };
    let (named, found) = if row.writes() {
        (int("target_rva")?, call_target(rva, bytes))
    } else {
        (int("global_rva")?, global_target(rva, bytes))
    };
    if found != Some(named) {
        return Err(BAD_ROW);
    }
    row.target_rva = named;
    Ok(row)
}

/// The rows' shape: the number of each form, and one target per form.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    for (_, form, count) in FORMS {
        let mut of = rows.iter().filter(|row| row.form == form);
        let first = of.next().ok_or(BAD_ROW)?;
        let mut seen = 1;
        for row in of {
            if row.target_rva != first.target_rva {
                return Err(BAD_ROW);
            }
            seen += 1;
        }
        if seen != count {
            return Err(BAD_ROW);
        }
    }
    Ok(())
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
        let slot = match row.form {
            Form::FlushClose => &CLOSE,
            Form::Pyramid => &PYRAMID,
            Form::Ring => &RING,
            Form::Totals => &TOTALS,
            Form::LodScale => &LOD_SCALE,
        };
        slot.store(image_base + row.target_rva, Ordering::Release);
    }
    enginehook_d3d12::measure::gpu_time::cull_on::set_place(place);
    for row in rows.iter().filter(|row| row.writes()) {
        let hook = if row.form == Form::Pyramid { build_pyramid as *const () as usize } else { close_flush as *const () as usize };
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
        return crate::audit::Audit::refused("cull-count", BAD_TABLE);
    };
    crate::audit::run(
        "cull-count",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), row.writes()),
        shape,
    )
}
