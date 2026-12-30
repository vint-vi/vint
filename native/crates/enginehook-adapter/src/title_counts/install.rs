//! Site rows and installation of the title counts: every row is verified
//! against the loaded image before the first write.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target, detour, jump_stub};

use super::{SEAM, budgets, geometry_reads, phases, sets};

const ROWS: &str = include_str!("../../sites/title-counts.toml");

const BAD_TABLE: Refusal = Refusal::new("title-counts-site-table");
const BAD_IMAGE: Refusal = Refusal::new("title-counts-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("title-counts-site-row");
const BAD_BYTES: Refusal = Refusal::new("title-counts-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("title-counts-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The creates that take phases.
const CREATES: usize = 8;

macro_rules! facts {
    ($($fact:ident = $name:literal),* $(,)?) => {
        /// A word of the title.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Fact { $($fact),* }

        impl Fact {
            const ALL: &[(&str, Fact)] = &[$(($name, Fact::$fact)),*];
            pub const COUNT: usize = Fact::ALL.len();
        }
    };
}

facts! {
    SkinFirst = "skin_first",
    SkinFirstLimit = "skin_first_limit",
    SkinSecond = "skin_second",
    SkinSecondLimit = "skin_second_limit",
    SkinAsked = "skin_asked",
    MovingRows = "moving_rows",
    MovingRowsLimit = "moving_rows_limit",
    MovingObjects = "moving_objects",
    MovingWide = "moving_wide",
    MovingThird = "moving_third",
    MovingThirdLimit = "moving_third_limit",
    HairFirst = "hair_first",
    HairFirstLimit = "hair_first_limit",
    HairSecond = "hair_second",
    HairSecondLimit = "hair_second_limit",
    AreaPlanned = "area_planned",
    AreaEnd = "area_end",
    AreaStart = "area_start",
    AreaRefused = "area_refused",
    AreaSlot = "area_slot",
    MeshOption = "mesh_option",
    MeshMade = "mesh_made",
    CardGeometry = "card_geometry",
    SetsUsed = "sets_used",
    SetsBudget = "sets_budget",
}

/// A hooked function: its row, the hook, where its original goes and the
/// displacements of its first bytes.
struct Hook {
    name: &'static str,
    hook: usize,
    original: &'static AtomicUsize,
    relative: &'static [usize],
}

fn hooks() -> [Hook; 6] {
    let hook = |name, hook, original, relative| Hook { name, hook, original, relative };
    [
        hook("skin_reset", budgets::skin_reset as *const () as usize, &budgets::SKIN_RESET, &[]),
        hook("skin_take", budgets::skin_take as *const () as usize, &budgets::SKIN_TAKE, &[]),
        hook("scene_begin", budgets::scene_begin as *const () as usize, &budgets::SCENE_BEGIN, &[]),
        // `add ecx, [rip + disp32]`.
        hook("moving_take", budgets::moving_take as *const () as usize, &budgets::MOVING_TAKE, &[2]),
        hook("sets_headroom", sets::room as *const () as usize, &sets::ROOM, &[]),
        hook("set_bytes", sets::bytes as *const () as usize, &sets::BYTES, &[]),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// The entry of a create; its code ends at `end`.
    Phases { end: usize },
    Detour,
    Fact { fact: Fact, target: usize },
    /// A call of the title's vertex reader at `target`.
    Read { target: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub name: &'a str,
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let text = |key: &str| entry.fields.get(key).and_then(|f| f.as_str()).ok_or(BAD_ROW);
    let number = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW);
    let form = match text("form")? {
        "phases" => {
            let end = number("end_rva")?;
            if end <= rva + bytes.len() {
                return Err(BAD_ROW);
            }
            Form::Phases { end }
        }
        "detour" => Form::Detour,
        "fact" => {
            let name = text("fact")?;
            let (_, fact) = *Fact::ALL.iter().find(|(known, _)| *known == name).ok_or(BAD_ROW)?;
            let (at, target) = (number("disp_at")?, number("target_rva")?);
            let disp = bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map(i32::from_le_bytes).ok_or(BAD_ROW)?;
            if (rva + bytes.len()).checked_add_signed(disp as isize) != Some(target) {
                return Err(BAD_ROW);
            }
            Form::Fact { fact, target }
        }
        "read" => {
            let target = number("target_rva")?;
            if call_target(rva, bytes) != Some(target) {
                return Err(BAD_ROW);
            }
            Form::Read { target }
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row { name: &entry.name, form, rva, bytes })
}

/// The rows' shape: the eight creates, each hooked function, each fact and
/// each call of the vertex reader once.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let once = |has: &dyn Fn(&Row<'_>) -> bool| rows.iter().filter(|row| has(row)).count() == 1;
    let hooked = hooks().iter().all(|hook| once(&|row| row.form == Form::Detour && row.name == hook.name));
    let known = Fact::ALL.iter().all(|(_, fact)| once(&|row| matches!(row.form, Form::Fact { fact: f, .. } if f == *fact)));
    let mut creates: Vec<usize> = rows.iter().filter(|r| matches!(r.form, Form::Phases { .. })).map(|r| r.rva).collect();
    creates.sort_unstable();
    creates.dedup();
    let calls = &geometry_reads::CALLS;
    let first = rows.iter().find_map(|r| if let Form::Read { target } = r.form { Some(target) } else { None });
    let read = calls.iter().all(|&(name, rva, _)| once(&|row| row.name == name && row.rva == rva && matches!(row.form, Form::Read { target } if Some(target) == first)));
    let whole = rows.len() == CREATES + hooks().len() + Fact::COUNT + calls.len();
    if hooked && known && read && whole && creates.len() == CREATES { Ok(()) } else { Err(BAD_ROW) }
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
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // The facts first: a hook never finds an address unset.
    let mut creates = Vec::new();
    for row in &rows {
        match row.form {
            Form::Fact { fact, target } => {
                let at = image_base + target;
                budgets::AT[fact as usize].store(at, Ordering::Release);
                match fact {
                    Fact::SetsUsed => sets::USED.store(at + 8 * sets::CATEGORY, Ordering::Release),
                    Fact::SetsBudget => sets::BUDGET.store(at + 8 * sets::CATEGORY, Ordering::Release),
                    _ => {}
                }
            }
            Form::Phases { end } => creates.push(row.rva..end),
            Form::Read { target } => geometry_reads::OPEN.store(image_base + target, Ordering::Release),
            Form::Detour => {}
        }
    }
    phases::set_creates(creates);
    let hooks = hooks();
    for row in &rows {
        let at = image_base + row.rva;
        // SAFETY: bytes just compared with the image: whole instructions at a
        // function's entry that no branch enters elsewhere. The title has not
        // started (the writers refuse otherwise); the hooks have the
        // functions' signatures, and the stub writes registers an entry leaves
        // free and then does what the displaced instructions did.
        let written = unsafe {
            match row.form {
                Form::Fact { .. } => Ok(()),
                Form::Phases { .. } => {
                    jump_stub(at, row.bytes, &phases::stub(phases::places(), row.bytes, at + row.bytes.len())).map(drop)
                }
                Form::Read { .. } => {
                    let &(_, _, hook) = geometry_reads::CALLS.iter().find(|call| call.1 == row.rva).ok_or(BAD_ROW)?;
                    let old = row.bytes.try_into().map_err(|_| BAD_ROW)?;
                    call_site(at, old, hook as *const () as usize)
                }
                Form::Detour => {
                    let hook = hooks.iter().find(|hook| hook.name == row.name).ok_or(BAD_ROW)?;
                    detour(at, row.bytes, hook.relative, hook.hook, hook.original)
                }
            }
        };
        written.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("title-counts", BAD_TABLE);
    };
    crate::audit::run(
        "title-counts",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), !matches!(row.form, Form::Fact { .. })),
        shape,
    )
}
