//! Site rows and installation of the file handle block seam: both calls and
//! the instructions that load their arguments are verified against the
//! loaded image first, then the two calls are redirected; no partial install.
//!
//! Forms: `take-call` (the create's `call rel32`, with the `mov edx, imm32`
//! of the block size at `size_rva`) and `give-call` (the close's
//! `call rel32`). Both name the `lea rcx, [rip+rel32]` that loads the list
//! record (`list_lea_rva`), whose target must be `list_rva`.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::call_site;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::{SEAM, Shape, give_block, set_shape, take_block};

const ROWS: &str = include_str!("../../sites/file-handles.toml");

const BAD_TABLE: Refusal = Refusal::new("file-handle-block-site-table");
const BAD_IMAGE: Refusal = Refusal::new("file-handle-block-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("file-handle-block-site-row");
const BAD_BYTES: Refusal = Refusal::new("file-handle-block-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("file-handle-block-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `lea rcx, [rip+rel32]`: the opcode bytes.
const LEA_RCX: [u8; 3] = [0x48, 0x8D, 0x0D];
/// `mov edx, imm32`: the opcode byte.
const MOV_EDX: u8 = 0xBA;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Form {
    /// The create's call; `size_rva` and `size` are its block size operand.
    Take { size_rva: usize, size: usize },
    /// The close's call.
    Give,
}

pub(super) struct Row<'a> {
    pub(super) rva: usize,
    pub(super) bytes: &'a [u8],
    pub(super) form: Form,
    /// The list record both calls pass in rcx.
    pub(super) list_rva: usize,
    /// The `lea rcx` that loads it before the call.
    pub(super) list_lea_rva: usize,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    if bytes.len() != 5 || bytes[0] != 0xE8 {
        return Err(BAD_ROW);
    }
    let field = |key: &str| entry.fields.get(key);
    let int = |key: &str| field(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok());
    let list_rva = int("list_rva").ok_or(BAD_ROW)?;
    let list_lea_rva = int("list_lea_rva").ok_or(BAD_ROW)?;
    let form = match field("form").and_then(|f| f.as_str()) {
        Some("take-call") => {
            let size = int("element_size").filter(|&size| size != 0).ok_or(BAD_ROW)?;
            Form::Take { size_rva: int("size_rva").ok_or(BAD_ROW)?, size }
        }
        Some("give-call") => Form::Give,
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, form, list_rva, list_lea_rva })
}

/// The RVA a 7-byte `lea rcx, [rip+rel32]` at `rva` reaches.
pub(super) fn lea_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    let (op, rel) = bytes.split_at_checked(3)?;
    if op != LEA_RCX {
        return None;
    }
    let rel: [u8; 4] = rel.try_into().ok()?;
    usize::try_from(rva as i64 + 7 + i64::from(i32::from_le_bytes(rel))).ok()
}

/// The immediate of a 5-byte `mov edx, imm32`.
pub(super) fn mov_edx(bytes: &[u8]) -> Option<usize> {
    let (op, imm) = bytes.split_first()?;
    if *op != MOV_EDX {
        return None;
    }
    let imm: [u8; 4] = imm.try_into().ok()?;
    usize::try_from(u32::from_le_bytes(imm)).ok()
}

/// One take and one give, on the same list; returns `(take, give)` indices.
fn pair(rows: &[Row<'_>]) -> Result<(usize, usize), Refusal> {
    let take = rows.iter().position(|row| matches!(row.form, Form::Take { .. })).ok_or(BAD_ROW)?;
    let give = rows.iter().position(|row| row.form == Form::Give).ok_or(BAD_ROW)?;
    if rows.len() != 2 || rows[take].list_rva != rows[give].list_rva {
        return Err(BAD_ROW);
    }
    Ok((take, give))
}

pub(super) fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    pair(rows).map(|_| ())
}

/// Checks the row's call and its argument instructions in `image`.
fn verify_live(row: &Row<'_>, image: impl Fn(usize, usize) -> Option<Vec<u8>>) -> Result<(), Refusal> {
    if image(row.rva, row.bytes.len()).as_deref() != Some(row.bytes) {
        return Err(BAD_BYTES);
    }
    let lea = image(row.list_lea_rva, 7).ok_or(BAD_BYTES)?;
    if lea_target(row.list_lea_rva, &lea) != Some(row.list_rva) {
        return Err(BAD_BYTES);
    }
    if let Form::Take { size_rva, size } = row.form {
        let mov = image(size_rva, 5).ok_or(BAD_BYTES)?;
        if mov_edx(&mov) != Some(size) {
            return Err(BAD_BYTES);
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
    let (take, give) = pair(&rows)?;
    for row in &rows {
        verify_live(row, |rva, len| {
            // SAFETY: a caller-supplied loaded image; the span is a verified
            // row or one of its argument instructions inside it.
            Some(unsafe { std::slice::from_raw_parts((image_base + rva) as *const u8, len) }.to_vec())
        })?;
    }
    let Form::Take { size, .. } = rows[take].form else {
        return Err(BAD_ROW);
    };
    set_shape(Shape { list: image_base + rows[take].list_rva, size });
    let take_old: &[u8; 5] = rows[take].bytes.try_into().map_err(|_| BAD_ROW)?;
    let give_old: &[u8; 5] = rows[give].bytes.try_into().map_err(|_| BAD_ROW)?;
    let take_at = image_base + rows[take].rva;
    // SAFETY: bytes just compared with the image; the title has not started
    // (the patch writer refuses otherwise).
    unsafe { call_site(take_at, take_old, take_block as *const () as usize) }.map_err(|_| PATCH_FAILED)?;
    // SAFETY: as above.
    if unsafe { call_site(image_base + rows[give].rva, give_old, give_block as *const () as usize) }.is_err() {
        // SAFETY: the call this function just redirected, put back.
        unsafe { restore(take_at, take_old) };
        return Err(PATCH_FAILED);
    }
    tracing::info!(
        block_bytes = size,
        "title buffered file handles: one native CPU block per handle, taken at the title's handle create and freed at its close"
    );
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
        return crate::audit::Audit::refused("file-handles", BAD_TABLE);
    };
    let live_ok = |row: &Row<'_>| verify_live(row, |rva, len| image.get(rva..rva + len).map(<[u8]>::to_vec)).is_ok();
    crate::audit::run(
        "file-handles",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        |entry| {
            let row = decode(entry)?;
            if live_ok(&row) { Ok(row) } else { Err(BAD_BYTES) }
        },
        |row| (row.rva, row.bytes.len(), true),
        shape,
    )
}
