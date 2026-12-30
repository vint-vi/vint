//! Site rows and installation: the driver's two calls of a rasteriser.

use std::sync::atomic::Ordering::Relaxed;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{SEAM, direct};

const ROWS: &str = include_str!("../../sites/occlusion-raster.toml");

const BAD_TABLE: Refusal = Refusal::new("occlusion-raster-site-table");
const BAD_IMAGE: Refusal = Refusal::new("occlusion-raster-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("occlusion-raster-site-row");
const BAD_BYTES: Refusal = Refusal::new("occlusion-raster-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("occlusion-raster-patch-failed");
const NO_FORM: Refusal = Refusal::new("occlusion-raster-processor");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The large rasteriser's call, not the small one's.
    pub large: bool,
    /// The title's rasteriser the call reaches.
    pub target_rva: usize,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let large = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("small") => false,
        Some("large") => true,
        _ => return Err(BAD_ROW),
    };
    let target_rva = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    if call_target(rva, &entry.bytes) == Some(target_rva) { Ok(Row { rva, bytes: &entry.bytes, large, target_rva }) } else { Err(BAD_ROW) }
}

/// One call of each rasteriser, to two different functions.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    match rows {
        [a, b] if a.large != b.large && a.target_rva != b.target_rva && a.rva != b.rva => Ok(()),
        _ => Err(BAD_ROW),
    }
}

/// Which of our two forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// Sixteen samples an operation: AVX-512.
    Wide,
    /// Eight: AVX2 and FMA.
    Half,
}

/// What the driver's two calls reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Ours.
    Ours(Form),
    /// Ours and the title's, compared (measuring build).
    #[cfg(all(windows, feature = "telemetry"))]
    Beside(Form),
}

/// The form for a processor: the wide one where it can run (`wide`) and
/// the run does not ask for the other (`half_asked`), else the one of 256
/// bits where that can run (`half`). A processor with neither is refused:
/// AVX2 and FMA are the least the title itself runs on.
pub fn form(wide: bool, half: bool, half_asked: bool) -> Result<Form, Refusal> {
    match (wide && !half_asked, half) {
        (true, _) => Ok(Form::Wide),
        (false, true) => Ok(Form::Half),
        (false, false) => Err(NO_FORM),
    }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`. The form is chosen here, once, with one log
/// line; the measuring build runs ours beside the title's and compares
/// when its run holds the trial switch `occlusion-beside` on, and takes
/// the form of 256 bits on any processor when it holds `occlusion-half`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let form = form(super::wide_here(), super::half_here(), enginehook_telemetry::ab_on!("occlusion-half", false))?;
    let mode = asked(form);
    install_table(&table, image_base, observed, mode)?;
    let what = match form {
        Form::Wide => "sixteen samples an operation (AVX-512)",
        Form::Half => "eight samples an operation (AVX2, FMA)",
    };
    match mode {
        Mode::Ours(_) => tracing::info!("occlusion: our two rasterisers, {what}"),
        #[cfg(all(windows, feature = "telemetry"))]
        Mode::Beside(_) => tracing::info!("occlusion: our two rasterisers, {what}, run beside the title's and every tile is compared (occlusion-beside)"),
    }
    Ok(())
}

/// Ours alone, or beside the title's when the measuring build's run asks.
fn asked(form: Form) -> Mode {
    #[cfg(all(windows, feature = "telemetry"))]
    if enginehook_telemetry::ab_on!("occlusion-beside", false) {
        return Mode::Beside(form);
    }
    Mode::Ours(form)
}

/// [`install`] over a given table: every check before the first write, then
/// the two calls redirected.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, mode: Mode) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the spans are the rows' bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let hooks: [usize; 2] = match mode {
        Mode::Ours(Form::Wide) => [direct::small::<false> as *const () as usize, direct::large::<false> as *const () as usize],
        Mode::Ours(Form::Half) => [direct::small::<true> as *const () as usize, direct::large::<true> as *const () as usize],
        #[cfg(all(windows, feature = "telemetry"))]
        Mode::Beside(Form::Wide) => [super::beside::small::<false> as *const () as usize, super::beside::large::<false> as *const () as usize],
        #[cfg(all(windows, feature = "telemetry"))]
        Mode::Beside(Form::Half) => [super::beside::small::<true> as *const () as usize, super::beside::large::<true> as *const () as usize],
    };
    // The title's functions first: a redirected call never finds one unset.
    for row in &rows {
        if row.large { &direct::TITLE_LARGE } else { &direct::TITLE_SMALL }.store(image_base + row.target_rva, Relaxed);
    }
    for row in &rows {
        let call: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        unsafe { call_site(image_base + row.rva, call, hooks[usize::from(row.large)]) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("occlusion-raster", BAD_TABLE);
    };
    crate::audit::run("occlusion-raster", &table, image, observed, &[SEAM], REFUSALS, decode, |row| (row.rva, row.bytes.len(), true), shape)
}
