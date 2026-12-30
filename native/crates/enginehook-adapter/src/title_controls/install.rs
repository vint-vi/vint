//! Site rows and installation of the title-controls seam: all rows are
//! verified against the loaded image, then the three calls are redirected.
//!
//! Form `call-redirect`: a 5-byte `call rel32`; the address its row gives
//! (`commit_rva`, `shown_rva` or `round_end_rva`) must equal the call's own
//! target. Form `callee`: the entry of an engine function the hook
//! calls. Form `global`: a 7-byte `lea rcx, [rip+x]`; `global_rva` must equal
//! the address it loads.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{ENGINE, SEAM, commit, offered};

const ROWS: &str = include_str!("../../sites/title-controls.toml");

const BAD_TABLE: Refusal = Refusal::new("title-controls-site-table");
const BAD_IMAGE: Refusal = Refusal::new("title-controls-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("title-controls-site-row");
const BAD_BYTES: Refusal = Refusal::new("title-controls-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("title-controls-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// The calls that are redirected, with the function each reaches: the
    /// commit of the controls, the one for each shown prompt and the one after
    /// the last of them.
    Commit(usize),
    PromptShown(usize),
    RoundEnd(usize),
    SetValue,
    FindControl,
    /// How the player reels in, by the title's settings.
    ReelSetting,
    /// Whom the title would switch to.
    Partner,
    /// The control manager's address (RVA).
    Manager(usize),
}

impl What {
    fn is_call(self) -> bool {
        matches!(self, What::Commit(_) | What::PromptShown(_) | What::RoundEnd(_))
    }
}

pub struct Row<'a> {
    pub(super) rva: usize,
    pub(super) bytes: &'a [u8],
    pub(super) what: What,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let text = |key: &str| entry.fields.get(key).and_then(|f| f.as_str());
    let address = |key: &str| {
        entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
    };
    let bytes = &entry.bytes[..];
    let what = match (text("form"), text("callee"), text("global")) {
        (Some("call-redirect"), None, None) => {
            let calls: [(&str, fn(usize) -> What); 3] =
                [("commit_rva", What::Commit), ("shown_rva", What::PromptShown), ("round_end_rva", What::RoundEnd)];
            let (key, what) = calls.into_iter().find(|(key, _)| entry.fields.contains_key(*key)).ok_or(BAD_ROW)?;
            let to = address(key)?;
            if bytes.len() != 5 || call_target(rva, bytes) != Some(to) {
                return Err(BAD_ROW);
            }
            what(to)
        }
        (Some("callee"), Some("set-value"), None) => What::SetValue,
        (Some("callee"), Some("find-control"), None) => What::FindControl,
        (Some("callee"), Some("reel-setting"), None) => What::ReelSetting,
        (Some("callee"), Some("partner"), None) => What::Partner,
        (Some("global"), None, Some("manager")) => {
            let to = address("global_rva")?;
            let [0x48, 0x8D, 0x0D, a, b, c, d] = *bytes else {
                return Err(BAD_ROW);
            };
            let from = i64::try_from(rva + bytes.len()).map_err(|_| BAD_ROW)?;
            if usize::try_from(from + i64::from(i32::from_le_bytes([a, b, c, d]))) != Ok(to) {
                return Err(BAD_ROW);
            }
            What::Manager(to)
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, what })
}

/// One row of each kind.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let kinds: std::collections::HashSet<_> = rows.iter().map(|row| std::mem::discriminant(&row.what)).collect();
    if rows.len() == 8 && kinds.len() == 8 { Ok(()) } else { Err(BAD_ROW) }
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
    let mut calls: Vec<(usize, &[u8; 5], usize)> = Vec::new();
    for row in &rows {
        if row.what.is_call() {
            let hook = match row.what {
                What::PromptShown(_) => offered::prompt_shown as *const () as usize,
                What::RoundEnd(_) => offered::round_end as *const () as usize,
                _ => commit as *const () as usize,
            };
            calls.push((image_base + row.rva, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook));
        }
        let (to, address) = match row.what {
            What::Commit(target) => (&ENGINE.commit, target),
            What::PromptShown(target) => (&offered::SHOWN, target),
            What::RoundEnd(target) => (&offered::ROUND_END, target),
            What::SetValue => (&ENGINE.set, row.rva),
            What::FindControl => (&ENGINE.find, row.rva),
            What::ReelSetting => (&ENGINE.reel_setting, row.rva),
            What::Partner => (&ENGINE.partner, row.rva),
            What::Manager(target) => (&ENGINE.manager, target),
        };
        to.store(image_base + address, Ordering::Release);
    }
    for (at, old, hook) in calls {
        // SAFETY: bytes just compared with the image; the title has not started
        // (the patch writer refuses otherwise).
        unsafe { call_site(at, old, hook) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("title-controls", BAD_TABLE);
    };
    crate::audit::run(
        "title-controls",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), row.what.is_call()),
        shape,
    )
}
