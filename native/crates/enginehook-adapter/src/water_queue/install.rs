//! Site rows and installation: the function that writes the title's async
//! mask, and the own test of each moved pass, which names its bit.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::patch;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::SEAM;

const ROWS: &str = include_str!("../../sites/water-queue.toml");

const BAD_TABLE: Refusal = Refusal::new("water-queue-site-table");
const BAD_IMAGE: Refusal = Refusal::new("water-queue-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("water-queue-site-row");
const BAD_BYTES: Refusal = Refusal::new("water-queue-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("water-queue-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `mov eax, imm32; mov [rip+d32], eax; mov [rip+d32], eax; ret`.
const MASK_LEN: usize = 18;
/// `mov ecx, imm32; jmp rel32`.
const PASS_LEN: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The mask the title writes to its two words.
    Mask(u32),
    /// The bit one moved pass asks for. Compared only.
    Pass(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
}

fn word(bytes: &[u8], at: usize) -> Option<[u8; 4]> {
    bytes.get(at..at + 4)?.try_into().ok()
}

/// The address the 32-bit displacement at `at` names; its instruction ends
/// with it.
fn reached(rva: usize, bytes: &[u8], at: usize) -> Option<usize> {
    let displacement = i32::from_le_bytes(word(bytes, at)?);
    usize::try_from((rva + at + 4) as i64 + i64::from(displacement)).ok()
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let int = |key: &str| {
        let value = entry.fields.get(key).and_then(|f| f.as_int());
        value.and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
    };
    let value = |at| word(bytes, at).map(u32::from_le_bytes).ok_or(BAD_ROW);
    let (form, named) = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("mask") => {
            let shaped = bytes.len() == MASK_LEN
                && bytes[0] == 0xB8
                && bytes[5..7] == [0x89, 0x05]
                && bytes[11..13] == [0x89, 0x05]
                && bytes[17] == 0xC3
                && reached(rva, bytes, 7) == Some(int("low_rva")?)
                && reached(rva, bytes, 13) == Some(int("high_rva")?);
            (shaped.then_some(Form::Mask(value(1)?)), int("mask")?)
        }
        Some("pass") => {
            let shaped = bytes.len() == PASS_LEN
                && bytes[0] == 0xB9
                && bytes[5] == 0xE9
                && reached(rva, bytes, 6) == Some(int("gate_rva")?);
            (shaped.then_some(Form::Pass(value(1)?)), int("pass")?)
        }
        _ => return Err(BAD_ROW),
    };
    let form = form.ok_or(BAD_ROW)?;
    let (Form::Mask(found) | Form::Pass(found)) = form;
    if found as usize != named {
        return Err(BAD_ROW);
    }
    Ok(Row { form, rva, bytes })
}

/// The passes the table moves: water lighting and particle pre-render.
const PASSES: usize = 2;

/// The mask function's row and the mask it writes from now on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan<'a> {
    pub site: Row<'a>,
    pub mask: u32,
}

impl Plan<'_> {
    /// The function with the new mask; nothing else of it changes.
    pub fn code(&self) -> Vec<u8> {
        let mut code = self.site.bytes.to_vec();
        code[1..5].copy_from_slice(&self.mask.to_le_bytes());
        code
    }
}

/// One mask row and one row a pass, each pass one bit of its own that the
/// mask has.
pub fn plan<'a>(rows: &[Row<'a>]) -> Result<Plan<'a>, Refusal> {
    let mut found = None;
    let (mut passes, mut count) = (0, 0);
    for row in rows {
        match row.form {
            Form::Mask(mask) if found.is_none() => found = Some((*row, mask)),
            Form::Pass(bit) if bit.is_power_of_two() && passes & bit == 0 => {
                passes |= bit;
                count += 1;
            }
            _ => return Err(BAD_ROW),
        }
    }
    let (site, mask) = found.ok_or(BAD_ROW)?;
    if count != PASSES || mask & passes != passes {
        return Err(BAD_ROW);
    }
    Ok(Plan { site, mask: mask & !passes })
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table: every check before the write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    let plan = plan(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // SAFETY: bytes just compared with the image; the title has not started
    // (the patch writer refuses otherwise).
    unsafe { patch(image_base + plan.site.rva, plan.site.bytes, &plan.code()) }.map_err(|_| PATCH_FAILED)?;
    tracing::info!(
        mask = format_args!("{:#x}", plan.mask),
        "water-queue: water lighting (workaround for a hang of unknown cause) and \
         particle pre-render on the graphics queue"
    );
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("water-queue", BAD_TABLE);
    };
    crate::audit::run(
        "water-queue",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), matches!(row.form, Form::Mask(_))),
        |rows| plan(rows).map(|_| ()),
    )
}
