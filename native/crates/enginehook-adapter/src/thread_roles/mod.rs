//! Which title function runs each kind of thread (`measure/thread-roles`, the
//! measuring build only): the read-only facts the role scanner of
//! `enginehook_telemetry::roles` names threads by. Nothing is patched; the
//! rows (`sites/thread-roles.toml`) are verified against the loaded image, so
//! a wrong range stops the boot instead of naming the wrong thread.

use std::sync::OnceLock;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_telemetry::roles::{Entry, Facts, Role};

/// Seam name of the rows.
pub const SEAM: &str = "measure/thread-roles";

const ROWS: &str = include_str!("../../sites/thread-roles.toml");

const BAD_TABLE: Refusal = Refusal::new("thread-roles-site-table");
const BAD_IMAGE: Refusal = Refusal::new("thread-roles-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("thread-roles-site-row");
const BAD_BYTES: Refusal = Refusal::new("thread-roles-site-bytes");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `mov [rcx+disp32], eax`.
const STORE: [u8; 2] = [0x89, 0x81];

static FACTS: OnceLock<Facts> = OnceLock::new();

/// The verified facts, as addresses in the loaded image (`title` is left to
/// the caller). `None` before [`install`].
pub fn facts() -> Option<&'static Facts> {
    FACTS.get()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row<'a> {
    /// The function at `rva..end` runs the threads of `role`.
    Entry { rva: usize, end: usize, role: Role, bytes: &'a [u8] },
    /// The job worker stores its queue id at `offset` in thread-local `slot`.
    QueueId { rva: usize, slot: usize, offset: usize, bytes: &'a [u8] },
}

impl Row<'_> {
    fn span(&self) -> (usize, &[u8]) {
        match self {
            Row::Entry { rva, bytes, .. } | Row::QueueId { rva, bytes, .. } => (*rva, bytes),
        }
    }
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let text = |key: &str| entry.fields.get(key).and_then(|f| f.as_str()).ok_or(BAD_ROW);
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW);
    match text("form")? {
        "thread-entry" => {
            let (end, role) = (int("end_rva")?, Role::from_name(text("role")?).ok_or(BAD_ROW)?);
            if end < rva + bytes.len() {
                return Err(BAD_ROW);
            }
            Ok(Row::Entry { rva, end, role, bytes })
        }
        "queue-id-store" => {
            let (slot, offset) = (int("tls_slot")?, int("tls_offset")?);
            let stored = bytes.strip_prefix(&STORE).and_then(|d| Some(u32::from_le_bytes(d.try_into().ok()?) as usize));
            if stored != Some(offset) {
                return Err(BAD_ROW);
            }
            Ok(Row::QueueId { rva, slot, offset, bytes })
        }
        _ => Err(BAD_ROW),
    }
}

/// One queue id, every frame-thread role, and no overlap between entries.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let mut spans: Vec<(usize, usize, Role)> = rows
        .iter()
        .filter_map(|row| match row {
            Row::Entry { rva, end, role, .. } => Some((*rva, *end, *role)),
            Row::QueueId { .. } => None,
        })
        .collect();
    spans.sort_by_key(|(rva, ..)| *rva);
    let has = |role| spans.iter().any(|(.., of)| *of == role);
    let whole = rows.len() - spans.len() == 1
        && spans.windows(2).all(|pair| pair[0].1 <= pair[1].0)
        && [Role::Render, Role::Submit, Role::Record, Role::Placement, Role::Jobs0, Role::Audio].into_iter().all(has);
    if whole { Ok(()) } else { Err(BAD_ROW) }
}

/// Verifies the rows on the image loaded at `image_base` and publishes them.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let rows: Vec<Row<'_>> = install::rows(&table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| row.span()), REFUSALS) }?;
    let mut facts = place(&rows, image_base);
    // The row holds the title's own entry, 0; a thread's array has the title's
    // block at the entry the system gave its image.
    if let Some(slot) = enginehook_seam::title_tls::slot() {
        facts.queue_id.0 += slot;
    }
    let _ = FACTS.set(facts);
    Ok(())
}

/// The rows as addresses of the image at `base`.
pub fn place(rows: &[Row<'_>], base: usize) -> Facts {
    let mut facts = Facts::default();
    for row in rows {
        match *row {
            Row::Entry { rva, end, role, .. } => facts.entries.push(Entry { begin: base + rva, end: base + end, role }),
            Row::QueueId { slot, offset, .. } => facts.queue_id = (slot, offset),
        }
    }
    facts
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("thread-roles", BAD_TABLE);
    };
    crate::audit::run(
        "thread-roles",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.span().0, row.span().1.len(), false),
        shape,
    )
}

#[cfg(test)]
mod tests;
