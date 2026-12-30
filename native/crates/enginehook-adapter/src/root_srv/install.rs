//! Site rows and installation of the root-SRV seam: verify every row against
//! the loaded image first, then patch; a failed patch puts back what was
//! written. No partial install.
//!
//! Forms (field `form`):
//! - `load-disp`: rewrites the disp8 of the `mov rdx,[rec+0x18]` at the row's
//!   start (fields `load_len`, `old_disp`, `new_disp`).
//! - `node-forward`: the 5-byte call of the node producer (to `callee_rva`)
//!   becomes [`node_producer`](super::hooks::node_producer), which calls the
//!   callee recorded here before the patch.
//! - `store-check`: patches nothing; a setter's store is verified.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::call_target;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_site, patch};
use enginehook_telemetry::count;

use super::decode::{Load, decode_load, patched};
use super::hooks::{CALLEE, node_producer};
use super::{
    BAD_BYTES, BAD_IMAGE, BAD_ROW, BAD_TABLE, PATCH_FAILED, SEAM,
};

const ROWS: &str = include_str!("../../sites/root-srv.toml");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Buffer-record producers: 12 calls of the engine's record writer (one
/// a tail jump) and the one call of the compute setter.
pub const LOAD_SITES: usize = 13;
/// One verified store per setter (`ctx+0xDA40`, `ctx+0xDAC0`).
pub const STORE_CHECKS: usize = 2;

#[derive(Clone, Copy)]
enum Form {
    Load { load: Load, new_disp: u8 },
    Node { callee_rva: usize },
    StoreCheck,
}

struct Row<'a> {
    rva: usize,
    bytes: &'a [u8],
    form: Form,
}

fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let int = |key: &str| {
        entry
            .fields
            .get(key)
            .and_then(|f| f.as_int())
            .and_then(|v| usize::try_from(v).ok())
    };
    let form = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("load-disp") => {
            let byte = |key: &str| int(key).and_then(|v| u8::try_from(v).ok()).ok_or(BAD_ROW);
            let (old, new) = (byte("old_disp")?, byte("new_disp")?);
            let load = decode_load(bytes, int("load_len").ok_or(BAD_ROW)?, old)?;
            Form::Load { load, new_disp: new }
        }
        Some("node-forward") => {
            let callee_rva = int("callee_rva").ok_or(BAD_ROW)?;
            if call_target(rva, bytes) != Some(callee_rva) {
                return Err(BAD_ROW);
            }
            Form::Node { callee_rva }
        }
        Some("store-check") => Form::StoreCheck,
        _ => return Err(BAD_ROW),
    };
    if entry.seam != SEAM {
        return Err(BAD_ROW);
    }
    Ok(Row { rva, bytes, form })
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
}

/// The table carries exactly the contract's rows, each RVA once.
fn shape_ok(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let count = |want: fn(&Form) -> bool| rows.iter().filter(|r| want(&r.form)).count();
    let mut rvas: Vec<usize> = rows.iter().map(|r| r.rva).collect();
    rvas.sort_unstable();
    rvas.dedup();
    if count(|f| matches!(f, Form::Load { .. })) != LOAD_SITES
        || count(|f| matches!(f, Form::Node { .. })) != 1
        || count(|f| matches!(f, Form::StoreCheck)) != STORE_CHECKS
        || rvas.len() != rows.len()
    {
        return Err(BAD_ROW);
    }
    Ok(())
}

/// Puts back, newest first, the rows an install wrote before it failed.
fn undo(done: &[(usize, &[u8], Vec<u8>)]) {
    for (at, old, new) in done.iter().rev() {
        // SAFETY: the bytes the installer wrote, before the title runs.
        let _ = unsafe { patch(*at, new, old) };
    }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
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
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape_ok(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's few bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let mut done: Vec<(usize, &[u8], Vec<u8>)> = Vec::with_capacity(rows.len());
    for row in &rows {
        let at = image_base + row.rva;
        // SAFETY: the bytes were just compared with the image and the title has
        // not started (the writers refuse otherwise).
        let result = unsafe {
            match row.form {
                Form::StoreCheck => continue,
                Form::Load { load, new_disp } => {
                    let new = patched(row.bytes, load, new_disp);
                    patch(at, row.bytes, &new).map(|()| new)
                }
                Form::Node { callee_rva } => {
                    // The callee is known before the call can reach the hook.
                    CALLEE.store(image_base + callee_rva, std::sync::atomic::Ordering::Release);
                    let Ok(original) = <&[u8; 5]>::try_from(row.bytes) else {
                        undo(&done);
                        return Err(BAD_ROW);
                    };
                    call_site(at, original, node_producer as *const () as usize)
                        .map(|()| std::slice::from_raw_parts(at as *const u8, 5).to_vec())
                }
            }
        };
        match result {
            Ok(new) => {
                count!(super::SITES_PATCHED);
                done.push((at, row.bytes, new));
            }
            Err(error) => {
                undo(&done);
                return Err(detour_failed(error));
            }
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only): the
/// same decode, shape and byte checks as [`install_table`], no patch.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("root-srv", BAD_TABLE);
    };
    crate::audit::run(
        "root-srv",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), !matches!(row.form, Form::StoreCheck)),
        shape_ok,
    )
}
