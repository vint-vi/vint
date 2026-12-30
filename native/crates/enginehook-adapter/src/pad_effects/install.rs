//! Site rows and installation of the pad effects: every row is compared with
//! the loaded image before the first write.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{FIRST_PAD, SEAM, SEND, send};

const ROWS: &str = include_str!("../../sites/pad-effects.toml");

const BAD_TABLE: Refusal = Refusal::new("pad-effects-site-table");
const BAD_IMAGE: Refusal = Refusal::new("pad-effects-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("pad-effects-site-row");
const BAD_BYTES: Refusal = Refusal::new("pad-effects-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("pad-effects-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The rows, by name; each once.
const NAMES: [&str; 4] = ["send_playing", "send_stopping", "send_released", "first_pad"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// A call that comes to us as it is, and where it goes (RVA).
    CallRedirect(usize),
    /// An instruction that names a variable (RVA).
    Global(usize),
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
    let what = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("call-redirect") => {
            let to = number("target_rva")?;
            if bytes.len() != 5 || call_target(rva, bytes) != Some(to) {
                return Err(BAD_ROW);
            }
            What::CallRedirect(to)
        }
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

/// Every row once, the calls all to one function, the pad row a variable.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let whole = rows.len() == NAMES.len() && NAMES.iter().all(|name| rows.iter().any(|row| row.name == *name));
    let mut calls = rows.iter().filter_map(|row| match row.what {
        What::CallRedirect(to) => Some(to),
        What::Global(_) => None,
    });
    let one = calls.next().is_some_and(|to| calls.all(|other| other == to));
    let pad = rows.iter().all(|row| (row.name == "first_pad") == matches!(row.what, What::Global(_)));
    if whole && one && pad { Ok(()) } else { Err(BAD_ROW) }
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
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    for row in &rows {
        match row.what {
            What::Global(at) => FIRST_PAD.store(image_base + at, Ordering::Release),
            What::CallRedirect(to) => SEND.store(image_base + to, Ordering::Release),
        }
    }
    for row in rows.iter().filter(|row| matches!(row.what, What::CallRedirect(_))) {
        let call: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: a direct call whose bytes were just compared, and a
        // function of its signature; the title has not started.
        unsafe { call_site(image_base + row.rva, call, send as *const () as usize) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("pad-effects", BAD_TABLE);
    };
    crate::audit::run(
        "pad-effects",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), matches!(row.what, What::CallRedirect(_))),
        shape,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_decode_to_three_calls_of_one_function_and_the_first_pad() {
        let table = SiteTable::parse(ROWS).unwrap();
        let rows: Vec<Row<'_>> = table.by_seam(SEAM).into_iter().map(decode).collect::<Result<_, _>>().unwrap();
        assert_eq!(rows.len(), table.sites.len());
        shape(&rows).unwrap();
        let what = |name: &str| rows.iter().find(|row| row.name == name).unwrap().what;
        for call in ["send_playing", "send_stopping", "send_released"] {
            assert_eq!(what(call), What::CallRedirect(0x74ace0));
        }
        assert_eq!(what("first_pad"), What::Global(0x9ab1ce0));
    }

    #[test]
    fn a_row_missing_or_of_the_wrong_form_is_refused_by_name() {
        let table = SiteTable::parse(ROWS).unwrap();
        let mut rows: Vec<Row<'_>> = table.by_seam(SEAM).into_iter().map(decode).collect::<Result<_, _>>().unwrap();
        let last = rows.pop().unwrap();
        assert_eq!(shape(&rows), Err(BAD_ROW));
        rows.push(Row { what: What::CallRedirect(0x74ace0), ..last });
        assert_eq!(shape(&rows), Err(BAD_ROW), "the pad row must name a variable");
        rows[0].what = What::CallRedirect(0x74ace1);
        assert_eq!(shape(&rows), Err(BAD_ROW));
    }

    #[test]
    fn another_image_is_refused_before_any_write() {
        let table = SiteTable::parse(ROWS).unwrap();
        let other = ImageIdentity { blake3: "0".repeat(64), ..table.image.clone() };
        assert_eq!(install_table(&table, 0, &other), Err(BAD_IMAGE));
    }
}
