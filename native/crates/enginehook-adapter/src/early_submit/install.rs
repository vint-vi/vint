//! Site row and installation: the render thread's hand-on of a list.

use std::sync::atomic::Ordering::Relaxed;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{GROUP, HAND_ON, ON, PUT_AT, SEAM, SEND, SENT_AT, hand_on};

const ROWS: &str = include_str!("../../sites/early-submit.toml");

const BAD_TABLE: Refusal = Refusal::new("early-submit-site-table");
const BAD_IMAGE: Refusal = Refusal::new("early-submit-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("early-submit-site-row");
const BAD_BYTES: Refusal = Refusal::new("early-submit-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("early-submit-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The title's hand-on the call reaches.
    pub target_rva: usize,
    /// The title's send of the group.
    pub send_rva: usize,
    /// The render thread's group and its two counters.
    pub group_rva: usize,
    pub sent_offset: usize,
    pub put_offset: usize,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    if entry.fields.get("form").and_then(|f| f.as_str()) != Some("hand-on") {
        return Err(BAD_ROW);
    }
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW);
    let row = Row {
        rva,
        bytes: &entry.bytes,
        target_rva: int("target_rva")?,
        send_rva: int("send_rva")?,
        group_rva: int("group_rva")?,
        sent_offset: int("sent_offset")?,
        put_offset: int("put_offset")?,
    };
    // Two different aligned counters, and a send that is not the hand-on.
    let counters = row.sent_offset != row.put_offset && row.sent_offset % 4 == 0 && row.put_offset % 4 == 0 && row.group_rva % 8 == 0;
    if call_target(rva, row.bytes) == Some(row.target_rva) && counters && row.send_rva != row.target_rva && row.send_rva != 0 { Ok(row) } else { Err(BAD_ROW) }
}

fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    if rows.len() == 1 { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`. Called when the settings ask for it (`on`), and by
/// the measuring build without it: the hand-on is then passed on and traced.
pub fn install(image_base: usize, observed: &ImageIdentity, on: bool) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)?;
    ON.store(on, Relaxed);
    if on {
        tracing::info!("lists: a list the render thread hands on goes to the submit thread at once (early_submit = on)");
    }
    Ok(())
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    let row = &rows[0];
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, [(row.rva, row.bytes)], REFUSALS) }?;
    // The title's facts first: the redirected call never finds one unset.
    HAND_ON.store(image_base + row.target_rva, Relaxed);
    SEND.store(image_base + row.send_rva, Relaxed);
    GROUP.store(image_base + row.group_rva, Relaxed);
    SENT_AT.store(row.sent_offset, Relaxed);
    PUT_AT.store(row.put_offset, Relaxed);
    let call: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
    // SAFETY: bytes just compared with the image; the title has not started
    // (the patch writer refuses otherwise).
    unsafe { call_site(image_base + row.rva, call, hand_on as *const () as usize) }.map_err(|_| PATCH_FAILED)
}

/// Offline audit of the compiled-in row against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("early-submit", BAD_TABLE);
    };
    crate::audit::run(
        "early-submit",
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
