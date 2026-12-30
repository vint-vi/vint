//! The seam's rows and installation: every row is compared with the loaded
//! image before the first byte is written.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, detour, replace};

use super::decode::{Call, Row, What, decode, shape};
use super::hooks::{self, ENGINE, Engine, Entry, ROW_STATE};
use super::{BAD_BYTES, BAD_IMAGE, BAD_ROW, BAD_TABLE, PATCH_FAILED, SEAM, texts};

const ROWS: &str = include_str!("../../sites/title-graphics-tab.toml");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Installs the seam on the image loaded at `image_base`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// What the hooks call and read, from the rows.
fn engine(rows: &[Row<'_>], image_base: usize) -> Result<Engine, Refusal> {
    let (mut calls, mut tab) = ([0; 4], None);
    let (mut row, mut screen, mut thunk) = (None, None, None);
    for it in rows {
        match it.what {
            What::Redirect { call, callee, tab: names } => {
                calls[call as usize] = image_base + callee;
                tab = tab.or(names);
            }
            What::RowState(layout) => row = Some(layout),
            What::RequestThunk { request, manager } => thunk = Some((image_base + request, manager)),
            What::Screen { global, layout } => screen = Some((image_base + global, layout)),
        }
    }
    let (tab, row) = (tab.ok_or(BAD_ROW)?, row.ok_or(BAD_ROW)?);
    let ((screen, layout), (request, manager)) = (screen.ok_or(BAD_ROW)?, thunk.ok_or(BAD_ROW)?);
    let texts = texts::all(&tab).into_iter().map(|(key, text)| (key, Entry::new(text))).collect();
    let [add_tab, text, changed, restore] = calls;
    Ok(Engine { add_tab, text, changed, restore, request, screen, tab, row, layout, manager, texts })
}

/// [`install`] over a given table.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::every_row(table, observed, REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    ENGINE.set(engine(&rows, image_base)?).map_err(|_| PATCH_FAILED)?;
    for row in &rows {
        let at = image_base + row.rva;
        // SAFETY: bytes just compared with the image, whole instructions, and
        // the title has not started (the patch writer refuses otherwise). The
        // detoured entry is four pushes; the replaced function is one `jmp`,
        // and its hook ends in what the `jmp` reached.
        let placed = match row.what {
            What::Redirect { call, .. } => {
                let hook = match call {
                    Call::AddTab => hooks::add_tab as *const () as usize,
                    Call::Text => hooks::text as *const () as usize,
                    Call::Changed => hooks::changed as *const () as usize,
                    Call::Restore => hooks::restore as *const () as usize,
                };
                let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
                unsafe { call_site(at, old, hook) }
            }
            What::RowState(_) => unsafe { detour(at, row.bytes, &[], hooks::row_state as *const () as usize, &ROW_STATE) },
            What::RequestThunk { .. } => unsafe { replace(at, row.bytes, hooks::request as *const () as usize) },
            What::Screen { .. } => Ok(()),
        };
        placed.map_err(|_| PATCH_FAILED)?;
    }
    tracing::info!(settings = hooks::count(), "title-graphics-tab: installed");
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("title-graphics-tab", BAD_TABLE);
    };
    crate::audit::run(
        "title-graphics-tab",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        |entry: &SiteEntry| decode(entry),
        |row| (row.rva, row.bytes.len(), !matches!(row.what, What::Screen { .. })),
        shape,
    )
}
