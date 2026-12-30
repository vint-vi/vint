//! Site rows and installation of the mods' data files seam: every row is
//! compared with the loaded image first, then the two calls of the title's
//! mount are redirected; no partial install. Without a plan nothing is read
//! and nothing is written.
//!
//! Forms: `mount-call` (a `call rel32` of the title's mount, `target_rva`)
//! and `entry` (the first whole instructions of a function of the title that
//! is called, never written; `role` says which).

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{Mount, PLAN, SEAM, Title, has_file, mounted, set_installed};

const ROWS: &str = include_str!("../../sites/mod-files.toml");

const BAD_TABLE: Refusal = Refusal::new("mod-data-site-table");
const BAD_IMAGE: Refusal = Refusal::new("mod-data-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("mod-data-site-row");
const BAD_BYTES: Refusal = Refusal::new("mod-data-site-bytes");
const BAD_VTABLE: Refusal = Refusal::new("mod-data-folder-device-table");
const PATCH_FAILED: Refusal = Refusal::new("mod-data-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Words in front of the title's table of functions that go with it.
const FRONT: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Role {
    Construct,
    Init,
    MountAs,
    Unmount,
}

/// What the constructor's row says about the folder device.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Class {
    pub(super) object_size: usize,
    pub(super) vtable_rva: usize,
    pub(super) slots: usize,
    pub(super) has_file_slot: usize,
    pub(super) has_file_rva: usize,
    pub(super) local_device_rva: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Form {
    /// A call of the title's mount at `target`.
    MountCall { target: usize },
    Entry { role: Role, class: Option<Class> },
}

#[derive(Debug)]
pub(super) struct Row<'a> {
    pub(super) rva: usize,
    pub(super) bytes: &'a [u8],
    pub(super) form: Form,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let field = |key: &str| entry.fields.get(key);
    let int = |key: &str| field(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW);
    let form = match field("form").and_then(|f| f.as_str()) {
        Some("mount-call") => {
            let target = call_target(rva, bytes).ok_or(BAD_ROW)?;
            if int("target_rva")? != target {
                return Err(BAD_ROW);
            }
            Form::MountCall { target }
        }
        Some("entry") if !bytes.is_empty() => match field("role").and_then(|f| f.as_str()) {
            Some("construct") => {
                let class = Class {
                    object_size: int("object_size")?,
                    vtable_rva: int("vtable_rva")?,
                    slots: int("slots")?,
                    has_file_slot: int("has_file_slot")?,
                    has_file_rva: int("has_file_rva")?,
                    local_device_rva: int("local_device_rva")?,
                };
                // The object holds its folder (256 bytes at +16) and two
                // words behind it; our entry is one of the table's.
                if class.object_size < 280 || class.object_size % 8 != 0 || class.has_file_slot >= class.slots || class.slots > 512 {
                    return Err(BAD_ROW);
                }
                Form::Entry { role: Role::Construct, class: Some(class) }
            }
            Some("init") => Form::Entry { role: Role::Init, class: None },
            Some("mount-as") => Form::Entry { role: Role::MountAs, class: None },
            Some("unmount") => Form::Entry { role: Role::Unmount, class: None },
            _ => return Err(BAD_ROW),
        },
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, form })
}

/// The rows as the hooks need them: two calls of one mount, and one entry of
/// each role.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Shape {
    pub(super) calls: [usize; 2],
    pub(super) mount: usize,
    pub(super) construct: usize,
    pub(super) init: usize,
    pub(super) mount_as: usize,
    pub(super) unmount: usize,
    pub(super) class: Class,
}

