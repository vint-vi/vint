//! Site rows and installation of the buffer seams: verify every row against
//! the loaded image first, then patch; a patch that fails puts back what was
//! written. No partial install.
//!
//! Patch forms (field `form`):
//! - `funnel-replace`: the create funnel is replaced at its entry by
//!   [`buffer_create`]; field `slot_capacity_rva` is the RVA of the engine's
//!   `word` the arm decision reads.
//! - `lock-replace`: the generic CPU lock is replaced at its entry.
//! - `release-detour`: the release is detoured; the hook runs the engine's own
//!   release after booking the retirement.
//! - `holder-call`: a 5-byte `call rel32` to a factory is redirected to the
//!   holder entry named by field `holder` (`buffer-or`, `buffer`, `compact`,
//!   `caller-content`, `resource-content`, `cpu-written`, `readback-slots`).
//! - `streamed-views-build`: the streamed-content buffer is a view of the
//!   asset's own buffer.
//! - `readback-write-end` (seam `lock/buffer`): the engine's write-end step of
//!   the GPU-written slot objects is detoured; fields `state_offset`,
//!   `flags_offset`, `single_flag`, `slots`, `list_offset`,
//!   `list_open_offset`.
//! - `cpu-write-end` (seam `lock/buffer`): the light grid's list unlock
//!   call becomes a stub passing the grid object to the native end of the
//!   write (`super::cpu_write::light_grid_write_end`); fields
//!   `written_offset` (the object's u32 element count) and `element_bytes`.
//! - `resource-content`: the funnel call of an engine function, a resource
//!   placement whose `+0x10` block is the loaded content (entry
//!   `ResourceContent`).
//! - `bvh-readback`: the funnel call of the acceleration-structure allocator
//!   creates the compacted-size readback buffer (entry `Bvh`).
//! - `compact-call` (seam `create/buffer`): a `call` of the compact create is
//!   redirected to the compact steps with the native create at field `entry`
//!   (`filled-content`, `caller-content`).
//! - `fill-end` (seam `create/buffer`): a `call` of a triangle-batch filler
//!   is wrapped (`super::fill_end`); fields `fill`, `record_offset` and,
//!   for a container, `pending_offset` and `current_offset`.
//! - `callee`: patches nothing; names an engine function the holder entries
//!   call (field `callee`); its entry bytes are checked like any row.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_site, call_stub, detour, patch, replace};

use super::hooks::{
    CALLEE_NAMES, CALLEES, ORIGINAL_RELEASE, SLOT_CAPACITY, buffer_create, buffer_lock,
    buffer_release, bvh_create, callee_index, caller_content_buffer, holder_buffer,
    holder_buffer_or, holder_compact, resource_content_buffer, resource_content_create,
    cpu_written_buffer, readback_slots_buffer, streamed_views_build,
};
use super::decode::Entry;
use super::cpu_write::{WriteEndFacts as CpuWriteEnd, light_grid_write_end, set_end_facts, write_end_stub};
use super::fill_end::{self, Fill, FillFacts};
use super::readback::{ORIGINAL_WRITE_END, WriteEndFacts, set_facts, write_end};
use super::{SEAM_CREATE, SEAM_LOCK, SEAM_RELEASE};

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/buffer.toml");

/// Factory call sites the contract redirects (five holders, two caller
/// content, one resource content, one CPU-written, one GPU-written slot
/// builder). The streamed-content factory call runs inside the
/// `streamed-views-build` body.
pub const HOLDER_SITES: usize = 10;

const BAD_TABLE: Refusal = Refusal::new("buffer-site-table");
const BAD_IMAGE: Refusal = Refusal::new("buffer-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("buffer-site-row");
const BAD_BYTES: Refusal = Refusal::new("buffer-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("buffer-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, PartialEq, Eq)]
enum Holder {
    BufferOr,
    Buffer,
    Compact,
    CallerContent,
    ResourceContent,
    CpuWritten,
    ReadbackSlots,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Funnel { slot_capacity_rva: usize },
    Lock,
    Release,
    Holder(Holder),
    Bvh,
    ResourceContent,
    StreamedViewsBuild,
    WriteEnd(WriteEndFacts),
    CpuWriteEnd(CpuWriteEnd),
    Compact(Entry),
    /// The fill, `record_offset`, `pending_offset` (container), `current_offset`.
    FillEnd(Fill, usize, Option<usize>, usize),
    Callee(usize),
}

