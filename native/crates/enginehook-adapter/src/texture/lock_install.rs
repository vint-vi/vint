//! Site row and installation of the `lock/texture` unlock: verify the row
//! against the loaded image, then replace the engine's unlock. Row in
//! `sites/texture-lock.toml`.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{patch, replace};

use super::lock::{SEAM_LOCK, resource_unlock};

/// The site row, compiled in next to the code that gives it meaning.
pub(super) const ROWS: &str = include_str!("../../sites/texture-lock.toml");

const BAD_TABLE: Refusal = Refusal::new("texture-lock-site-table");
const BAD_IMAGE: Refusal = Refusal::new("texture-lock-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("texture-lock-site-row");
const BAD_BYTES: Refusal = Refusal::new("texture-lock-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("texture-lock-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// One verified row: the unlock's entry bytes.
pub(super) struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
}

/// Decodes the one row: seam `lock/texture`, form `unlock-replace`, whole
/// instructions of five bytes or more.
pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let form = entry.fields.get("form").and_then(|field| field.as_str());
    if entry.seam != SEAM_LOCK || form != Some("unlock-replace") || entry.bytes.len() < 5 {
        return Err(BAD_ROW);
    }
    Ok(Row { rva, bytes: &entry.bytes[..] })
}

/// What the install wrote, to put back if a later seam of the boot refuses.
pub struct Installed(Option<(usize, Vec<u8>, Vec<u8>)>);

impl Installed {
    pub fn undo(self) {
        if let Some((at, old, new)) = self.0 {
            // SAFETY: the bytes `install_table` wrote, put back before the
            // title runs.
            let _ = unsafe { patch(at, &new, &old) };
        }
    }
}

/// Installs the unlock on the image at `image_base` (identity `observed`).
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<Installed, Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<Installed, Refusal> {
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    let rows: Vec<Row<'_>> = table.by_seam(SEAM_LOCK).map(decode).collect::<Result<_, _>>()?;
    let [row] = rows.as_slice() else { return Err(BAD_ROW) };
    if table.sites.len() != 1 {
        return Err(BAD_ROW);
    }
    let at = image_base + row.rva;
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, [(row.rva, row.bytes)], REFUSALS) }?;
    // SAFETY: the bytes were just compared with the image, the title has not
    // started, and the native unlock does all the engine's unlock did that
    // its callers rely on (every native lock leaves nothing to unmap).
    unsafe { replace(at, row.bytes, resource_unlock as *const () as usize) }.map_err(|_| PATCH_FAILED)?;
    // SAFETY: the window just written.
    let new = unsafe { std::slice::from_raw_parts(at as *const u8, row.bytes.len()) }.to_vec();
    Ok(Installed(Some((at, row.bytes.to_vec(), new))))
}

/// Offline audit of the compiled-in row against `image` (read-only): the
/// same decode, count and byte checks as [`install_table`], no patch.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("texture-lock", BAD_TABLE);
    };
    crate::audit::run(
        "texture-lock",
        &table,
        image,
        observed,
        &[SEAM_LOCK],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        |rows| if rows.len() == 1 { Ok(()) } else { Err(BAD_ROW) },
    )
}
