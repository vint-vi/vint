//! Installation of the title-capacity rows: every check (table, image,
//! decode, plan, live bytes, the host block and every reference's reach)
//! before the first write.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_stub, jump_stub, near_data, patch};

use super::plan::{self, Form, Plan};
use super::{blocks, slots, stubs};
use super::{
    BAD_BYTES, BAD_IMAGE, BAD_ROW, BAD_TABLE, NO_ROOM, PATCH_FAILED, REACH, SEAM_ARENA, SEAM_DESCRIPTORS, SEAM_JOBS, SEAM_LIST, SEAM_RECORDS,
    instance_list_full, record_config, record_pool_full, set_facts,
};

const ROWS: &str = include_str!("../../sites/title-capacity.toml");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };
const SEAMS: [&str; 5] = [SEAM_RECORDS, SEAM_LIST, SEAM_DESCRIPTORS, SEAM_ARENA, SEAM_JOBS];

/// The table's rows of its seams, all of them.
fn entries(table: &SiteTable) -> Result<Vec<&SiteEntry>, Refusal> {
    let entries: Vec<&SiteEntry> = SEAMS.iter().flat_map(|seam| table.by_seam(seam)).collect();
    if entries.len() != table.sites.len() {
        return Err(BAD_ROW);
    }
    Ok(entries)
}

/// The plan of `table` for `observed`, with a view heap of at most `limit`.
pub fn plan_table<'t>(table: &'t SiteTable, observed: &ImageIdentity, limit: u32) -> Result<Plan<'t>, Refusal> {
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    plan::plan(&entries(table)?, limit)
}

/// The new bytes of every in-place row for a host block at `host`, in row
/// order (stub rows yield `None`); a reference past a 32-bit displacement
/// is refused by name.
pub fn aimed_rows(plan: &Plan<'_>, image_base: usize, host: usize) -> Result<Vec<Option<Vec<u8>>>, Refusal> {
    plan.rows
        .iter()
        .map(|row| match row.form {
            Form::ListRef { disp_at, target } => {
                let disp = plan::aimed(image_base, row.rva, row.bytes.len(), target, &plan.list, host).ok_or(REACH)?;
                Ok(Some(stubs::aimed_ref(row.bytes, disp_at, disp)))
            }
            Form::JobContexts(contexts) => Ok(Some(stubs::job_contexts(contexts))),
            Form::ListCapacity => Ok(Some(stubs::capacity_store(row.bytes, plan.list.entries))),
            Form::ArenaBlocks { load, .. } => Ok(plan.arena.blocks.map(|count| stubs::blocks_load(load, count))),
            _ => Ok(None),
        })
        .collect()
}

/// Installs the seams on the image loaded at `image_base`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let plan = plan_table(table, observed, enginehook_d3d12::gpu_build::view_slots())?;
    // SAFETY: the loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, plan.rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let list = plan.list;
    // Zeroed like the title's static storage; never freed (the title's
    // static lifetime), within a 32-bit displacement of the image.
    let host = near_data(image_base + list.block, list.block_bytes()).map_err(|_| NO_ROOM)?;
    let aimed = aimed_rows(&plan, image_base, host)?;
    let array = host + (list.array - list.block);
    set_facts(plan.records.records, list.entries, list.entry_bytes, array);
    slots::set_facts(plan.descriptor_counts.map(|rva| image_base + rva), plan.descriptor_shift);
    blocks::set_facts(image_base, &plan.arena);
    // The measuring build counts the slots; the product build only checks
    // the allocator's answer.
    let live_slots = enginehook_telemetry::enabled().then(|| slots::LIVE.as_ptr() as usize);
    let taken = enginehook_telemetry::enabled().then(|| slots::RECORDS_TAKEN.as_ptr() as usize);
    let failed = |_| PATCH_FAILED;
    for (row, new) in plan.rows.iter().zip(&aimed) {
        let at = image_base + row.rva;
        // SAFETY: every row's bytes were compared with the image above; the
        // title has not started (the writer refuses otherwise); each stub
        // does what the displaced whole instructions did (see `stubs`).
        unsafe {
            match (row.form, new) {
                (_, Some(new)) => patch(at, row.bytes, new).map_err(failed)?,
                (Form::RecordCount(offset), None) => {
                    call_stub(at, row.bytes, &stubs::count_stub(offset, &plan.records, record_config as *const () as usize))
                        .map_err(failed)?
                }
                (Form::R4Room, None) => call_stub(at, row.bytes, &stubs::r4_stub(plan.records.r4_grow)).map_err(failed)?,
                (Form::PoolFull, None) => {
                    call_stub(at, row.bytes, &stubs::full_stub(taken, record_pool_full as *const () as usize)).map_err(failed)?
                }
                (Form::ListAppend(cursor), None) => {
                    let stub = stubs::append_stub(
                        image_base + cursor,
                        list.host_end(host),
                        at + row.bytes.len(),
                        instance_list_full as *const () as usize,
                    );
                    jump_stub(at, row.bytes, &stub).map(drop).map_err(failed)?
                }
                (Form::DescriptorCount { register, target }, None) => {
                    let stub = stubs::descriptor_count_stub(register, image_base + target, plan.descriptor_shift);
                    call_stub(at, row.bytes, &stub).map_err(failed)?
                }
                (Form::SlotAlloc, None) => {
                    let stub = stubs::slot_alloc_stub(live_slots, slots::slots_empty as *const () as usize);
                    jump_stub(at, row.bytes, &stub).map(drop).map_err(failed)?
                }
                (Form::SlotFree(base), None) => {
                    if let Some(live) = live_slots {
                        call_stub(at, row.bytes, &stubs::slot_free_stub(image_base + base, live)).map_err(failed)?
                    }
                }
                // The title's own count fits, or the row only names an address.
                (Form::ArenaBlocks { .. } | Form::ArenaRecords(_) | Form::ArenaToken(_), None) => {}
                _ => return Err(BAD_ROW),
            }
        }
    }
    tracing::info!(
        "title-capacity: record pool {} records (title {}), R4 +{} KiB; instance list {} entries (title {}) in a host block of {} KiB, {} references aimed; persistent descriptors x{}; node arena blocks {} (title {})",
        plan.records.records,
        plan.records.title_records,
        plan.records.r4_grow >> 10,
        list.entries,
        list.title_entries,
        list.block_bytes() >> 10,
        plan.rows.iter().filter(|row| matches!(row.form, Form::ListRef { .. })).count(),
        1u32 << plan.descriptor_shift,
        plan.arena.blocks.unwrap_or(plan.arena.title_blocks),
        plan.arena.title_blocks,
    );
    for row in &plan.rows {
        if let Form::JobContexts(contexts) = row.form {
            tracing::info!("title-capacity: {contexts} job batch contexts");
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("title-capacity", BAD_TABLE);
    };
    crate::audit::run(
        "title-capacity",
        &table,
        image,
        observed,
        &SEAMS,
        REFUSALS,
        plan::decode,
        |row| (row.rva, row.bytes.len(), true),
        |rows| {
            let entries: Vec<&SiteEntry> = table.sites.iter().collect();
            if rows.len() != entries.len() {
                return Err(BAD_ROW);
            }
            plan::plan(&entries, u32::MAX).map(drop)
        },
    )
}
