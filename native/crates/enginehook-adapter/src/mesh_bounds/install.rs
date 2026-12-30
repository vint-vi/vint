//! Site rows and installation of the record bounds: every row is verified
//! against the loaded image, then the one call is redirected.
//!
//! - `mesh-word-call`: the 5-byte `call rel32` to `target_rva`.
//! - `mesh-word-load` (read only): the instructions that make the call's
//!   argument what the hook takes it for.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{MESH_WORD, SEAM, mesh_word};

pub(super) const ROWS: &str = include_str!("../../sites/mesh-bounds.toml");

const BAD_TABLE: Refusal = Refusal::new("mesh-bounds-site-table");
const BAD_IMAGE: Refusal = Refusal::new("mesh-bounds-image-mismatch");
pub(super) const BAD_ROW: Refusal = Refusal::new("mesh-bounds-site-row");
const BAD_BYTES: Refusal = Refusal::new("mesh-bounds-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("mesh-bounds-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `mov rax, [rdi+40h]`; `add ebx, [rsi+14h]`; `add ebx, [rsi+18h]`;
/// `mov rcx, [rax+8]`.
const WORD_LOAD: [u8; 14] = [0x48, 0x8B, 0x47, 0x40, 0x03, 0x5E, 0x14, 0x03, 0x5E, 0x18, 0x48, 0x8B, 0x48, 0x08];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The call and its target.
    WordCall(usize),
    WordLoad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let form = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("mesh-word-call") => {
            let to = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
            if call_target(rva, bytes) != Some(to) {
                return Err(BAD_ROW);
            }
            Form::WordCall(to)
        }
        Some("mesh-word-load") if bytes == WORD_LOAD => Form::WordLoad,
        _ => return Err(BAD_ROW),
    };
    Ok(Row { form, rva, bytes })
}

/// The rows' shape: one call right behind its load.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let of = |want: fn(&Form) -> bool| rows.iter().filter(move |r| want(&r.form)).collect::<Vec<_>>();
    let call = of(|f| matches!(f, Form::WordCall(_)));
    let load = of(|f| *f == Form::WordLoad);
    let ([call], [load]) = (&call[..], &load[..]) else { return Err(BAD_ROW) };
    if load.rva + load.bytes.len() == call.rva { Ok(()) } else { Err(BAD_ROW) }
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
    for row in &rows {
        let Form::WordCall(target) = row.form else { continue };
        MESH_WORD.store(image_base + target, Ordering::Release);
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        if unsafe { call_site(image_base + row.rva, old, mesh_word as *const () as usize) }.is_err() {
            return Err(PATCH_FAILED);
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("mesh-bounds", BAD_TABLE);
    };
    crate::audit::run(
        "mesh-bounds",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), matches!(row.form, Form::WordCall(_))),
        shape,
    )
}