pub(super) fn shape(rows: &[Row<'_>]) -> Result<Shape, Refusal> {
    let calls: Vec<(usize, usize)> = rows.iter().enumerate().filter_map(|(i, row)| if let Form::MountCall { target } = row.form { Some((i, target)) } else { None }).collect();
    let entry = |wanted: Role| {
        let mut found = rows.iter().filter(|row| matches!(row.form, Form::Entry { role, .. } if role == wanted));
        match (found.next(), found.next()) {
            (Some(row), None) => Ok(row),
            _ => Err(BAD_ROW),
        }
    };
    let construct = entry(Role::Construct)?;
    let Form::Entry { class: Some(class), .. } = construct.form else { return Err(BAD_ROW) };
    let (init, mount_as, unmount) = (entry(Role::Init)?, entry(Role::MountAs)?, entry(Role::Unmount)?);
    if rows.len() != 6 || calls.len() != 2 || calls[0].1 != calls[1].1 {
        return Err(BAD_ROW);
    }
    // One of the calls is inside the folder device's "mount as": the row of
    // that function is the one our devices are mounted through.
    if !calls.iter().any(|&(i, _)| rows[i].rva > mount_as.rva && rows[i].rva - mount_as.rva < 0x40) {
        return Err(BAD_ROW);
    }
    Ok(Shape { calls: [calls[0].0, calls[1].0], mount: calls[0].1, construct: construct.rva, init: init.rva, mount_as: mount_as.rva, unmount: unmount.rva, class })
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`, when this start has a plan of mods' data files.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let Some(plan) = PLAN.get() else { return Ok(()) };
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed, plan)
}

fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, plan: &[Mount]) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    let shape = shape(&rows)?;
    // SAFETY: a caller-supplied loaded image that holds the verified row.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let class = shape.class;
    // The folder device's table of functions, with the words in front of it:
    // ours is a copy with one entry changed.
    // SAFETY: data of the loaded image, `FRONT + slots` words at the row's place.
    let title_table = unsafe { std::slice::from_raw_parts((image_base + class.vtable_rva - FRONT * 8) as *const usize, FRONT + class.slots) };
    if title_table[FRONT + class.has_file_slot] != image_base + class.has_file_rva {
        return Err(BAD_VTABLE);
    }
    let mut vtable: Box<[usize]> = title_table.into();
    vtable[FRONT + class.has_file_slot] = has_file as *const () as usize;
    let title = Title {
        mount: image_base + shape.mount,
        construct: image_base + shape.construct,
        init: image_base + shape.init,
        mount_as: image_base + shape.mount_as,
        unmount: image_base + shape.unmount,
        vtable: image_base + class.vtable_rva,
        local_device: image_base + class.local_device_rva,
        object_size: class.object_size,
    };
    set_installed(title, vtable, plan)?;
    let old = |i: usize| -> Result<&[u8; 5], Refusal> { rows[shape.calls[i]].bytes.try_into().map_err(|_| BAD_ROW) };
    let at = |i: usize| image_base + rows[shape.calls[i]].rva;
    let (first, second) = (old(0)?, old(1)?);
    // SAFETY: bytes just compared with the image; the title has not started
    // (the patch writer refuses otherwise) and the hook has the mount's
    // signature.
    unsafe { call_site(at(0), first, mounted as *const () as usize) }.map_err(|_| PATCH_FAILED)?;
    // SAFETY: as above.
    if unsafe { call_site(at(1), second, mounted as *const () as usize) }.is_err() {
        // SAFETY: the call this function just redirected, put back.
        unsafe { restore(at(0), first) };
        return Err(PATCH_FAILED);
    }
    let folders: usize = plan.iter().map(|m| m.folders.len()).sum();
    let files: usize = plan.iter().flat_map(|m| &m.folders).map(|f| f.files.len()).sum();
    tracing::info!(mounts = plan.len(), folders, files, "mods: data files installed");
    Ok(())
}

/// Puts `old` back over the bytes a failed install already wrote at `at`.
///
/// # Safety
/// `at` is a site this install wrote, `old.len()` bytes of mapped code.
unsafe fn restore(at: usize, old: &[u8]) {
    // SAFETY: by this function's contract.
    let written = unsafe { std::slice::from_raw_parts(at as *const u8, old.len()) }.to_vec();
    // SAFETY: the bytes just read, replaced by the row's own.
    let _ = unsafe { enginehook_seam::patch(at, &written, old) };
}

/// Offline audit of the compiled-in rows against `image` (read-only),
/// whatever the plan.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("mod-files", BAD_TABLE);
    };
    crate::audit::run(
        "mod-files",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), matches!(row.form, Form::MountCall { .. })),
        |rows| shape(rows).map(drop),
    )
}

#[cfg(test)]
pub(super) fn rows_text() -> &'static str {
    ROWS
}
