//! Site rows and installation: every row checked against the loaded image
//! before the first write; a write that fails puts back the earlier ones.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_stub, call_target, patch};

use super::{
    CONSTRUCT, SEAM, construct_meshlets_entry, first_flags_entry, first_page_r14_entry, first_page_rbx_entry, first_word_entry, index_entry, indices_entry,
    meshlets_entry, meshlets_shl_entry, vertices_entry,
};
use crate::cpu_heaps::far_jump;

pub(super) const ROWS: &str = include_str!("../../sites/geometry-reads.toml");

const BAD_TABLE: Refusal = Refusal::new("geometry-reads-site-table");
const BAD_IMAGE: Refusal = Refusal::new("geometry-reads-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("geometry-reads-site-row");
const BAD_BYTES: Refusal = Refusal::new("geometry-reads-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("geometry-reads-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// What a row replaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The construct call of the meshlet buffer.
    Construct,
    /// Whole instructions a stub does the work of.
    Reads(&'static Shape),
}

/// A shape of the readers' instructions; its name tells it.
#[derive(Debug)]
pub struct Shape {
    name: &'static str,
    /// The whole instructions replaced.
    bytes: &'static [u8],
    stub: extern "system" fn(),
    /// The rows that have it.
    count: usize,
}

impl PartialEq for Shape {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for Shape {}

const CONSTRUCT_FORM: &str = "construct-meshlets-call";

/// Every shape, as the title's compiler wrote it (`super`, one function each).
static SHAPES: [Shape; 9] = [
    Shape { name: "vertices", bytes: &[0x48, 0x8B, 0x42, 0x18, 0x48, 0x89, 0xF1], stub: vertices_entry, count: 2 },
    Shape { name: "indices", bytes: &[0x48, 0x8B, 0x59, 0x18, 0x89, 0xC0], stub: indices_entry, count: 3 },
    Shape { name: "meshlets", bytes: &[0x4C, 0x8B, 0x42, 0x18, 0x48, 0x8B, 0x54, 0x24, 0x30], stub: meshlets_entry, count: 3 },
    Shape { name: "index", bytes: &[0x48, 0x8B, 0x40, 0x18, 0x0F, 0xB7, 0x0C, 0x48], stub: index_entry, count: 1 },
    Shape { name: "meshlets-shl", bytes: &[0x48, 0x8B, 0x40, 0x18, 0xC1, 0xE1, 0x04], stub: meshlets_shl_entry, count: 1 },
    Shape { name: "first-word", bytes: &[0x48, 0x8B, 0x40, 0x18, 0x8B, 0x00], stub: first_word_entry, count: 4 },
    Shape { name: "first-flags", bytes: &[0x48, 0x8B, 0x40, 0x18, 0x8A, 0x40, 0x03], stub: first_flags_entry, count: 1 },
    Shape { name: "first-page-rbx", bytes: &[0x48, 0x8B, 0x40, 0x18, 0xC4, 0xE2, 0x70, 0xF7, 0x18], stub: first_page_rbx_entry, count: 1 },
    Shape { name: "first-page-r14", bytes: &[0x48, 0x8B, 0x40, 0x18, 0xC4, 0x62, 0x70, 0xF7, 0x30], stub: first_page_r14_entry, count: 1 },
];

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
    let form = if name == CONSTRUCT_FORM {
        let target = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok());
        (target.is_some() && call_target(rva, bytes) == target).then_some(Form::Construct)
    } else {
        SHAPES.iter().find(|s| s.name == name && s.bytes == bytes).map(Form::Reads)
    };
    let form = form.filter(|_| entry.seam == SEAM).ok_or(BAD_ROW)?;
    Ok(Row { form, rva, bytes })
}

/// Every reader has its row: one left out would read a token.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let count = |form: Form| rows.iter().filter(|r| r.form == form).count();
    let all = count(Form::Construct) == 1 && SHAPES.iter().all(|s| count(Form::Reads(s)) == s.count);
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
            match row.form {
                Form::Reads(shape) => call_stub(at, row.bytes, &far_jump(shape.stub as usize)),
                Form::Construct => {
                    let call = <&[u8; 5]>::try_from(row.bytes).map_err(|_| BAD_ROW)?;
                    CONSTRUCT.store(image_base + call_target(row.rva, row.bytes).ok_or(BAD_ROW)?, Ordering::Relaxed);
                    call_site(at, call, construct_meshlets_entry as *const () as usize)
                }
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
        return crate::audit::Audit::refused("geometry-reads", BAD_TABLE);
    };
    let names = REFUSALS;
    crate::audit::run("geometry-reads", &table, image, observed, &[SEAM], names, decode, |row| (row.rva, row.bytes.len(), true), shape)
}
