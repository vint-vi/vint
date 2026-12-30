//! The seam's rows and installation: verify every row against the loaded
//! image first, then detour the apply.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::detour;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::decode::{Plan, in_wrapper, plan};
use super::hooks::{LAYOUT, ORIGINAL_APPLY, START, WRAPPER_LEN, settings_apply};
use super::{BAD_BYTES, BAD_IMAGE, BAD_ROW, BAD_TABLE, PATCH_FAILED, SEAM, START_OUTSIDE};

const ROWS: &str = include_str!("../../sites/profile-override.toml");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Installs the seam on the image loaded at `image_base`, after
/// `policy/title-settings` (its plan knows where the collection is).
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let collection = crate::title_settings::collection().ok_or(START_OUTSIDE)?;
    install_table(&table, image_base, observed, collection)
}

fn rows_of(table: &SiteTable) -> Result<(Plan<'_>, usize), Refusal> {
    let rows: Vec<&SiteEntry> = table.by_seam(SEAM).collect();
    if rows.len() != table.sites.len() {
        return Err(BAD_ROW);
    }
    let wrapper_len = rows
        .iter()
        .find(|row| row.fields.get("form").and_then(|f| f.as_str()) == Some("apply-detour"))
        .and_then(|row| row.fields.get("wrapper_len"))
        .and_then(|f| f.as_int())
        .and_then(|v| usize::try_from(v).ok())
        .ok_or(BAD_ROW)?;
    Ok((plan(&rows)?, wrapper_len))
}

/// [`install`] over a given table, with the collection at `collection` in a
/// wrapper.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, collection: usize) -> Result<(), Refusal> {
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    let (plan, wrapper_len) = rows_of(table)?;
    let spans = std::iter::once((plan.apply_rva, plan.apply_bytes)).chain(plan.compared);
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, spans, REFUSALS) }?;
    let start = in_wrapper(enginehook_settings::hub::start_stores(), collection, wrapper_len).ok_or(START_OUTSIDE)?;
    tracing::info!(members = ?start, "settings: members the title reads once at its init");
    START.set(start).map_err(|_| PATCH_FAILED)?;
    LAYOUT.set(plan.layout).map_err(|_| PATCH_FAILED)?;
    WRAPPER_LEN.store(wrapper_len, Ordering::Relaxed);
    let at = image_base + plan.apply_rva;
    // SAFETY: the bytes were just compared with the image, they are whole
    // instructions with no rip-relative operand (`push r15; push r14; push
    // r13`), and the title has not started.
    unsafe { detour(at, plan.apply_bytes, &[], settings_apply as *const () as usize, &ORIGINAL_APPLY) }
        .map_err(|_| PATCH_FAILED)
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("profile-override", BAD_TABLE);
    };
    audit_table(&table, image, observed)
}

/// [`audit`] over a given table. The whole-table verdict is the installer's
/// own plan (`rows_of`), so a table the install refuses is refused here too.
pub(super) fn audit_table(table: &SiteTable, image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    crate::audit::run(
        "profile-override",
        table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        |entry| {
            entry.verify().map_err(|_| BAD_ROW)?;
            let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
            let patches = entry.fields.get("form").and_then(|f| f.as_str()) == Some("apply-detour");
            Ok((rva, entry.bytes.len(), patches))
        },
        |row| *row,
        |_| rows_of(table).map(|_| ()),
    )
}
