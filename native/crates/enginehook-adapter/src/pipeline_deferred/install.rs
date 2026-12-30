//! Site rows and installation: the draw setup's test for a null pipeline and
//! the loop of the portrait.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_target, patch, place_code_at};

use super::hooks::{self, FACTS, Facts};
use super::{BAD_BYTES, BAD_IMAGE, BAD_ROW, BAD_TABLE, PATCH_FAILED, SEAM, stub};

pub(super) const ROWS: &str = include_str!("../../sites/pipeline-deferred.toml");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `test rdx, rdx ; jz rel8`.
const NULL_TEST: [u8; 4] = [0x48, 0x85, 0xD2, 0x74];
/// `pause ; cmp byte [rdi+disp32], imm8`.
const LOOP: [u8; 4] = [0xF3, 0x90, 0x80, 0xBF];
const PAUSE: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The null test. The title goes on at `bind` with a pipeline, at `skip`
    /// without.
    Missing { bind: usize, skip: usize, applied_entry: usize, entry_pipeline: usize, context_pipeline: usize },
    /// The loop's body. `create_call`: the title's own call of its create, for
    /// the address.
    PortraitWait { resume: usize, requested_entry: usize, create_call: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The context's byte that is 1 during the portrait.
    pub portrait: usize,
}

/// Decodes one row; where its instructions name a fact, the row's field must
/// say the same.
pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let field = |name: &str| {
        let value = entry.fields.get(name).and_then(|f| f.as_int());
        value.and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
    };
    let (bytes, portrait) = (&entry.bytes[..], field("portrait_flag")?);
    let next = rva + bytes.len();
    let form = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("missing") => {
            let (bind, skip) = (field("bind_rva")?, field("skip_rva")?);
            let whole = bytes.len() == NULL_TEST.len() + 1 && bytes.starts_with(&NULL_TEST);
            if !whole || bind != next || skip.checked_sub(next) != Some(usize::from(bytes[4])) || bytes[4] > 0x7F {
                return Err(BAD_ROW);
            }
            Form::Missing {
                bind,
                skip,
                applied_entry: field("applied_entry")?,
                entry_pipeline: field("entry_pipeline")?,
                context_pipeline: field("context_pipeline")?,
            }
        }
        Some("portrait-wait") => {
            let resume = field("resume_rva")?;
            let whole = bytes.len() == LOOP.len() + 5 && bytes.starts_with(&LOOP) && bytes[8] == 0;
            if !whole || resume != next || bytes[4..8] != (portrait as u32).to_le_bytes() {
                return Err(BAD_ROW);
            }
            Form::PortraitWait { resume, requested_entry: field("requested_entry")?, create_call: field("create_call_rva")? }
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row { form, rva, bytes, portrait })
}

/// One of each, of one context.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let one = |want: fn(&Form) -> bool| rows.iter().filter(|r| want(&r.form)).count() == 1;
    let whole = rows.len() == 2
        && one(|f| matches!(f, Form::Missing { .. }))
        && one(|f| matches!(f, Form::PortraitWait { .. }))
        && rows[0].portrait == rows[1].portrait;
    if whole { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`. The post ([`super::posted`]) and the create
/// ([`super::decide`]) are hooked by the seams that own those sites.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    let mut facts = Facts { applied_entry: 0, requested_entry: 0, context_pipeline: 0, portrait: rows[0].portrait, entry_pipeline: 0, create: 0 };
    // SAFETY: a caller-supplied loaded image that spans its own code.
    let live = |rva: usize, len: usize| unsafe { std::slice::from_raw_parts((image_base + rva) as *const u8, len) };
    for row in &rows {
        if live(row.rva, row.bytes.len()) != row.bytes {
            return Err(BAD_BYTES);
        }
        match row.form {
            Form::Missing { applied_entry, entry_pipeline, context_pipeline, .. } => {
                facts = Facts { applied_entry, entry_pipeline, context_pipeline, ..facts };
            }
            Form::PortraitWait { requested_entry, create_call, .. } => {
                let create = image_base + call_target(create_call, live(create_call, 5)).ok_or(BAD_BYTES)?;
                facts = Facts { requested_entry, create, ..facts };
            }
        }
    }
    // First the facts: a hook never runs without them.
    if *FACTS.get_or_init(|| facts) != facts {
        return Err(PATCH_FAILED);
    }
    for row in &rows {
        // SAFETY: the bytes were just compared; no branch enters them but at
        // their first; the title has not started (the writer refuses otherwise).
        unsafe { apply(image_base, row) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Places the row's stub and jumps to it.
///
/// # Safety
/// `image_base + row.rva` holds `row.bytes`, whole instructions without a
/// rip-relative operand, entered at their first only; no thread executes them.
unsafe fn apply(image_base: usize, row: &Row<'_>) -> Result<(), DetourError> {
    let target = image_base + row.rva;
    let page = place_code_at(target, |at| {
        let code = match row.form {
            Form::Missing { bind, skip, .. } => {
                stub::missing(at, hooks::missing as *const () as usize, image_base + bind, image_base + skip)
            }
            Form::PortraitWait { resume, .. } => {
                stub::portrait_wait(at, hooks::portrait_wait as *const () as usize, &row.bytes[PAUSE..], image_base + resume)
            }
        };
        code.ok_or(DetourError::Reach(at))
    })?;
    let rel = i32::try_from(page as i64 - (target + 5) as i64).map_err(|_| DetourError::Reach(page))?;
    let mut new = vec![0x90; row.bytes.len()];
    new[0] = 0xE9;
    new[1..5].copy_from_slice(&rel.to_le_bytes());
    // SAFETY: as this function's contract; the stub does what the bytes did.
    unsafe { patch(target, row.bytes, &new) }
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("pipeline-deferred", BAD_TABLE);
    };
    crate::audit::run(
        "pipeline-deferred",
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
