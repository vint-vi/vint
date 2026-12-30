//! Site rows and installation of the CPU allocation call sites: verify every row against
//! the loaded image first, then patch; no partial install.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_site, call_stub, patch};

use super::arena_buffer::{SEAM_ARENA, arena_alloc, arena_free};
use super::audio::{SEAM_AUDIO, audio_alloc, audio_free};
use super::fxdb::{SEAM_FXDB, fxdb_alloc, fxdb_free};
use super::scratch::{SEAM_SCRATCH, scratch_alloc, scratch_free};
use super::{SEAM_HEAP, SEAM_PAGES, heap_alloc, heap_free};
use crate::cpu_heaps::far_jump;

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/cpu-alloc-sites.toml");

const BAD_TABLE: Refusal = Refusal::new("cpu-alloc-sites-site-table");
const BAD_IMAGE: Refusal = Refusal::new("cpu-alloc-sites-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("cpu-alloc-sites-site-row");
const BAD_BYTES: Refusal = Refusal::new("cpu-alloc-sites-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("cpu-alloc-sites-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Every seam of the table.
const SEAMS: [&str; 6] = [SEAM_HEAP, SEAM_PAGES, SEAM_SCRATCH, SEAM_FXDB, SEAM_ARENA, SEAM_AUDIO];

/// The 5-byte `nop` (`0f 1f 44 00 00`) that takes the place of a skipped call.
pub(super) const NOP5: [u8; 5] = [0x0F, 0x1F, 0x44, 0x00, 0x00];

/// One row decoded: what replaces the call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Form {
    /// `call rel32` of the heap request, redirected to `heap_alloc`.
    HeapAlloc,
    /// `call [rip+disp]` of the heap release, redirected to `heap_free`.
    HeapFree,
    /// `call rel32` of the physical-page table request, replaced by a
    /// 5-byte `nop`: the call is not made.
    PagesSkip,
    /// `call rel32` of the arena host-block request, redirected to
    /// `scratch_alloc`.
    ScratchAlloc,
    /// `call rel32` of the arena free of that block, redirected to
    /// `scratch_free`.
    ScratchFree,
    /// `call rel32` of the fxdb holder's arena block request, redirected to
    /// `fxdb_alloc`.
    FxdbAlloc,
    /// `call rel32` of the holder's arena free, redirected to `fxdb_free`.
    FxdbFree,
    /// `call rel32` of the booked arena block request, redirected to
    /// `arena_alloc`.
    ArenaAlloc,
    /// `call rel32` of the booked arena block free, redirected to
    /// `arena_free`.
    ArenaFree,
    /// `call rel32` of an audio block request, redirected to `audio_alloc`
    /// (two rows: the first and the second block).
    AudioAlloc,
    /// `call [rip+disp]` of an audio block release, redirected to
    /// `audio_free` (two rows).
    AudioFree,
}

/// Every form with the number of rows it has.
const FORMS: [(Form, usize); 11] = [
    (Form::HeapAlloc, 1),
    (Form::HeapFree, 1),
    (Form::PagesSkip, 1),
    (Form::ScratchAlloc, 1),
    (Form::ScratchFree, 1),
    (Form::FxdbAlloc, 1),
    (Form::FxdbFree, 1),
    (Form::ArenaAlloc, 1),
    (Form::ArenaFree, 1),
    (Form::AudioAlloc, 2),
    (Form::AudioFree, 2),
];

pub(super) struct Row<'a> {
    pub(super) rva: usize,
    pub(super) bytes: &'a [u8],
    pub(super) form: Form,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let direct_call = bytes.len() == 5 && bytes[0] == 0xE8;
    let indirect_call = bytes.len() == 6 && bytes[..2] == [0xFF, 0x15];
    let form = match (
        entry.seam.as_str(),
        entry.fields.get("form").and_then(|field| field.as_str()),
    ) {
        (SEAM_HEAP, Some("call-redirect")) if direct_call => Form::HeapAlloc,
        (SEAM_HEAP, Some("indirect-call-redirect")) if indirect_call => Form::HeapFree,
        (SEAM_PAGES, Some("call-skip")) if direct_call => Form::PagesSkip,
        (SEAM_SCRATCH, Some("call-redirect")) if direct_call => Form::ScratchAlloc,
        (SEAM_SCRATCH, Some("release-call-redirect")) if direct_call => Form::ScratchFree,
        (SEAM_FXDB, Some("call-redirect")) if direct_call => Form::FxdbAlloc,
        (SEAM_FXDB, Some("release-call-redirect")) if direct_call => Form::FxdbFree,
        (SEAM_ARENA, Some("call-redirect")) if direct_call => Form::ArenaAlloc,
        (SEAM_ARENA, Some("release-call-redirect")) if direct_call => Form::ArenaFree,
        (SEAM_AUDIO, Some("call-redirect")) if direct_call => Form::AudioAlloc,
        (SEAM_AUDIO, Some("indirect-call-redirect")) if indirect_call => Form::AudioFree,
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, form })
}

