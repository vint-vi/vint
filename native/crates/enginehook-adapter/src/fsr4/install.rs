//! Site rows and installation of the FSR 4 seam: every row is verified
//! against the loaded image first, then the pick is detoured, the
//! render scale is loaded from the taken choice, the frame's jitter is asked of
//! the SDK and the four import thunks jump to the hooks.
//!
//! - `technique-pick`: 11 bytes (`sub rsp,28h; cmp byte [rip],0`); `answer`
//!   must be 7 (the FidelityFX technique).
//! - `render-scale`: the 22-byte scale choice ([`super::decode::is_scale_choice`]).
//! - `jitter-sequence`: the 16-byte choice between the title's own jitter
//!   sequence and the SDK's ([`super::decode::is_sequence_choice`]).
//! - `import-thunk`: a 6-byte `jmp [rip]` whose target is `slot_rva`;
//!   `import` names which of the four entries it reaches.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{detour, jump_stub, patch};

use crate::cpu_heaps::far_jump;

use super::decode::{PICK_RIP, is_scale_choice, is_sequence_choice, scale_code, sdk_sequence, thunk_slot};
use super::hooks::ORIGINAL_PICK;
use super::{SCALE, SEAM, create_context, destroy_context, dispatch, pick, query};

const ROWS: &str = include_str!("../../sites/fsr4.toml");

const BAD_TABLE: Refusal = Refusal::new("fsr4-site-table");
const BAD_IMAGE: Refusal = Refusal::new("fsr4-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("fsr4-site-row");
const BAD_BYTES: Refusal = Refusal::new("fsr4-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("fsr4-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The title's FidelityFX technique type.
pub const FIDELITYFX_TECHNIQUE: u32 = 7;
/// The four imports, in the order of [`Row::Thunk::entry`].
pub const IMPORTS: [&str; 4] = ["ffxCreateContext", "ffxDestroyContext", "ffxDispatch", "ffxQuery"];

pub enum Row<'a> {
    Pick { rva: usize, bytes: &'a [u8] },
    Scale { rva: usize, bytes: &'a [u8] },
    Jitter { rva: usize, bytes: &'a [u8] },
    Thunk { rva: usize, bytes: &'a [u8], entry: usize },
}

impl Row<'_> {
    pub fn span(&self) -> (usize, &[u8]) {
        match self {
            Row::Pick { rva, bytes } | Row::Scale { rva, bytes } | Row::Jitter { rva, bytes } | Row::Thunk { rva, bytes, .. } => (*rva, bytes),
        }
    }
}

fn int(entry: &SiteEntry, key: &str) -> Result<i64, Refusal> {
    entry.fields.get(key).and_then(|f| f.as_int()).ok_or(BAD_ROW)
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("technique-pick") => {
            if bytes.len() != 11 || bytes[..6] != [0x48, 0x83, 0xEC, 0x28, 0x80, 0x3D] || int(entry, "answer")? != i64::from(FIDELITYFX_TECHNIQUE) {
                return Err(BAD_ROW);
            }
            Ok(Row::Pick { rva, bytes })
        }
        Some("render-scale") if is_scale_choice(bytes) => Ok(Row::Scale { rva, bytes }),
        Some("jitter-sequence") if is_sequence_choice(bytes) => Ok(Row::Jitter { rva, bytes }),
        Some("import-thunk") => {
            let slot = usize::try_from(int(entry, "slot_rva")?).map_err(|_| BAD_ROW)?;
            let import = entry.fields.get("import").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
            let entry_index = IMPORTS.iter().position(|name| *name == import).ok_or(BAD_ROW)?;
            if thunk_slot(rva, bytes) != Some(slot) {
                return Err(BAD_ROW);
            }
            Ok(Row::Thunk { rva, bytes, entry: entry_index })
        }
        _ => Err(BAD_ROW),
    }
}

/// One pick, one scale, one jitter choice and each of the four imports exactly once.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let picks = rows.iter().filter(|r| matches!(r, Row::Pick { .. })).count();
    let scales = rows.iter().filter(|r| matches!(r, Row::Scale { .. })).count();
    let jitters = rows.iter().filter(|r| matches!(r, Row::Jitter { .. })).count();
    let mut imports = [0usize; 4];
    for row in rows {
        if let Row::Thunk { entry, .. } = row {
            imports[*entry] += 1;
        }
    }
    if (picks, scales, jitters, imports) == (1, 1, 1, [1; 4]) { Ok(()) } else { Err(BAD_ROW) }
}

fn hook(entry: usize) -> usize {
    match entry {
        0 => create_context as *const () as usize,
        1 => destroy_context as *const () as usize,
        2 => dispatch as *const () as usize,
        _ => query as *const () as usize,
    }
}

/// Installs the seam on the image at `image_base`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| row.span()), REFUSALS) }?;
    for row in &rows {
        // SAFETY: bytes just compared with the image; the title has not started (the
        // patch writer refuses otherwise); whole instructions no branch enters but at
        // their first (contract).
        unsafe {
            match row {
                Row::Pick { rva, bytes } => detour(image_base + rva, bytes, &[PICK_RIP], pick as *const () as usize, &ORIGINAL_PICK).map_err(|_| ()),
                Row::Scale { rva, bytes } => patch(image_base + rva, bytes, &scale_code(SCALE.as_ptr() as usize, bytes.len())).map_err(|_| ()),
                Row::Jitter { rva, bytes } => patch(image_base + rva, bytes, &sdk_sequence(bytes)).map_err(|_| ()),
                Row::Thunk { rva, bytes, entry } => {
                    jump_stub(image_base + rva, bytes, &far_jump(hook(*entry))).map(|_| ()).map_err(|_| ())
                }
            }
        }
        .map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("fsr4", BAD_TABLE);
    };
    crate::audit::run(
        "fsr4",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| {
            let (rva, bytes) = row.span();
            (rva, bytes.len(), true)
        },
        shape,
    )
}

/// The compiled-in rows (tests).
#[cfg(test)]
pub(super) fn rows_text() -> &'static str {
    ROWS
}
