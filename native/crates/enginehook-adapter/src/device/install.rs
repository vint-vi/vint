//! Site rows and installation of the device seams: verify every row against
//! the loaded image first, then patch; a patch that fails puts back what was
//! written. No partial install.
//!
//! Patch forms (field `form`; field `role` names the row's job):
//! - `call-redirect`: a 5-byte `call rel32` is redirected to the role's hook
//!   (`device` -> [`create_device`], `staging` -> [`staging_alloc`],
//!   `marker` -> [`marker_block_alloc`], `timestamps` -> [`timestamp_array_alloc`],
//!   `update-cell` -> [`update_cell_alloc`], `update-ready` -> [`update_ready`],
//!   `fence-wait` -> [`fence_wait`], `update-initial` -> [`update_initial`],
//!   `label-array` -> [`label_array_alloc`]
//!   (the last two of these run the call's own target, recorded from the row);
//!   the last runs the call's own target, recorded from the verified row).
//! - `display-mode` (role `display-mode`): the 5-byte `call rel32` of the
//!   display-mode query goes to [`display_mode_query`]; fields `query_rva`
//!   (the call's own target), `flag_store_rva`/`flag_rva` and
//!   `refresh_store_rva`/`refresh_rva` (each data address must equal the
//!   rip-relative target of the engine's store at the store RVA, read from
//!   the loaded image before any write).
//! - `indirect-call-trampoline`: the 6-byte `call [rip+disp]` of `ShowWindow`
//!   becomes `call rel32; nop` to a stub that jumps to [`show_window`]; the
//!   hook runs the engine's own import (see [`super::window`]).

use enginehook_contract::refusal::Refusal;
use enginehook_seam::call_target;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_site, call_stub, patch};

use crate::cpu_heaps::far_jump;

use super::window::{set_slot, show_window, slot_rva};
use super::display_mode::{
    FLAG_STORE, REFRESH_STORE, SEAM_DISPLAY_MODE, display_mode_query, rip_store_target, set_targets,
};
use super::fence_wait::{SEAM_FENCE_WAIT, fence_wait};
use super::labels::{SEAM_LABEL_ARRAY, label_array_alloc, set_alloc};
use super::marker::{SEAM_MARKER, marker_block_alloc};
use super::timestamps::{SEAM_TIMESTAMPS, timestamp_array_alloc};
use super::update::{
    SEAM_UPDATE_CELL, SEAM_UPDATE_INITIAL, SEAM_UPDATE_READY, set_queue_init, set_store,
    update_cell_alloc, update_initial, update_ready,
};
use super::{SEAM, SEAM_STAGING, SEAM_WINDOW, create_device, staging_alloc};

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/device.toml");

const BAD_TABLE: Refusal = Refusal::new("device-site-table");
const BAD_IMAGE: Refusal = Refusal::new("device-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("device-site-row");
const BAD_BYTES: Refusal = Refusal::new("device-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("device-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Device,
    Staging,
    Window,
    Marker,
    Timestamps,
    UpdateCell,
    UpdateReady,
    FenceWait,
    UpdateInitial,
    DisplayMode,
    LabelArray,
}

/// Every role, each exactly once in the table.
const ROLES: [Role; 11] = [
    Role::Device,
    Role::Staging,
    Role::Window,
    Role::Marker,
    Role::Timestamps,
    Role::UpdateCell,
    Role::UpdateReady,
    Role::FenceWait,
    Role::UpdateInitial,
    Role::DisplayMode,
    Role::LabelArray,
];
/// Every seam the table carries.
const SEAMS: [&str; 11] = [
    SEAM,
    SEAM_STAGING,
    SEAM_WINDOW,
    SEAM_MARKER,
    SEAM_TIMESTAMPS,
    SEAM_UPDATE_CELL,
    SEAM_UPDATE_READY,
    SEAM_FENCE_WAIT,
    SEAM_UPDATE_INITIAL,
    SEAM_DISPLAY_MODE,
    SEAM_LABEL_ARRAY,
];

/// The data fields of the display-mode row: each engine store and the data
/// address it must reach.
#[derive(Clone, Copy)]
struct DisplayFields {
    flag_store_rva: usize,
    flag_rva: usize,
    refresh_store_rva: usize,
    refresh_rva: usize,
}

struct Row<'a> {
    rva: usize,
    bytes: &'a [u8],
    role: Role,
    display: Option<DisplayFields>,
}

fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let field = |key: &str| entry.fields.get(key).and_then(|field| field.as_str());
    let role = match (field("form"), field("role"), entry.seam.as_str()) {
        (Some("call-redirect"), Some("device"), SEAM) => Role::Device,
        (Some("call-redirect"), Some("staging"), SEAM_STAGING) => Role::Staging,
        (Some("indirect-call-trampoline"), Some("window"), SEAM_WINDOW) => Role::Window,
        (Some("call-redirect"), Some("marker"), SEAM_MARKER) => Role::Marker,
        (Some("call-redirect"), Some("timestamps"), SEAM_TIMESTAMPS) => Role::Timestamps,
        (Some("call-redirect"), Some("update-cell"), SEAM_UPDATE_CELL) => Role::UpdateCell,
        (Some("call-redirect"), Some("update-ready"), SEAM_UPDATE_READY) => Role::UpdateReady,
        (Some("call-redirect"), Some("fence-wait"), SEAM_FENCE_WAIT) => Role::FenceWait,
        (Some("call-redirect"), Some("update-initial"), SEAM_UPDATE_INITIAL) => Role::UpdateInitial,
        (Some("call-redirect"), Some("display-mode"), SEAM_DISPLAY_MODE) => Role::DisplayMode,
        (Some("call-redirect"), Some("label-array"), SEAM_LABEL_ARRAY) => Role::LabelArray,
        _ => return Err(BAD_ROW),
    };
    let rva_field = |key: &str| {
        entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
    };
    let display = match role {
        Role::DisplayMode => {
            if call_target(rva, &entry.bytes) != Some(rva_field("query_rva")?) {
                return Err(BAD_ROW);
            }
            Some(DisplayFields {
                flag_store_rva: rva_field("flag_store_rva")?,
                flag_rva: rva_field("flag_rva")?,
                refresh_store_rva: rva_field("refresh_store_rva")?,
                refresh_rva: rva_field("refresh_rva")?,
            })
        }
        _ => None,
    };
    let shape_ok = match role {
        Role::Window => slot_rva(rva, &entry.bytes).is_some(),
        _ => entry.bytes.len() == 5 && entry.bytes[0] == 0xE8,
    };
    if !shape_ok {
        return Err(BAD_ROW);
    }
    Ok(Row {
        rva,
        bytes: &entry.bytes,
        role,
        display,
    })
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
}

/// Patches one verified row; returns the bytes now at the site.
///
/// # Safety
/// `image_base + row.rva` holds `row.bytes` and no thread executes them.
unsafe fn apply(image_base: usize, row: &Row<'_>) -> Result<Vec<u8>, Refusal> {
    let at = image_base + row.rva;
    // SAFETY: by this function's contract.
    unsafe {
        match row.role {
            Role::Window => {
                call_stub(at, row.bytes, &far_jump(show_window as *const () as usize))
                    .map_err(detour_failed)?;
            }
            role => {
                let hook = match role {
                    Role::Device => create_device as *const () as usize,
                    Role::Staging => staging_alloc as *const () as usize,
                    Role::Marker => marker_block_alloc as *const () as usize,
                    Role::Timestamps => timestamp_array_alloc as *const () as usize,
                    Role::UpdateCell => update_cell_alloc as *const () as usize,
                    Role::FenceWait => fence_wait as *const () as usize,
                    Role::DisplayMode => display_mode_query as *const () as usize,
                    _ => {
                        // The producer hooks run the call's own target.
                        let rel = i32::from_le_bytes(row.bytes[1..5].try_into().map_err(|_| BAD_ROW)?);
                        let target = (at as i64 + 5 + i64::from(rel)) as usize;
                        let (recorded, hook) = match role {
                            Role::UpdateInitial => (set_queue_init(target), update_initial as *const () as usize),
                            Role::LabelArray => (set_alloc(target), label_array_alloc as *const () as usize),
                            _ => (set_store(target), update_ready as *const () as usize),
                        };
                        if !recorded {
                            return Err(BAD_ROW);
                        }
                        hook
                    }
                };
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook)
                    .map_err(detour_failed)?;
            }
        }
        Ok(std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec())
    }
}
/// The display-mode row's two data addresses, each checked against the
/// rip-relative target of the engine's own store in the loaded image.
fn display_targets(image_base: usize, fields: &DisplayFields) -> Result<(usize, usize), Refusal> {
    let check = |store_rva: usize, (opcode, imm): (&[u8], usize), data_rva: usize| {
        // SAFETY: a caller-supplied loaded image; the read is one store
        // instruction (at most 7 bytes) inside its code.
        let live = unsafe { std::slice::from_raw_parts((image_base + store_rva) as *const u8, opcode.len() + 4 + imm) };
        match rip_store_target(store_rva, live, opcode, imm) {
            Some(target) if target == data_rva => Ok(image_base + data_rva),
            _ => Err(BAD_BYTES),
        }
    };
    Ok((
        check(fields.flag_store_rva, FLAG_STORE, fields.flag_rva)?,
        check(fields.refresh_store_rva, REFRESH_STORE, fields.refresh_rva)?,
    ))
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
    let rows: Vec<Row<'_>> = install::rows(table, observed, &SEAMS, REFUSALS, decode)?;
    for role in ROLES {
        if rows.iter().filter(|row| row.role == role).count() != 1 {
            return Err(BAD_ROW);
        }
    }
    // SAFETY: a caller-supplied loaded image; the window read is the
    // row's few bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    for row in &rows {
        if let Some(fields) = row.display {
            let (flag, refresh) = display_targets(image_base, &fields)?;
            set_targets(flag, refresh);
        }
        if row.role == Role::Window {
            let slot = slot_rva(row.rva, row.bytes).ok_or(BAD_ROW)?;
            set_slot(image_base + slot);
        }
    }
    let mut done: Vec<(usize, &[u8], Vec<u8>)> = Vec::with_capacity(rows.len());
    for row in &rows {
        // SAFETY: the bytes were just compared with the image and the title
        // has not started (the patch writers refuse otherwise).
        match unsafe { apply(image_base, row) } {
            Ok(new) => done.push((image_base + row.rva, row.bytes, new)),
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

/// Offline audit of the compiled-in rows against `image` (read-only): the
/// same decode, shape and byte checks as [`install_table`], no patch.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("device", BAD_TABLE);
    };
    crate::audit::run(
        "device",
        &table,
        image,
        observed,
        &SEAMS,
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        |rows| {
            let each = ROLES
                .into_iter()
                .all(|role| rows.iter().filter(|row| row.role == role).count() == 1);
            if each { Ok(()) } else { Err(BAD_ROW) }
        },
    )
}