struct Row<'a> {
    rva: usize,
    bytes: &'a [u8],
    form: Form,
}

fn is_call(bytes: &[u8]) -> bool {
    bytes.len() == 5 && bytes[0] == 0xE8
}

fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let text = |key: &str| entry.fields.get(key).and_then(|field| field.as_str());
    let seam = entry.seam.as_str();
    let bytes = &entry.bytes[..];
    let form = match (text("form"), seam) {
        (Some("funnel-replace"), SEAM_CREATE) if bytes.len() >= 5 => Form::Funnel {
            slot_capacity_rva: entry
                .fields
                .get("slot_capacity_rva")
                .and_then(|field| field.as_int())
                .and_then(|rva| usize::try_from(rva).ok())
                .ok_or(BAD_ROW)?,
        },
        (Some("lock-replace"), SEAM_LOCK) if bytes.len() >= 5 => Form::Lock,
        (Some("release-detour"), SEAM_RELEASE) if bytes.len() >= 5 => Form::Release,
        (Some("holder-call"), SEAM_CREATE) if is_call(bytes) => {
            Form::Holder(match text("holder") {
                Some("buffer-or") => Holder::BufferOr,
                Some("buffer") => Holder::Buffer,
                Some("compact") => Holder::Compact,
                Some("caller-content") => Holder::CallerContent,
                Some("resource-content") => Holder::ResourceContent,
                Some("cpu-written") => Holder::CpuWritten,
                Some("readback-slots") => Holder::ReadbackSlots,
                _ => return Err(BAD_ROW),
            })
        }
        (Some("bvh-readback"), SEAM_CREATE) if is_call(bytes) => Form::Bvh,
        (Some("readback-write-end"), SEAM_LOCK) if bytes.len() >= 5 => {
            let int = |key: &str| {
                entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
            };
            let facts = WriteEndFacts {
                state_offset: int("state_offset")?,
                flags_offset: int("flags_offset")?,
                single_flag: u32::try_from(int("single_flag")?).map_err(|_| BAD_ROW)?,
                slots: int("slots")?,
                list_offset: int("list_offset")?,
                list_open_offset: int("list_open_offset")?,
            };
            if facts.slots == 0 {
                return Err(BAD_ROW);
            }
            Form::WriteEnd(facts)
        }
        (Some("cpu-write-end"), SEAM_LOCK) if is_call(bytes) => {
            let int = |key: &str| {
                entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
            };
            let facts = CpuWriteEnd { written_offset: int("written_offset")?, element_bytes: int("element_bytes")? };
            if facts.element_bytes == 0 {
                return Err(BAD_ROW);
            }
            Form::CpuWriteEnd(facts)
        }
        (Some("resource-content"), SEAM_CREATE) if is_call(bytes) => Form::ResourceContent,
        (Some("streamed-views-build"), SEAM_CREATE) if is_call(bytes) => Form::StreamedViewsBuild,
        (Some("compact-call"), SEAM_CREATE) if is_call(bytes) => Form::Compact(match text("entry") {
            Some("filled-content") => Entry::FilledContent,
            Some("caller-content") => Entry::CallerContent,
            _ => return Err(BAD_ROW),
        }),
        (Some("fill-end"), SEAM_CREATE) if is_call(bytes) => {
            let int = |key: &str| {
                entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok())
            };
            let fill = text("fill").and_then(Fill::parse).ok_or(BAD_ROW)?;
            let record = int("record_offset").ok_or(BAD_ROW)?;
            let pending = int("pending_offset");
            let current = match pending {
                Some(_) => int("current_offset").ok_or(BAD_ROW)?,
                None => 0,
            };
            // The object form wraps an engine function; the two others a container.
            if (fill == Fill::Create) != pending.is_none() {
                return Err(BAD_ROW);
            }
            Form::FillEnd(fill, record, pending, current)
        }
        (Some("callee"), SEAM_CREATE) if bytes.len() >= 5 => {
            Form::Callee(text("callee").and_then(callee_index).ok_or(BAD_ROW)?)
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, form })
}

