//! Site rows and installation of the texture detail: every row is compared
//! with the loaded image, and the compared rows must agree on where the title
//! keeps its factor, before the call is redirected.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{PAIR_AT, SCALE_AT, SEAM, scale};

const ROWS: &str = include_str!("../../sites/texture-detail.toml");

const BAD_TABLE: Refusal = Refusal::new("texture-detail-site-table");
const BAD_IMAGE: Refusal = Refusal::new("texture-detail-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("texture-detail-site-row");
const BAD_BYTES: Refusal = Refusal::new("texture-detail-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("texture-detail-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// What a row names, as an RVA.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The call to redirect, and the function it names.
    Call(usize),
    /// A store or a read of the factor's square.
    Square(usize),
    /// The store of the factor and its square together.
    Pair(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub what: What,
}

/// Where everything is, once the rows agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub call_rva: usize,
    pub scale_rva: usize,
    pub pair_rva: usize,
}

/// What the `rip`-relative operand closing the instruction at `rva` names.
fn global(rva: usize, bytes: &[u8], opcode: &[u8]) -> Option<usize> {
    let disp = i32::from_le_bytes(bytes.strip_prefix(opcode)?.try_into().ok()?);
    usize::try_from(i64::try_from(rva + bytes.len()).ok()? + i64::from(disp)).ok()
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let what = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("scale-call") => call_target(rva, bytes).map(What::Call),
        // vmulss xmm0, xmm0, xmm0; vmovss [rip+disp], xmm0
        Some("square-store") => global(rva, bytes, &[0xC5, 0xFA, 0x59, 0xC0, 0xC5, 0xFA, 0x11, 0x05]).map(What::Square),
        // vmulss xmm0, xmm0, [rip+disp]
        Some("square-read") => global(rva, bytes, &[0xC5, 0xFA, 0x59, 0x05]).map(What::Square),
        // vmovlps [rip+disp], xmm0
        Some("pair-store") => global(rva, bytes, &[0xC5, 0xF8, 0x13, 0x05]).map(What::Pair),
        _ => None,
    };
    Ok(Row { rva, bytes, what: what.ok_or(BAD_ROW)? })
}

/// One call, one store of the pair, and the square's store and read, all of
/// one and the same aligned pair.
pub fn plan(rows: &[Row<'_>]) -> Result<Plan, Refusal> {
    let (mut call, mut pair, mut squares) = (None, None, Vec::new());
    for row in rows {
        let doubled = match row.what {
            What::Call(target) => call.replace((row.rva, target)).is_some(),
            What::Pair(at) => pair.replace(at).is_some(),
            What::Square(at) => {
                squares.push(at);
                false
            }
        };
        if doubled {
            return Err(BAD_ROW);
        }
    }
    let ((call_rva, scale_rva), pair_rva) = (call.ok_or(BAD_ROW)?, pair.ok_or(BAD_ROW)?);
    if squares != [pair_rva + 4; 2] || !pair_rva.is_multiple_of(8) {
        return Err(BAD_ROW);
    }
    Ok(Plan { call_rva, scale_rva, pair_rva })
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
    let plan = plan(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let call = rows.iter().find(|row| row.rva == plan.call_rva).ok_or(BAD_ROW)?;
    let old: &[u8; 5] = call.bytes.try_into().map_err(|_| BAD_ROW)?;
    // Targets first: a redirected call never finds its original unset.
    SCALE_AT.store(image_base + plan.scale_rva, Ordering::Release);
    PAIR_AT.store(image_base + plan.pair_rva, Ordering::Release);
    // SAFETY: bytes just compared with the image: a direct call of a function
    // without arguments or result; the title has not started.
    unsafe { call_site(image_base + plan.call_rva, old, scale as *const () as usize) }.map_err(|_| PATCH_FAILED)?;
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("texture-detail", BAD_TABLE);
    };
    crate::audit::run(
        "texture-detail",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), matches!(row.what, What::Call(_))),
        |rows| plan(rows).map(|_| ()),
    )
}
