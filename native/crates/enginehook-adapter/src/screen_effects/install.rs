//! Site rows and installation of the screen effect code patches. Only the
//! rows of an effect that is off are compared with the image; every byte is
//! compared before the first write, and a failed write is undone.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::patch;
use enginehook_settings::effects::{Effect, Effects};

use super::SEAM;

const ROWS: &str = include_str!("../../sites/screen-effects.toml");

const BAD_TABLE: Refusal = Refusal::new("screen-effects-site-table");
const BAD_IMAGE: Refusal = Refusal::new("screen-effects-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("screen-effects-site-row");
const BAD_BYTES: Refusal = Refusal::new("screen-effects-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("screen-effects-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Debug)]
pub struct Row<'a> {
    pub effect: Effect,
    pub rva: usize,
    pub bytes: &'a [u8],
    pub to: Vec<u8>,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let text = |key: &str| entry.fields.get(key).and_then(|f| f.as_str()).ok_or(BAD_ROW);
    if text("form")? != "patch" {
        return Err(BAD_ROW);
    }
    let to = install::hex_pairs(text("to")?).filter(|to| to.len() == entry.bytes.len() && *to != entry.bytes).ok_or(BAD_ROW)?;
    let key = text("effect")?;
    let effect = Effect::ALL.into_iter().find(|e| e.key() == key).ok_or(BAD_ROW)?;
    Ok(Row { effect, rva, bytes: &entry.bytes, to })
}

/// The rows of the aim vignette: two whole-instruction patches.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let aim: Vec<&Row<'_>> = rows.iter().filter(|row| row.effect == Effect::AimVignette).collect();
    let whole = rows.len() == 2
        && aim.len() == 2
        && rows.iter().all(|row| row.effect == Effect::AimVignette)
        && rows.iter().all(|row| row.to.len() == row.bytes.len() && row.to != row.bytes);
    if whole { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the patches of the effects that are off in `effects`, for the image
/// loaded at `image_base`, whose measured identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity, effects: Effects) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed, effects)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(
    table: &SiteTable,
    image_base: usize,
    observed: &ImageIdentity,
    effects: Effects,
) -> Result<(), Refusal> {
    if effects.on(Effect::AimVignette) {
        return Ok(());
    }
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    for (index, row) in rows.iter().enumerate() {
        // SAFETY: the bytes were just compared with the image, and the title
        // has not started; each row replaces whole instructions.
        if let Err(refusal) = unsafe { patch(image_base + row.rva, row.bytes, &row.to).map_err(|_| PATCH_FAILED) } {
            for done in rows[..index].iter().rev() {
                // SAFETY: a row this function wrote, put back.
                let _ = unsafe { patch(image_base + done.rva, &done.to, done.bytes) };
            }
            return Err(refusal);
        }
    }
    tracing::info!(
        patches = rows.len(),
        "screen-effects: aim vignette left out (effect_aim_vignette = off)"
    );
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only), whatever
/// the settings.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("screen-effects", BAD_TABLE);
    };
    crate::audit::run(
        "screen-effects",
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