/// The image address a verified 5-byte `call rel32` row calls.
fn call_target(image_base: usize, row: &Row<'_>) -> usize {
    let rel = i32::from_le_bytes([row.bytes[1], row.bytes[2], row.bytes[3], row.bytes[4]]);
    (image_base + row.rva + 5).wrapping_add_signed(rel as isize)
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
}

fn holder_hook(holder: Holder) -> usize {
    match holder {
        Holder::BufferOr => holder_buffer_or as *const () as usize,
        Holder::Buffer => holder_buffer as *const () as usize,
        Holder::Compact => holder_compact as *const () as usize,
        Holder::CallerContent => caller_content_buffer as *const () as usize,
        Holder::ResourceContent => resource_content_buffer as *const () as usize,
        Holder::CpuWritten => cpu_written_buffer as *const () as usize,
        Holder::ReadbackSlots => readback_slots_buffer as *const () as usize,
    }
}

/// Patches one verified row; returns the bytes now at the site, or `None` for
/// a row that patches nothing.
///
/// # Safety
/// `image_base + row.rva` holds `row.bytes` and no thread executes them.
unsafe fn apply(image_base: usize, row: &Row<'_>) -> Result<Option<Vec<u8>>, Refusal> {
    let at = image_base + row.rva;
    // SAFETY: by this function's contract.
    unsafe {
        match row.form {
            Form::Callee(_) => return Ok(None),
            Form::Funnel { .. } => {
                replace(at, row.bytes, buffer_create as *const () as usize)
                    .map_err(detour_failed)?;
            }
            Form::Lock => {
                replace(at, row.bytes, buffer_lock as *const () as usize).map_err(detour_failed)?;
            }
            Form::Release => {
                detour(
                    at,
                    row.bytes,
                    &[],
                    buffer_release as *const () as usize,
                    &ORIGINAL_RELEASE,
                )
                .map_err(detour_failed)?;
            }
            Form::WriteEnd(_) => {
                detour(at, row.bytes, &[], write_end as *const () as usize, &ORIGINAL_WRITE_END)
                    .map_err(detour_failed)?;
            }
            Form::CpuWriteEnd(_) => {
                call_stub(at, row.bytes, &write_end_stub(light_grid_write_end as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::Holder(holder) => {
                call_site(
                    at,
                    row.bytes.try_into().map_err(|_| BAD_ROW)?,
                    holder_hook(holder),
                )
                .map_err(detour_failed)?;
            }
            Form::Compact(entry) => {
                let hook = fill_end::compact_hook(entry).ok_or(BAD_ROW)?;
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook)
                    .map_err(detour_failed)?;
            }
            Form::FillEnd(fill, ..) => {
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, fill_end::hook(fill))
                    .map_err(detour_failed)?;
            }
            Form::Bvh | Form::ResourceContent | Form::StreamedViewsBuild => {
                let hook = match row.form {
                    Form::Bvh => bvh_create as *const () as usize,
                    Form::ResourceContent => resource_content_create as *const () as usize,
                    _ => streamed_views_build as *const () as usize,
                };
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook)
                    .map_err(detour_failed)?;
            }
        }
        Ok(Some(
            std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec(),
        ))
    }
}

/// Installs the seams on the image loaded at `image_base`, whose measured
/// identity is `observed`. Every row is checked (table, image, bytes in
/// memory) before the first byte is written.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table.
pub fn install_table(
    table: &SiteTable,
    image_base: usize,
    observed: &ImageIdentity,
) -> Result<(), Refusal> {
    let mut rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM_CREATE, SEAM_LOCK, SEAM_RELEASE], REFUSALS, decode)?;
    shape_ok(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's few
    // bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // The detour (the only row with state beyond its bytes) goes last, so a
    // refusal of any other row leaves nothing to undo.
    rows.sort_by_key(|row| matches!(row.form, Form::Release | Form::WriteEnd(_)));
    for row in &rows {
        match row.form {
            Form::Callee(index) => CALLEES[index].store(image_base + row.rva, Ordering::Relaxed),
            Form::Funnel { slot_capacity_rva } => {
                SLOT_CAPACITY.store(image_base + slot_capacity_rva, Ordering::Relaxed);
            }
            Form::WriteEnd(facts) => set_facts(facts),
            Form::CpuWriteEnd(facts) => set_end_facts(facts),
            Form::FillEnd(fill, record_offset, pending_offset, current_offset) => {
                fill_end::set_facts(
                    fill,
                    FillFacts {
                        original: call_target(image_base, row),
                        record_offset,
                        pending_offset,
                        current_offset,
                    },
                );
            }
            _ => {}
        }
    }
    let mut done: Vec<(usize, &[u8], Vec<u8>)> = Vec::with_capacity(rows.len());
    for row in &rows {
        // SAFETY: the bytes were just compared with the image and the title
        // has not started (the patch writers refuse otherwise).
        match unsafe { apply(image_base, row) } {
            Ok(Some(new)) => done.push((image_base + row.rva, row.bytes, new)),
            Ok(None) => {}
            Err(refusal) => {
                for (at, old, new) in done.iter().rev() {
                    // SAFETY: the bytes this function wrote, put back.
                    let _ = unsafe { patch(*at, new, old) };
                }
                return Err(refusal);
            }
        }
    }
    Ok(())
}

