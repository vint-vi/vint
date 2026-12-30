//! The seam's rows and installation: verify every row against the loaded
//! image first, then redirect the world start's call and detour the update.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::{call_site, detour};
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::decode::{Plan, plan};
use super::hooks::{
    BOOT_GRAPH_AT, LAYOUT, ORIGINAL_GRAPH_END, ORIGINAL_UPDATE, REQUEST_AT, WORLD_SCALE_AT, WORLD_START_AT,
    boot_graph_end, settings_update, world_start,
};
use super::{BAD_BYTES, BAD_IMAGE, BAD_ROW, BAD_TABLE, PATCH_FAILED, SEAM};

const ROWS: &str = include_str!("../../sites/title-settings.toml");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Installs the seam on the image loaded at `image_base`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

fn rows_of(table: &SiteTable) -> Result<Plan<'_>, Refusal> {
    let rows: Vec<&SiteEntry> = table.by_seam(SEAM).collect();
    if rows.len() != table.sites.len() {
        return Err(BAD_ROW);
    }
    plan(&rows)
}

/// [`install`] over a given table.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    let plan = rows_of(table)?;
    let spans = [
        (plan.update_rva, plan.update_bytes),
        (plan.request_rva, plan.request_bytes),
        (plan.clear_rva, plan.clear_bytes),
        (plan.graph_end_rva, plan.graph_end_bytes),
        (plan.diff_rva, plan.diff_bytes),
        (plan.world.call_rva, plan.world.call_bytes.as_slice()),
        plan.world.start_store,
        plan.world.apply_store,
    ];
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, spans, REFUSALS) }?;
    LAYOUT.set(plan.layout).map_err(|_| PATCH_FAILED)?;
    REQUEST_AT.store(image_base + plan.request_rva, Ordering::Release);
    BOOT_GRAPH_AT.store(image_base + plan.boot_graph_rva, Ordering::Release);
    WORLD_START_AT.store(image_base + plan.world.start_rva, Ordering::Release);
    WORLD_SCALE_AT.store(image_base + plan.world.scale_rva, Ordering::Release);
    // SAFETY: the bytes were just compared with the image: a direct call of a
    // function without arguments or result; the title has not started.
    unsafe {
        call_site(image_base + plan.world.call_rva, plan.world.call_bytes, world_start as *const () as usize)
    }
    .map_err(|_| PATCH_FAILED)?;
    // SAFETY: as the update's detour below: the same whole instructions
    // (`push rsi; sub rsp, 20h`), compared above, before the title starts.
    unsafe {
        detour(
            image_base + plan.graph_end_rva,
            plan.graph_end_bytes,
            &[],
            boot_graph_end as *const () as usize,
            &ORIGINAL_GRAPH_END,
        )
    }
    .map_err(|_| PATCH_FAILED)?;
    let at = image_base + plan.update_rva;
    // SAFETY: the bytes were just compared with the image, they are whole
    // instructions with no rip-relative operand (`push rsi; sub rsp, 20h`),
    // and the title has not started.
    unsafe { detour(at, plan.update_bytes, &[], settings_update as *const () as usize, &ORIGINAL_UPDATE) }
        .map_err(|_| PATCH_FAILED)
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("title-settings", BAD_TABLE);
    };
    audit_table(&table, image, observed)
}

/// [`audit`] over a given table. The whole-table verdict is the installer's
/// own plan (`rows_of`), so a table the install refuses is refused here too.
pub(super) fn audit_table(table: &SiteTable, image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    crate::audit::run(
        "title-settings",
        table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        |entry| {
            entry.verify().map_err(|_| BAD_ROW)?;
            let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
            let patches = matches!(
                entry.fields.get("form").and_then(|f| f.as_str()),
                Some("update-detour" | "boot-graph-end-detour" | "world-start-call")
            );
            Ok((rva, entry.bytes.len(), patches))
        },
        |row| *row,
        |_| rows_of(table).map(|_| ()),
    )
}
