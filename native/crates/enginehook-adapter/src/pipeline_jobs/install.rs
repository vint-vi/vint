//! Site rows and installation: the create's record, its post and its end.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{SEAM, records, threads};

const ROWS: &str = include_str!("../../sites/pipeline-jobs.toml");

const BAD_TABLE: Refusal = Refusal::new("pipeline-jobs-site-table");
const BAD_IMAGE: Refusal = Refusal::new("pipeline-jobs-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("pipeline-jobs-site-row");
const BAD_BYTES: Refusal = Refusal::new("pipeline-jobs-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("pipeline-jobs-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `call rel32`, `lock xadd [rip+rel32], eax` and `mov rcx, [rip+rel32]`: the
/// title's own uses of its thread function, the count and the event, up to
/// their operand.
pub const CALL_OP: [u8; 1] = [0xE8];
pub const COUNT_OP: [u8; 4] = [0xF0, 0x0F, 0xC1, 0x05];
pub const EVENT_OP: [u8; 3] = [0x48, 0x8B, 0x0D];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The title's call of its thread function.
    Take { thread_call: usize },
    Post,
    /// The title's uses of the count and of the drain's event.
    Give { count: usize, event: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The title's function the call reaches.
    pub target: usize,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let field = |name: &str| {
        let value = entry.fields.get(name).and_then(|f| f.as_int());
        value.and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
    };
    let target = field("target_rva")?;
    if call_target(rva, &entry.bytes) != Some(target) {
        return Err(BAD_ROW);
    }
    let form = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("take") => Form::Take { thread_call: field("thread_call_rva")? },
        Some("post") => Form::Post,
        Some("give") => Form::Give { count: field("count_rva")?, event: field("event_rva")? },
        _ => return Err(BAD_ROW),
    };
    Ok(Row { form, rva, bytes: &entry.bytes, target })
}

/// One take, one post, one give.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let one = |want: fn(&Form) -> bool| rows.iter().filter(|r| want(&r.form)).count() == 1;
    let whole = rows.len() == 3
        && one(|f| matches!(f, Form::Take { .. }))
        && one(|f| *f == Form::Post)
        && one(|f| matches!(f, Form::Give { .. }));
    if whole { Ok(()) } else { Err(BAD_ROW) }
}

/// The RVA the rip-relative operand behind `op` reaches, for the instruction
/// `op rel32` at `rva` of the image at `base`.
///
/// # Safety
/// `base` is a loaded image that spans the instruction.
unsafe fn operand(base: usize, rva: usize, op: &[u8]) -> Result<usize, Refusal> {
    // SAFETY: the caller's image.
    let live = unsafe { std::slice::from_raw_parts((base + rva) as *const u8, op.len() + 4) };
    let (head, rel) = live.split_at(op.len());
    let rel = i32::from_le_bytes(rel.try_into().map_err(|_| BAD_BYTES)?);
    if head != op {
        return Err(BAD_BYTES);
    }
    usize::try_from((rva + live.len()) as i64 + i64::from(rel)).map_err(|_| BAD_BYTES)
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
    let mut slots = Vec::new();
    for row in &rows {
        // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
        let live = unsafe { std::slice::from_raw_parts((image_base + row.rva) as *const u8, row.bytes.len()) };
        if live != row.bytes {
            return Err(BAD_BYTES);
        }
        match row.form {
            Form::Take { thread_call } => {
                // SAFETY: an instruction of the title in the same image.
                let thread = unsafe { operand(image_base, thread_call, &CALL_OP)? };
                slots.extend([(&records::TAKE, row.target), (&threads::CREATE, thread)]);
            }
            Form::Post => slots.push((&records::POST, row.target)),
            Form::Give { count, event } => {
                // SAFETY: instructions of the title's give in the same image.
                let (count, event) = unsafe { (operand(image_base, count, &COUNT_OP)?, operand(image_base, event, &EVENT_OP)?) };
                slots.extend([(&records::GIVE, row.target), (&records::COUNT, count), (&records::EVENT, event)]);
            }
        }
    }
    // The functions first: a redirected call never finds them unset.
    for (slot, rva) in slots {
        slot.store(image_base + rva, Ordering::Relaxed);
    }
    for row in &rows {
        let hook = match row.form {
            Form::Take { .. } => records::take as *const () as usize,
            Form::Post => records::post as *const () as usize,
            Form::Give { .. } => records::give as *const () as usize,
        };
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        unsafe { call_site(image_base + row.rva, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("pipeline-jobs", BAD_TABLE);
    };
    crate::audit::run(
        "pipeline-jobs",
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
