//! Site rows and installation: every row checked against the loaded image
//! before the first write; a write that fails puts back the earlier ones.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_stub, call_target, patch};

use super::{SEAM, asks_rehydrate, header, rehydrate_entry, usable};
use crate::cpu_heaps::far_jump;

pub(super) const ROWS: &str = include_str!("../../sites/packed-bvh.toml");

const BAD_TABLE: Refusal = Refusal::new("packed-bvh-site-table");
const BAD_IMAGE: Refusal = Refusal::new("packed-bvh-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("packed-bvh-site-row");
const BAD_BYTES: Refusal = Refusal::new("packed-bvh-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("packed-bvh-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `mov rdi,[rbx+20h]; sub rdi,[rbx+28h]; cmovb rdi,r10; test byte [rbx+rdi+3],1`.
const REHYDRATE_READS: [u8; 17] = [0x48, 0x8B, 0x7B, 0x20, 0x48, 0x2B, 0x7B, 0x28, 0x49, 0x0F, 0x42, 0xFA, 0xF6, 0x44, 0x3B, 0x03, 0x01];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Usable,
    AsksRehydrate,
    Header,
    /// The reads in a rehydrate loop.
    Rehydrate,
}

/// Every form, its name and the number of rows it has.
const FORMS: [(&str, Form, usize); 4] =
    [("usable-call", Form::Usable, 1), ("asks-rehydrate-call", Form::AsksRehydrate, 2), ("header-call", Form::Header, 1), ("rehydrate-reads", Form::Rehydrate, 2)];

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
    let name = entry.fields.get("form").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
    let form = FORMS.iter().find(|(form, ..)| *form == name).ok_or(BAD_ROW)?.1;
    let right = if form == Form::Rehydrate {
        bytes == REHYDRATE_READS
    } else {
        let target = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok());
        target.is_some() && call_target(rva, bytes) == target
    };
    if entry.seam == SEAM && right { Ok(Row { form, rva, bytes }) } else { Err(BAD_ROW) }
}

pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let all = FORMS.iter().all(|&(_, form, n)| rows.iter().filter(|r| r.form == form).count() == n);
    if all { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::every_row(table, observed, REFUSALS, decode)?;
    shape(&rows)?;
    let live = |row: &Row<'_>| {
        // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
        unsafe { std::slice::from_raw_parts((image_base + row.rva) as *const u8, row.bytes.len()) }.to_vec()
    };
    // SAFETY: a caller-supplied loaded image; each span is a row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    for (i, row) in rows.iter().enumerate() {
        let at = image_base + row.rva;
        // SAFETY: bytes just compared with the image, whole instructions
        // entered only at the first; the title has not started (the patch
        // writer refuses otherwise).
        let written = unsafe {
            match (row.form, <&[u8; 5]>::try_from(row.bytes)) {
                (Form::Rehydrate, _) => call_stub(at, row.bytes, &far_jump(rehydrate_entry as *const () as usize)),
                (Form::Usable, Ok(call)) => call_site(at, call, usable as *const () as usize),
                (Form::AsksRehydrate, Ok(call)) => call_site(at, call, asks_rehydrate as *const () as usize),
                (Form::Header, Ok(call)) => call_site(at, call, header as *const () as usize),
                (_, Err(_)) => return Err(BAD_ROW),
            }
        };
        if written.is_err() {
            for done in &rows[..i] {
                // SAFETY: the bytes this function wrote, put back.
                let _ = unsafe { patch(image_base + done.rva, &live(done), done.bytes) };
            }
            return Err(PATCH_FAILED);
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("packed-bvh", BAD_TABLE);
    };
    let names = REFUSALS;
    crate::audit::run("packed-bvh", &table, image, observed, &[SEAM], names, decode, |row| (row.rva, row.bytes.len(), true), shape)
}