fn count_fill(rows: &[Row<'_>], fill: Fill) -> usize {
    rows.iter().filter(|row| matches!(row.form, Form::FillEnd(f, ..) if f == fill)).count()
}

/// Redirected calls of the compact create (one filled content, one
/// caller content) and wrapped batch fillers (one each).
pub const COMPACT_SITES: usize = 2;
/// Wrapped triangle-batch fillers.
pub const FILL_END_SITES: usize = 3;

/// The table carries exactly the contract's rows (and two compact calls and
/// three fill ends, "Triangle batches"): one funnel, one lock, one
/// release, one bvh readback, one resource-content call, one streamed views build, one write-end
/// detour, one CPU write-end call, ten factory calls
/// (1 + 3 + 1 holders, 2 caller content, 1 resource content, 1 CPU-written, 1
/// readback slots) and every callee once.
fn shape_ok(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let count = |want: fn(&Form) -> bool| rows.iter().filter(|row| want(&row.form)).count();
    let holders = |kind: Holder| {
        rows.iter()
            .filter(|row| row.form == Form::Holder(kind))
            .count()
    };
    if count(|f| matches!(f, Form::Funnel { .. })) != 1
        || count(|f| matches!(f, Form::Lock)) != 1
        || count(|f| matches!(f, Form::Release)) != 1
        || count(|f| matches!(f, Form::Bvh)) != 1
        || count(|f| matches!(f, Form::ResourceContent)) != 1
        || count(|f| matches!(f, Form::StreamedViewsBuild)) != 1
        || count(|f| matches!(f, Form::WriteEnd(_))) != 1
        || count(|f| matches!(f, Form::CpuWriteEnd(_))) != 1
        || count(|f| matches!(f, Form::Holder(_))) != HOLDER_SITES
        || holders(Holder::BufferOr) != 1
        || holders(Holder::Buffer) != 3
        || holders(Holder::Compact) != 1
        || holders(Holder::CallerContent) != 2
        || holders(Holder::ResourceContent) != 1
        || holders(Holder::CpuWritten) != 1
        || holders(Holder::ReadbackSlots) != 1
        || count(|f| matches!(f, Form::Compact(Entry::FilledContent))) != 1
        || count(|f| matches!(f, Form::Compact(Entry::CallerContent))) != 1
        || count(|f| matches!(f, Form::Compact(_))) != COMPACT_SITES
        || count(|f| matches!(f, Form::FillEnd(..))) != FILL_END_SITES
    {
        return Err(BAD_ROW);
    }
    for fill in Fill::ALL {
        if count_fill(rows, fill) != 1 {
            return Err(BAD_ROW);
        }
    }
    for index in 0..CALLEE_NAMES.len() {
        if rows
            .iter()
            .filter(|row| row.form == Form::Callee(index))
            .count()
            != 1
        {
            return Err(BAD_ROW);
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only): the
/// same decode, shape and byte checks as [`install_table`], no patch.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("buffer", BAD_TABLE);
    };
    crate::audit::run(
        "buffer",
        &table,
        image,
        observed,
        &[SEAM_CREATE, SEAM_LOCK, SEAM_RELEASE],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), !matches!(row.form, Form::Callee(_))),
        shape_ok,
    )
}
