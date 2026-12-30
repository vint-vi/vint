//! Site rows and installation of the loading-screen seam: the rows are
//! verified against the loaded image first, then the calls are redirected.
//!
//! Form `call-redirect`: each 5-byte `call rel32` goes to [`set_context`];
//! field `setter_rva` names the engine function the calls reach and must
//! equal every call's own target decoded from its bytes.

use enginehook_contract::refusal::Refusal;
pub use enginehook_seam::call_target;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::call_site;

use super::{SEAM, set_context, set_setter};

const ROWS: &str = include_str!("../../sites/loading-screens.toml");

const BAD_TABLE: Refusal = Refusal::new("loading-screens-site-table");
const BAD_IMAGE: Refusal = Refusal::new("loading-screens-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("loading-screens-site-row");
const BAD_BYTES: Refusal = Refusal::new("loading-screens-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("loading-screens-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The setter's callers: every one of them.
pub const CALLERS: usize = 4;

pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The engine function the call reaches (RVA).
    pub setter_rva: usize,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let field = |key: &str| entry.fields.get(key);
    if field("form").and_then(|f| f.as_str()) != Some("call-redirect") {
        return Err(BAD_ROW);
    }
    let setter_rva = field("setter_rva")
        .and_then(|f| f.as_int())
        .and_then(|v| usize::try_from(v).ok())
        .ok_or(BAD_ROW)?;
    if entry.bytes.len() != 5 || call_target(rva, &entry.bytes) != Some(setter_rva) {
        return Err(BAD_ROW);
    }
    Ok(Row { rva, bytes: &entry.bytes, setter_rva })
}

/// Every caller, all to one setter.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let one_setter = rows.windows(2).all(|pair| pair[0].setter_rva == pair[1].setter_rva);
    if rows.len() == CALLERS && one_setter { Ok(()) } else { Err(BAD_ROW) }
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
    set_setter(image_base + rows[0].setter_rva);
    for (index, row) in rows.iter().enumerate() {
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        if unsafe { call_site(image_base + row.rva, old, set_context as *const () as usize) }.is_err() {
            for done in rows[..index].iter().rev() {
                // SAFETY: a call this function redirected, put back.
                unsafe { restore(image_base + done.rva, done.bytes) };
            }
            return Err(PATCH_FAILED);
        }
    }
    Ok(())
}

/// Puts `old` back over the bytes a failed install already wrote at `at`.
///
/// # Safety
/// `at` is a site this install wrote, `old.len()` bytes of mapped code.
unsafe fn restore(at: usize, old: &[u8]) {
    // SAFETY: by this function's contract.
    let written = unsafe { std::slice::from_raw_parts(at as *const u8, old.len()) }.to_vec();
    // SAFETY: the bytes just read, replaced by the row's own.
    let _ = unsafe { enginehook_seam::patch(at, &written, old) };
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("loading-screens", BAD_TABLE);
    };
    crate::audit::run(
        "loading-screens",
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
