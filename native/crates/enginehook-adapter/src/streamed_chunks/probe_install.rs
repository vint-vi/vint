//! Site rows and installation of the chunk probe (diagnostic build only): the
//! 30 non-TxdStore calls of an engine function, each redirected to its own
//! store hook (`probe::HOOKS`). Every row is verified against the loaded image
//! before any is patched; no partial install.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, patch};

use super::probe::{self, HOOKS, SEAM};
use super::placed::TXD_STORE;

/// The probe's rows, compiled in only in the probe build.
pub(super) const ROWS: &str = include_str!("../../sites/chunk-probe.toml");

const BAD_TABLE: Refusal = Refusal::new("chunk-probe-site-table");
const BAD_IMAGE: Refusal = Refusal::new("chunk-probe-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("chunk-probe-site-row");
const BAD_BYTES: Refusal = Refusal::new("chunk-probe-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("chunk-probe-patch-failed");

/// One decoded row: the `call rel32` of an engine function and the place
/// function holding it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Row<'a> {
    pub(super) rva: usize,
    pub(super) bytes: &'a [u8; 5],
    pub(super) place_rva: usize,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    if entry.seam != SEAM {
        return Err(BAD_ROW);
    }
    if entry.fields.get("form").and_then(|field| field.as_str()) != Some("store-placed") {
        return Err(BAD_ROW);
    }
    let bytes: &[u8; 5] = entry.bytes[..].try_into().map_err(|_| BAD_ROW)?;
    if bytes[0] != 0xE8 {
        return Err(BAD_ROW);
    }
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let place_rva = entry
        .fields
        .get("place_rva")
        .and_then(|field| field.as_int())
        .and_then(|place| usize::try_from(place).ok())
        .filter(|&place| place < rva)
        .ok_or(BAD_ROW)?;
    Ok(Row { rva, bytes, place_rva })
}

/// Every row of the table, exactly one per store hook, at distinct sites.
pub(super) fn rows(table: &SiteTable) -> Result<Vec<Row<'_>>, Refusal> {
    let rows: Vec<Row<'_>> = table.sites.iter().map(decode).collect::<Result<_, _>>()?;
    let mut sites: Vec<usize> = rows.iter().map(|row| row.rva).collect();
    sites.sort_unstable();
    sites.dedup();
    if rows.len() != HOOKS.len() || sites.len() != rows.len() {
        return Err(BAD_ROW);
    }
    Ok(rows)
}

/// Installs the probe on the image at `image_base`; `txd_site` is the
/// TxdStore's call (patched by the chunk seam itself).
pub(super) fn install(image_base: usize, observed: &ImageIdentity, txd_site: usize) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    let rows = rows(&table)?;
    for row in &rows {
        // SAFETY: the loaded image; `decode` bounded each row to five bytes.
        let live = unsafe { std::slice::from_raw_parts((image_base + row.rva) as *const u8, 5) };
        if live != row.bytes {
            return Err(BAD_BYTES);
        }
    }
    probe::name_store(usize::from(TXD_STORE), txd_site, 0);
    for (store, row) in rows.iter().enumerate() {
        probe::name_store(store + 1, image_base + row.rva, image_base + row.place_rva);
    }
    probe::arm()?;
    let mut done: Vec<(usize, &[u8; 5], Vec<u8>)> = Vec::with_capacity(rows.len());
    for (row, hook) in rows.iter().zip(HOOKS) {
        let at = image_base + row.rva;
        // SAFETY: the bytes were just compared with the image and the title
        // has not started (the patch writers refuse otherwise).
        match unsafe { call_site(at, row.bytes, hook as *const () as usize) } {
            Ok(()) => {
                // SAFETY: the five bytes just written.
                let new = unsafe { std::slice::from_raw_parts(at as *const u8, 5) }.to_vec();
                done.push((at, row.bytes, new));
            }
            Err(_) => {
                for (at, old, new) in done.iter().rev() {
                    // SAFETY: the bytes this function wrote, put back.
                    let _ = unsafe { patch(*at, new, &old[..]) };
                }
                return Err(PATCH_FAILED);
            }
        }
    }
    tracing::warn!(
        target: "enginehook::chunk_probe",
        stores = rows.len() + 1,
        "chunk probe armed: class-B chunks become inaccessible after their store's place"
    );
    Ok(())
}
