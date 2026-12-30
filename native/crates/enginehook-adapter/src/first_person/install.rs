//! Site rows and installation of the first person view: every row is compared
//! with the loaded image before the first write.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_stub, call_target};

use super::flash::{self, camera_effect};
use super::lens::{self, camera_hand_over};
use super::{ASKED, SEAM, toggle_query};

const ROWS: &str = include_str!("../../sites/first-person.toml");

const BAD_TABLE: Refusal = Refusal::new("first-person-site-table");
const BAD_IMAGE: Refusal = Refusal::new("first-person-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("first-person-site-row");
const BAD_BYTES: Refusal = Refusal::new("first-person-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("first-person-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The rows, by name; each once.
const NAMES: [&str; 7] = [
    "toggle_query",
    "camera_hand_over",
    "camera_class",
    "camera_count",
    "director_count",
    "camera_effect",
    "camera_manager",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// A call made with the view object in `rsi`, and where it goes (RVA).
    CallWithView(usize),
    /// A call that comes to us as it is, and where it goes (RVA).
    CallRedirect(usize),
    /// An instruction that names a variable (RVA).
    Global(usize),
}

impl What {
    fn writes(self) -> bool {
        !matches!(self, What::Global(_))
    }
}

#[derive(Debug)]
pub struct Row<'a> {
    pub(super) name: &'a str,
    pub(super) rva: usize,
    pub(super) bytes: &'a [u8],
    pub(super) what: What,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let number = |key: &str| {
        entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
    };
    let bytes = &entry.bytes[..];
    let call = || {
        let to = number("target_rva")?;
        if bytes.len() == 5 && call_target(rva, bytes) == Some(to) { Ok(to) } else { Err(BAD_ROW) }
    };
    let what = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("call-with-view") => What::CallWithView(call()?),
        Some("call-redirect") => What::CallRedirect(call()?),
        Some("global") => {
            let (operand, instruction, to) = (number("operand")?, number("instruction")?, number("global_rva")?);
            let relative = bytes.get(operand..operand.saturating_add(4)).ok_or(BAD_ROW)?;
            let relative = i32::from_le_bytes(relative.try_into().map_err(|_| BAD_ROW)?);
            let next = i64::try_from(rva + instruction).map_err(|_| BAD_ROW)?;
            if instruction != bytes.len() || usize::try_from(next + i64::from(relative)) != Ok(to) {
                return Err(BAD_ROW);
            }
            What::Global(to)
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row { name: &entry.name, rva, bytes, what })
}

fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let whole = rows.len() == NAMES.len() && NAMES.iter().all(|name| rows.iter().any(|row| row.name == *name));
    if whole { Ok(()) } else { Err(BAD_ROW) }
}

/// `mov r9, rsi; mov rax, hook; jmp rax`: the view object as the fourth
/// argument, then our function in place of the title's, which returns to the
/// caller. Both registers are free across the call.
pub(super) fn stub(hook: usize) -> [u8; 15] {
    let mut code = [0x49, 0x89, 0xF1, 0x48, 0xB8, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xE0];
    code[5..13].copy_from_slice(&(hook as u64).to_le_bytes());
    code
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`. The setting is read as the game runs.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    for row in &rows {
        let to = match row.name {
            "camera_class" => &lens::ENGINE.class,
            "camera_count" => &lens::ENGINE.cameras,
            "director_count" => &lens::ENGINE.directors,
            "camera_manager" => &flash::MANAGER,
            _ => continue,
        };
        let What::Global(at) = row.what else { return Err(BAD_ROW) };
        to.store(image_base + at, Ordering::Release);
    }
    rows.iter().filter(|row| row.what.writes()).try_for_each(|row| write(row, image_base))
}

/// Writes one row, whose bytes were just compared with the image.
fn write(row: &Row<'_>, image_base: usize) -> Result<(), Refusal> {
    let at = image_base + row.rva;
    let done = match row.what {
        What::CallWithView(to) => {
            ASKED.store(image_base + to, Ordering::Release);
            // SAFETY: a whole direct call no branch enters in the middle; the
            // stub keeps every register the call's own function keeps; the
            // title has not started.
            unsafe { call_stub(at, row.bytes, &stub(toggle_query as *const () as usize)) }
        }
        What::CallRedirect(to) => {
            let (original, ours) = match row.name {
                "camera_hand_over" => (&lens::ENGINE.commit, camera_hand_over as *const () as usize),
                "camera_effect" => (&flash::PLAY, camera_effect as *const () as usize),
                _ => return Err(BAD_ROW),
            };
            original.store(image_base + to, Ordering::Release);
            let call: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
            // SAFETY: a direct call, and a function of its signature; the
            // title has not started.
            unsafe { call_site(at, call, ours) }
        }
        What::Global(_) => return Ok(()),
    };
    done.map_err(|_| PATCH_FAILED)
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("first-person", BAD_TABLE);
    };
    crate::audit::run(
        "first-person",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), row.what.writes()),
        shape,
    )
}
