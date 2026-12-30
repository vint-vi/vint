//! Seam `create/texture-view`: the engine's SRV builders always take their
//! resource arm (device slot `0x90`). Rows in `sites/texture-views.toml`.
//!
//! Every native texture and buffer has `+0x20` (the native resource), so the
//! engine's own `0x90` arm is complete; the GPU-address arm (slot `0x230`)
//! cannot describe a native texture. Each row turns the state-slot `jb rel32`
//! into `nop; jmp rel32` with the same target. Verify every row against the
//! image, then patch; a failing patch puts back what was written.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::patch;

/// Seam of the SRV route rewrite.
pub const SEAM_VIEW: &str = "create/texture-view";

/// The site rows, compiled in next to the code that gives them meaning.
pub(super) const ROWS: &str = include_str!("../../sites/texture-views.toml");

/// The seven state-slot branches (five in four view functions).
pub const BRANCH_SITES: usize = 7;
/// The format-override arm of `texture_update` (the GPU-address route)
/// retargeted to the same function's `0x90` arm: the arm has already written
/// the declared view format into the view record, and the native texture was
/// made castable to it at create.
pub const RETARGET_SITES: usize = 1;

const BAD_TABLE: Refusal = Refusal::new("texture-view-site-table");
const BAD_IMAGE: Refusal = Refusal::new("texture-view-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("texture-view-site-row");
const BAD_BYTES: Refusal = Refusal::new("texture-view-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("texture-view-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// One verified row: where, the whole instruction there and its rewrite
/// (same length).
pub(super) struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub new: Vec<u8>,
    /// `true` for a `branch-always` row, `false` for a `jump-retarget` one.
    pub branch: bool,
}

/// Decodes one row of seam `create/texture-view`: form `branch-always`, a
/// whole `jb rel32` (`0f 82 d32`); or form `jump-retarget`, a whole
/// `jmp rel32` (`e9 d32`) and the field `target` (an RVA).
pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let form = entry.fields.get("form").and_then(|field| field.as_str());
    let bytes = &entry.bytes[..];
    if entry.seam != SEAM_VIEW {
        return Err(BAD_ROW);
    }
    match form {
        Some("branch-always") if bytes.len() == 6 && bytes[..2] == [0x0F, 0x82] => {
            // `90 e9 d32`: the jmp starts one byte later and ends where the
            // jb did, so the displacement is unchanged.
            let new = vec![0x90, 0xE9, bytes[2], bytes[3], bytes[4], bytes[5]];
            Ok(Row { rva, bytes, new, branch: true })
        }
        Some("jump-retarget") if bytes.len() == 5 && bytes[0] == 0xE9 => {
            let target = entry
                .fields
                .get("target")
                .and_then(|field| field.as_int())
                .and_then(|t| i64::try_from(t).ok())
                .ok_or(BAD_ROW)?;
            let disp = i32::try_from(target - (rva as i64 + 5)).map_err(|_| BAD_ROW)?;
            let mut new = vec![0xE9];
            new.extend_from_slice(&disp.to_le_bytes());
            Ok(Row { rva, bytes, new, branch: false })
        }
        _ => Err(BAD_ROW),
    }
}

fn counts_match(rows: &[Row<'_>]) -> bool {
    let branches = rows.iter().filter(|row| row.branch).count();
    branches == BRANCH_SITES && rows.len() - branches == RETARGET_SITES
}

/// Installs the rows on the image at `image_base`; `observed` is its
/// measured identity. Returns what to put back if a later seam refuses.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<Installed, Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// The rows written: `(address, old, new)`.
pub struct Installed(Vec<(usize, Vec<u8>, Vec<u8>)>);

impl Installed {
    /// Puts the original branches back (a later row of the boot refused).
    pub fn undo(self) {
        for (at, old, new) in self.0.iter().rev() {
            // SAFETY: the bytes `install_table` wrote, put back before the
            // title runs.
            let _ = unsafe { patch(*at, new, old) };
        }
    }
}

/// [`install`] over a given table.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<Installed, Refusal> {
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    let rows: Vec<Row<'_>> = table.by_seam(SEAM_VIEW).map(decode).collect::<Result<_, _>>()?;
    if rows.len() != table.sites.len() || !counts_match(&rows) {
        return Err(BAD_ROW);
    }
    // SAFETY: a caller-supplied loaded image; the row's bytes long.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let mut done = Installed(Vec::with_capacity(rows.len()));
    for row in &rows {
        let at = image_base + row.rva;
        // SAFETY: the bytes were just compared with the image; one whole
        // instruction replaced by code of the same total length.
        match unsafe { patch(at, row.bytes, &row.new) } {
            Ok(()) => done.0.push((at, row.bytes.to_vec(), row.new.clone())),
            Err(_) => {
                done.undo();
                return Err(PATCH_FAILED);
            }
        }
    }
    Ok(done)
}

/// Offline audit of the compiled-in rows against `image` (read-only): the
/// same decode, count and byte checks as [`install_table`], no patch.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("texture-views", BAD_TABLE);
    };
    crate::audit::run(
        "texture-views",
        &table,
        image,
        observed,
        &[SEAM_VIEW],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        |rows| if counts_match(rows) { Ok(()) } else { Err(BAD_ROW) },
    )
}
