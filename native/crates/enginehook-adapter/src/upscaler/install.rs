//! Site rows and installation of the upscaler choice: every row is verified
//! against the loaded image first, then the frame call is redirected and the
//! size callback detoured.
//!
//! - `frame-call`: a 5-byte `call rel32` to `target_rva`.
//! - `reset-request`: `mov byte [rip+d32], 1; ret`, compared only.
//! - `reset-sizes`: `push rsi; sub rsp, imm32`.
//! - `reset-callbacks`: the tick's callback loop, whole; its two rip operands
//!   are the list ([`Callbacks`]). It becomes a call of [`reset_callbacks`].

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target, detour, patch};

use super::hooks::{FRAME, ORIGINAL_SIZES, REQUEST, render_frame, reset_sizes};
use super::reset::{Callbacks, reset_callbacks, set_callbacks};
use super::{Choice, SEAM, take};

const ROWS: &str = include_str!("../../sites/upscaler.toml");

const BAD_TABLE: Refusal = Refusal::new("upscaler-site-table");
const BAD_IMAGE: Refusal = Refusal::new("upscaler-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("upscaler-site-row");
const BAD_BYTES: Refusal = Refusal::new("upscaler-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("upscaler-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The callback loop but for the two rip operands at [`COUNT_AT`] and
/// [`ENTRIES_AT`]: `movsxd r14, [rip+d32]; test r14, r14; jle +1Fh; shl r14,
/// 5; xor r15d, r15d; lea r12, [rip+d32]; lea rcx, [r15+r12+8]; call
/// [rcx+18h]; add r15, 20h; cmp r14, r15; jne -11h`.
const LOOP: [u8; 43] = [
    0x4C, 0x63, 0x35, 0, 0, 0, 0, 0x4D, 0x85, 0xF6, 0x7E, 0x1F, 0x49, 0xC1, 0xE6, 0x05, 0x45, 0x31, 0xFF, 0x4C, 0x8D, 0x25, 0, 0,
    0, 0, 0x4B, 0x8D, 0x4C, 0x27, 0x08, 0xFF, 0x51, 0x18, 0x49, 0x83, 0xC7, 0x20, 0x4D, 0x39, 0xFE, 0x75, 0xEF,
];
const COUNT_AT: usize = 3;
const ENTRIES_AT: usize = 22;

/// The list the loop at `rva` walks (addresses relative to the image).
fn callbacks_of(rva: usize, bytes: &[u8]) -> Option<Callbacks> {
    let mut shape: [u8; LOOP.len()] = bytes.try_into().ok()?;
    let mut operand = |at: usize| {
        let disp = i32::from_le_bytes(shape[at..at + 4].try_into().ok()?);
        shape[at..at + 4].fill(0);
        usize::try_from((rva + at + 4) as i64 + i64::from(disp)).ok()
    };
    let list = Callbacks { count: operand(COUNT_AT)?, entries: operand(ENTRIES_AT)? };
    (shape == LOOP).then_some(list)
}

/// `mov rax, hook; call rax` and no-ops over the loop. `rax` is written
/// before it is read after the loop.
pub(super) fn loop_call(hook: usize) -> [u8; LOOP.len()] {
    let mut new = [0x90; LOOP.len()];
    new[..2].copy_from_slice(&[0x48, 0xB8]);
    new[2..10].copy_from_slice(&hook.to_le_bytes());
    new[10..12].copy_from_slice(&[0xFF, 0xD0]);
    new
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row<'a> {
    Frame { rva: usize, bytes: &'a [u8; 5], target_rva: usize },
    Request { rva: usize, bytes: &'a [u8] },
    Sizes { rva: usize, bytes: &'a [u8] },
    Callbacks { rva: usize, bytes: &'a [u8], list: Callbacks },
}

impl Row<'_> {
    fn site(&self) -> (usize, &[u8]) {
        match self {
            Row::Frame { rva, bytes, .. } => (*rva, &bytes[..]),
            Row::Request { rva, bytes } | Row::Sizes { rva, bytes } | Row::Callbacks { rva, bytes, .. } => (*rva, bytes),
        }
    }
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    match (entry.fields.get("form").and_then(|f| f.as_str()), bytes) {
        (Some("frame-call"), _) => {
            let target = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok());
            let bytes: &[u8; 5] = bytes.try_into().map_err(|_| BAD_ROW)?;
            let target_rva = call_target(rva, bytes).filter(|found| Some(*found) == target).ok_or(BAD_ROW)?;
            Ok(Row::Frame { rva, bytes, target_rva })
        }
        (Some("reset-request"), [0xC6, 0x05, _, _, _, _, 1, 0xC3]) => Ok(Row::Request { rva, bytes }),
        (Some("reset-sizes"), [0x56, 0x48, 0x81, 0xEC, _, _, _, _]) => Ok(Row::Sizes { rva, bytes }),
        (Some("reset-callbacks"), _) => {
            Ok(Row::Callbacks { rva, bytes, list: callbacks_of(rva, bytes).ok_or(BAD_ROW)? })
        }
        _ => Err(BAD_ROW),
    }
}

/// One row of each form.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let count = |f: fn(&Row<'_>) -> bool| rows.iter().filter(|r| f(r)).count();
    let counts = (
        count(|r| matches!(r, Row::Frame { .. })),
        count(|r| matches!(r, Row::Request { .. })),
        count(|r| matches!(r, Row::Sizes { .. })),
        count(|r| matches!(r, Row::Callbacks { .. })),
    );
    if counts == (1, 1, 1, 1) { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image at `image_base` and takes the boot's choice.
pub fn install(image_base: usize, observed: &ImageIdentity, choice: Choice) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)?;
    take(choice).map(|_| ())
}

/// The rows of [`install`] over a given table: every check before the first
/// write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| row.site()), REFUSALS) }?;
    for row in &rows {
        // SAFETY: bytes just compared with the image; the title has not
        // started (the writers refuse otherwise); the displaced bytes are
        // whole instructions with no rip operand; each hook has its
        // function's signature.
        match *row {
            Row::Frame { rva, bytes, target_rva } => {
                FRAME.store(image_base + target_rva, Ordering::Release);
                unsafe { call_site(image_base + rva, bytes, render_frame as *const () as usize) }
            }
            Row::Request { rva, .. } => {
                REQUEST.store(image_base + rva, Ordering::Release);
                Ok(())
            }
            Row::Sizes { rva, bytes } => unsafe {
                detour(image_base + rva, bytes, &[], reset_sizes as *const () as usize, &ORIGINAL_SIZES)
            },
            Row::Callbacks { rva, bytes, list } => {
                set_callbacks(Callbacks { entries: image_base + list.entries, count: image_base + list.count });
                // SAFETY: also: only the loop's own branch enters the span.
                unsafe { patch(image_base + rva, bytes, &loop_call(reset_callbacks as *const () as usize)) }
            }
        }
        .map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("upscaler", BAD_TABLE);
    };
    crate::audit::run(
        "upscaler",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| {
            let (rva, bytes) = row.site();
            (rva, bytes.len(), !matches!(row, Row::Request { .. }))
        },
        shape,
    )
}

/// The compiled-in rows (tests).
#[cfg(test)]
pub(super) fn rows_text() -> &'static str {
    ROWS
}
