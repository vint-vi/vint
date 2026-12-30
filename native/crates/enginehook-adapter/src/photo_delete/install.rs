//! Site rows and installation of the photo deletion seam: every row is
//! compared with the loaded image before the first write.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};
use serde::Deserialize;

use super::{CALLERS, Callers, FRAMES, Frame, QUEUE, SEAM, queue_delete};

const ROWS: &str = include_str!("../../sites/photo-delete.toml");
const WHO: &str = include_str!("../../sites/photo-delete-callers.toml");

const BAD_TABLE: Refusal = Refusal::new("photo-delete-site-table");
const BAD_IMAGE: Refusal = Refusal::new("photo-delete-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("photo-delete-site-row");
const BAD_BYTES: Refusal = Refusal::new("photo-delete-site-bytes");
const BAD_CALLERS: Refusal = Refusal::new("photo-delete-callers");
const PATCH_FAILED: Refusal = Refusal::new("photo-delete-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The rows, in the order of the two calls.
const NAMES: [&str; 2] = ["first_save", "second_save"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCallers {
    stack: RawStack,
    frame: Vec<RawFrame>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStack {
    entries: usize,
    depth: usize,
    beyond: usize,
    limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFrame {
    script: u32,
    function: u32,
}

/// The list of script calls and the player's ones, from `text`.
pub(super) fn callers(text: &str) -> Result<Callers, Refusal> {
    let raw: RawCallers = toml::from_str(text).map_err(|_| BAD_CALLERS)?;
    let frames: Vec<Frame> = raw.frame.iter().map(|f| Frame { script: f.script, function: f.function }).collect();
    let player: [Frame; FRAMES] = frames.try_into().map_err(|_| BAD_CALLERS)?;
    let RawStack { entries, depth, beyond, limit } = raw.stack;
    // The list ends where its counts begin; a frame of no program tells nothing.
    let whole = limit >= FRAMES && entries + 8 * limit <= depth && depth + 4 == beyond;
    if !whole || player.iter().any(|frame| frame.script == 0) {
        return Err(BAD_CALLERS);
    }
    Ok(Callers { entries, depth, beyond, limit, player })
}

pub struct Row<'a> {
    pub(super) name: &'a str,
    pub(super) rva: usize,
    pub(super) bytes: &'a [u8],
    /// The function the call names (RVA).
    pub(super) target: usize,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let stated = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok());
    let target = call_target(rva, &entry.bytes).ok_or(BAD_ROW)?;
    if entry.fields.get("form").and_then(|f| f.as_str()) != Some("call-redirect") || stated != Some(target) {
        return Err(BAD_ROW);
    }
    Ok(Row { name: &entry.name, rva, bytes: &entry.bytes, target })
}

/// The two calls, in their order, of one function.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let named = rows.len() == NAMES.len() && rows.iter().zip(NAMES).all(|(row, name)| row.name == name);
    if named && rows[0].target == rows[1].target { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, WHO, image_base, observed)
}

/// [`install`] over a given table and list of callers: every check before the
/// first write.
pub(super) fn install_table(table: &SiteTable, who: &str, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    let callers = callers(who)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // Before the patch: the hook never finds them unset.
    if CALLERS.set(callers).is_err() {
        return Err(PATCH_FAILED);
    }
    QUEUE.store(image_base + rows[0].target, Ordering::Release);
    for row in &rows {
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: the call just compared; the hook has the signature of the
        // function it names; the title has not started (the patch writer
        // refuses otherwise).
        unsafe { call_site(image_base + row.rva, old, queue_delete as *const () as usize) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("photo-delete", BAD_TABLE);
    };
    crate::audit::run(
        "photo-delete",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        |rows| shape(rows).and_then(|()| callers(WHO).map(drop)),
    )
}
