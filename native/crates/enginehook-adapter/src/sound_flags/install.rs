//! Site rows and installation: both places and the mask they read are compared
//! with the loaded image first, then the two instructions are written.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::patch;
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::{PLAIN, SEAM, TITLE};

const ROWS: &str = include_str!("../../sites/sound-flags.toml");
/// `vpand xmm1, xmm0, [rip + disp32]`, up to its displacement.
const AND: [u8; 4] = [0xC5, 0xF9, 0xDB, 0x0D];
/// `vmovd xmm0, dword ptr [rdi + disp8]`, up to its displacement: the end of
/// what the first instruction left in xmm0.
const LOAD: [u8; 4] = [0xC5, 0xF9, 0x6E, 0x47];
/// Where the `vpand` ends, which its displacement counts from.
const AND_END: usize = TITLE.len() + AND.len() + 4;

const BAD_TABLE: Refusal = Refusal::new("sound-flags-site-table");
const BAD_IMAGE: Refusal = Refusal::new("sound-flags-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("sound-flags-site-row");
const BAD_BYTES: Refusal = Refusal::new("sound-flags-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("sound-flags-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The three instructions, with the mask the second one reads.
    Flags { mask_rva: usize },
    /// The mask: only bytes 0 and 1 may have a bit set.
    Mask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
}

/// The address the `vpand` of `bytes`, which stand at `rva`, reads; `None` if
/// they are not the three instructions.
fn mask_read(rva: usize, bytes: &[u8]) -> Option<usize> {
    let rest = bytes.strip_prefix(&TITLE)?.strip_prefix(&AND)?;
    let (displacement, load) = rest.split_first_chunk::<4>()?;
    if load.len() != LOAD.len() + 1 || !load.starts_with(&LOAD) {
        return None;
    }
    (rva + AND_END).checked_add_signed(i32::from_le_bytes(*displacement) as isize)
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = entry.bytes.as_slice();
    let form = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("flags") => {
            let named = entry.fields.get("mask_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok());
            match named {
                Some(mask_rva) if mask_read(rva, bytes) == named => Form::Flags { mask_rva },
                _ => return Err(BAD_ROW),
            }
        }
        Some("mask") if bytes.len() == 16 && bytes[2..].iter().all(|&b| b == 0) => Form::Mask,
        _ => return Err(BAD_ROW),
    };
    Ok(Row { form, rva, bytes })
}

/// Two places and the one mask both read.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let [a, b, mask] = rows else { return Err(BAD_ROW) };
    let reads = Form::Flags { mask_rva: mask.rva };
    if a.form == reads && b.form == reads && mask.form == Form::Mask && a.rva != b.rva { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the spans are the rows' bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    for row in rows.iter().filter(|row| row.form != Form::Mask) {
        // SAFETY: a whole instruction just compared with the image; the title
        // has not started (the patch writer refuses otherwise).
        unsafe { patch(image_base + row.rva, &TITLE, &PLAIN) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("sound-flags", BAD_TABLE);
    };
    crate::audit::run("sound-flags", &table, image, observed, &[SEAM], REFUSALS, decode, |row| (row.rva, row.bytes.len(), row.form != Form::Mask), shape)
}
