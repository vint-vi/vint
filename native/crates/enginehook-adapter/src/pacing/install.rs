//! Site rows and installation of the frame-cap seam: verify every row
//! against the loaded image first, then patch; no partial install.
//!
//! Forms (field `form` of a row):
//! - `cap-load`: `mov r32,[r64+0x210]` (`8b /r` with a disp32 ModRM, 6 bytes)
//!   becomes `mov r32,1000; nop` (`b8+r imm32 90`), same destination register.
//! - `guard-skip`: the 2-byte `je` that skips the settings read when the cap
//!   is zero becomes two NOPs (the row's window also holds the whole `call`
//!   after it, which is kept).

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::patch;

use super::{CEILING, SEAM};

const ROWS: &str = include_str!("../../sites/pacing.toml");

/// Rows the table must carry: three cap loads and one guard.
pub const ROW_COUNT: usize = 4;

const BAD_TABLE: Refusal = Refusal::new("frame-cap-site-table");
const BAD_IMAGE: Refusal = Refusal::new("frame-cap-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("frame-cap-site-row");
const BAD_BYTES: Refusal = Refusal::new("frame-cap-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("frame-cap-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The settings field both the limiter and the timestep read.
const CAP_FIELD: [u8; 4] = 0x210u32.to_le_bytes();

/// The two NOPs that replace the guard.
pub const GUARD_NOP: [u8; 2] = [0x90, 0x90];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Destination register number (0 = eax).
    CapLoad { reg: u8 },
    GuardSkip,
}

pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub form: Form,
}

/// Decodes `8b /r disp32(0x210)`: a 32-bit load from `[base+0x210]` with a
/// disp32 ModRM (mod = 10, rm != 100/SIB) and no REX. Returns the register.
fn decode_load(bytes: &[u8]) -> Option<u8> {
    let [0x8B, modrm, rest @ ..] = bytes else {
        return None;
    };
    if rest != CAP_FIELD || modrm >> 6 != 0b10 || modrm & 7 == 0b100 {
        return None;
    }
    Some((modrm >> 3) & 7)
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let form = match entry.fields.get("form").and_then(|field| field.as_str()) {
        Some("cap-load") => Form::CapLoad {
            reg: decode_load(&entry.bytes).ok_or(BAD_ROW)?,
        },
        Some("guard-skip") => {
            // `je rel8` followed by the whole `call rel32` after it.
            if entry.bytes.len() != 7 || entry.bytes[0] != 0x74 || entry.bytes[2] != 0xE8 {
                return Err(BAD_ROW);
            }
            Form::GuardSkip
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row {
        rva,
        bytes: &entry.bytes,
        form,
    })
}

/// The replacement bytes of a row (same length as the original `old`).
pub fn encode(form: Form, old: &[u8]) -> Vec<u8> {
    match form {
        Form::CapLoad { reg } => {
            let mut out = vec![0xB8 + reg];
            out.extend_from_slice(&CEILING.to_le_bytes());
            out.push(0x90);
            out
        }
        Form::GuardSkip => {
            let mut out = old.to_vec();
            out[..2].copy_from_slice(&GUARD_NOP);
            out
        }
    }
}

fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let loads = rows
        .iter()
        .filter(|row| matches!(row.form, Form::CapLoad { .. }))
        .count();
    let guards = rows.iter().filter(|row| row.form == Form::GuardSkip).count();
    if rows.len() == ROW_COUNT && loads == 3 && guards == 1 {
        Ok(())
    } else {
        Err(BAD_ROW)
    }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table. Every row is checked (table,
/// image, shape, bytes in memory) before the first byte is written; a patch
/// that fails after that puts back what was written.
pub fn install_table(
    table: &SiteTable,
    image_base: usize,
    observed: &ImageIdentity,
) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's
    // few bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let mut done: Vec<(usize, Vec<u8>, Vec<u8>)> = Vec::with_capacity(rows.len());
    for row in &rows {
        let at = image_base + row.rva;
        let new = encode(row.form, row.bytes);
        debug_assert_eq!(new.len(), row.bytes.len());
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        match unsafe { patch(at, row.bytes, &new) } {
            Ok(()) => done.push((at, row.bytes.to_vec(), new)),
            Err(_) => {
                for (at, old, new) in done.iter().rev() {
                    // SAFETY: the bytes this function wrote, put back.
                    let _ = unsafe { patch(*at, new, old) };
                }
                return Err(PATCH_FAILED);
            }
        }
    }
    enginehook_telemetry::count!(super::SITES_APPLIED, done.len() as u64);
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("pacing", BAD_TABLE);
    };
    crate::audit::run(
        "pacing",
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