/// Each form present exactly as often as `FORMS` says.
pub(super) fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let count = |form| rows.iter().filter(|row| row.form == form).count();
    let expected: usize = FORMS.iter().map(|(_, n)| n).sum();
    if FORMS.into_iter().all(|(form, n)| count(form) == n) && rows.len() == expected {
        Ok(())
    } else {
        Err(BAD_ROW)
    }
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
}

/// Patches one verified row.
///
/// # Safety
/// `image_base + row.rva` holds `row.bytes` and no thread executes them.
unsafe fn apply(image_base: usize, row: &Row<'_>) -> Result<Vec<u8>, Refusal> {
    let at = image_base + row.rva;
    // SAFETY: by this function's contract.
    unsafe {
        match row.form {
            Form::HeapAlloc => {
                let hook = heap_alloc as *const () as usize;
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook)
                    .map_err(detour_failed)?;
            }
            Form::ScratchAlloc
            | Form::ScratchFree
            | Form::FxdbAlloc
            | Form::FxdbFree
            | Form::ArenaAlloc
            | Form::ArenaFree => {
                let hook = match row.form {
                    Form::ScratchAlloc => scratch_alloc as *const () as usize,
                    Form::ScratchFree => scratch_free as *const () as usize,
                    Form::FxdbAlloc => fxdb_alloc as *const () as usize,
                    Form::ArenaAlloc => arena_alloc as *const () as usize,
                    Form::ArenaFree => arena_free as *const () as usize,
                    _ => fxdb_free as *const () as usize,
                };
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook)
                    .map_err(detour_failed)?;
            }
            Form::PagesSkip => {
                patch(at, row.bytes, &NOP5).map_err(detour_failed)?;
            }
            Form::HeapFree => {
                call_stub(at, row.bytes, &far_jump(heap_free as *const () as usize))
                    .map_err(detour_failed)?;
            }
            Form::AudioAlloc => {
                let hook = audio_alloc as *const () as usize;
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook)
                    .map_err(detour_failed)?;
            }
            Form::AudioFree => {
                call_stub(at, row.bytes, &far_jump(audio_free as *const () as usize))
                    .map_err(detour_failed)?;
            }
        }
        Ok(std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec())
    }
}

/// Installs the CPU allocation call-site seams on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table (the compiled-in one in the product).
pub fn install_table(
    table: &SiteTable,
    image_base: usize,
    observed: &ImageIdentity,
) -> Result<(), Refusal> {
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    let rows: Vec<Row<'_>> = table
        .sites
        .iter()
        .filter(|site| SEAMS.contains(&site.seam.as_str()))
        .map(decode)
        .collect::<Result<_, _>>()?;
    if rows.len() != table.sites.len() {
        return Err(BAD_ROW);
    }
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window was bounded by
    // `decode` to a few bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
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

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("cpu-alloc-sites", BAD_TABLE);
    };
    crate::audit::run(
        "cpu-alloc-sites",
        &table,
        image,
        observed,
        &SEAMS,
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        |rows| shape(rows),
    )
}
