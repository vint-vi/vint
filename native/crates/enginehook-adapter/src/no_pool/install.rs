//! Site rows and installation of the page-pool seams: verify every row
//! against the loaded image first, then patch; no partial install.
//!
//! Patch forms (field `form` of a row):
//! - `never-taken`: a 6-byte `jnz rel32` becomes a 6-byte NOP.
//! - `answer-zero`: the 5-byte thunk becomes `xor eax,eax; ret` + 2 traps.
//! - `getter-redirect`: the whole 8-byte getter (`mov rax,[rip+d]; ret`) is
//!   replaced by `jmp rel32` to our function (`enginehook_seam::replace`;
//!   the rest of the getter is padding that the jump overwrites with traps).
//! - `entry-tripwire`: the function's first eight bytes (four pushes) are
//!   replaced the same way by a jump to the tripwire.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, patch, replace};

use super::{SEAM_ARENA, SEAM_BUDGET, SEAM_POOL, SEAM_ROUTE, budget_size, budget_used, tripwire};

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/page-pool.toml");

/// Rows the table must carry: one per site of the contract.
pub const ROW_COUNT: usize = 7;

/// The seams the rows belong to.
const SEAMS: [&str; 4] = [SEAM_POOL, SEAM_ROUTE, SEAM_BUDGET, SEAM_ARENA];

const BAD_TABLE: Refusal = Refusal::new("page-pool-site-table");
const BAD_IMAGE: Refusal = Refusal::new("page-pool-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("page-pool-site-row");
const BAD_BYTES: Refusal = Refusal::new("page-pool-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("page-pool-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `nop dword ptr [rax+rax+0]; ` the 6-byte NOP (`66 0f 1f 44 00 00`).
pub const NOP6: [u8; 6] = [0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00];
/// `xor eax,eax; ret; int3; int3`: the thunk answering 0 ("direct").
pub const ANSWER_ZERO: [u8; 5] = [0x31, 0xC0, 0xC3, 0xCC, 0xCC];

enum Form {
    NeverTaken,
    AnswerZero,
    Getter { index: usize },
    Tripwire { index: usize },
}

struct Row<'a> {
    rva: usize,
    bytes: &'a [u8],
    form: Form,
}

fn int(entry: &SiteEntry, key: &str) -> Option<usize> {
    usize::try_from(entry.fields.get(key)?.as_int()?).ok()
}

fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let len = entry.bytes.len();
    let form = match entry.fields.get("form").and_then(|field| field.as_str()) {
        Some("never-taken") => {
            if len != 6 || entry.bytes[..2] != [0x0F, 0x85] {
                return Err(BAD_ROW);
            }
            Form::NeverTaken
        }
        Some("answer-zero") => {
            if len != 5 || entry.bytes[0] != 0xE9 {
                return Err(BAD_ROW);
            }
            Form::AnswerZero
        }
        Some("getter-redirect") => {
            // `mov rax,[rip+disp32]; ret`.
            if len != 8 || entry.bytes[..3] != [0x48, 0x8B, 0x05] || entry.bytes[7] != 0xC3 {
                return Err(BAD_ROW);
            }
            Form::Getter {
                index: int(entry, "getter").filter(|i| *i < 2).ok_or(BAD_ROW)?,
            }
        }
        Some("entry-tripwire") => {
            if !(5..=15).contains(&len) {
                return Err(BAD_ROW);
            }
            let index = int(entry, "tripwire")
                .filter(|i| *i < super::TRIPWIRES.len())
                .ok_or(BAD_ROW)?;
            if entry.seam != super::TRIPWIRES[index].0 {
                return Err(BAD_ROW);
            }
            Form::Tripwire { index }
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row {
        rva,
        bytes: &entry.bytes,
        form,
    })
}

/// The row set of the contract: the boot test, the thunk, each getter and
/// each tripwire exactly once. Two rows of one getter or tripwire index would
/// leave the other engine function unanswered.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let count = |want: &dyn Fn(&Form) -> bool| rows.iter().filter(|row| want(&row.form)).count();
    let ok = rows.len() == ROW_COUNT
        && count(&|f| matches!(f, Form::NeverTaken)) == 1
        && count(&|f| matches!(f, Form::AnswerZero)) == 1
        && (0..2).all(|i| count(&|f| matches!(f, Form::Getter { index } if *index == i)) == 1)
        && (0..super::TRIPWIRES.len())
            .all(|i| count(&|f| matches!(f, Form::Tripwire { index } if *index == i)) == 1);
    if ok { Ok(()) } else { Err(BAD_ROW) }
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
}

fn tripwire_hook(index: usize) -> Result<usize, Refusal> {
    Ok(match index {
        0 => tripwire::<0> as *const () as usize,
        1 => tripwire::<1> as *const () as usize,
        2 => super::arena_tripwire as *const () as usize,
        _ => return Err(BAD_ROW),
    })
}

/// Patches one verified row; returns the bytes now at the site.
///
/// # Safety
/// `image_base + row.rva` holds `row.bytes` and no thread executes them.
unsafe fn apply(image_base: usize, row: &Row<'_>) -> Result<Vec<u8>, Refusal> {
    let at = image_base + row.rva;
    // SAFETY: by this function's contract.
    unsafe {
        match row.form {
            Form::NeverTaken => patch(at, row.bytes, &NOP6).map_err(detour_failed)?,
            Form::AnswerZero => patch(at, row.bytes, &ANSWER_ZERO).map_err(detour_failed)?,
            Form::Getter { index } => {
                let hook = if index == 0 {
                    budget_size as *const () as usize
                } else {
                    budget_used as *const () as usize
                };
                replace(at, row.bytes, hook).map_err(detour_failed)?;
            }
            Form::Tripwire { index } => {
                replace(at, row.bytes, tripwire_hook(index)?).map_err(detour_failed)?;
            }
        }
        Ok(std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec())
    }
}

/// Installs the seams on the image loaded at `image_base`, whose measured
/// identity is `observed`. Every row is checked (table, image, bytes in
/// memory) before the first byte is written; a patch that fails after that
/// puts back what was written. Nothing runs of the old path.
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
    let rows: Vec<Row<'_>> = install::rows(table, observed, &SEAMS, REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the site is read for its
    // whole window, which `decode` bounded to a few bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    super::IMAGE_BASE.store(image_base, std::sync::atomic::Ordering::Relaxed);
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
        return crate::audit::Audit::refused("no-pool", BAD_TABLE);
    };
    crate::audit::run(
        "no-pool",
        &table,
        image,
        observed,
        &SEAMS,
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        shape,
    )
}
