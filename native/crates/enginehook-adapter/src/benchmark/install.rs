//! Site rows and installation of the benchmark: every row is compared with the
//! loaded image before the first write.

use std::sync::PoisonError;
use std::sync::atomic::AtomicUsize;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target, detour, patch, replace};

use super::title::Engine;
use super::{COMMIT, ENDED, Ended, RUN, Run, SEAM, START, UPDATE};

const ROWS: &str = include_str!("../../sites/benchmark.toml");

const BAD_TABLE: Refusal = Refusal::new("benchmark-site-table");
const BAD_IMAGE: Refusal = Refusal::new("benchmark-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("benchmark-site-row");
const BAD_BYTES: Refusal = Refusal::new("benchmark-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("benchmark-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The rows, by name; each once.
const NAMES: [&str; 24] = [
    "first_wait", "second_wait", "front_end", "start_script", "fade_out", "hud", "script_update", "camera_commit",
    "faded_out", "script_cameras", "set_collision", "teleport", "set_time", "weather_index", "set_weather", "player",
    "scripts", "script_count", "clock_held", "system_pause", "user_pause", "menu_pause", "front_end_open",
    "camera_director",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// `test al, al; jne` whose jump is always taken.
    AlwaysJump,
    /// A call that reaches a function of ours that does nothing.
    CallRedirect,
    /// An entry that goes to our hook, which goes on with the title's own.
    Detour,
    /// An entry whose function does nothing any more.
    Replace,
    /// A function we call.
    Callee,
    /// An instruction that names a variable (RVA).
    Global(usize),
}

impl What {
    fn writes(self) -> bool {
        !matches!(self, What::Callee | What::Global(_))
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
    let what = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("always-jump") if bytes.starts_with(&[0x84, 0xC0, 0x75]) => What::AlwaysJump,
        Some("call-redirect") if bytes.len() == 5 && call_target(rva, bytes).is_some() => What::CallRedirect,
        Some("detour") if bytes.len() >= 5 => What::Detour,
        Some("replace") if bytes.len() >= 5 => What::Replace,
        Some("callee") => What::Callee,
        Some("global") => {
            let (operand, instruction, to) = (number("operand")?, number("instruction")?, number("global_rva")?);
            let relative = bytes.get(operand..operand.saturating_add(4)).ok_or(BAD_ROW)?;
            let relative = i32::from_le_bytes(relative.try_into().map_err(|_| BAD_ROW)?);
            let next = i64::try_from(rva + instruction).map_err(|_| BAD_ROW)?;
            if instruction > bytes.len() || usize::try_from(next + i64::from(relative)) != Ok(to) {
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

/// The functions we call and the variables we read, in the loaded image.
fn engine(rows: &[Row<'_>], image_base: usize) -> Result<Engine, Refusal> {
    let at = |name: &str| {
        let row = rows.iter().find(|row| row.name == name).ok_or(BAD_ROW)?;
        match row.what {
            What::Callee => Ok(image_base + row.rva),
            What::Global(to) => Ok(image_base + to),
            _ => Err(BAD_ROW),
        }
    };
    Ok(Engine {
        faded_out: at("faded_out")?,
        script_cameras: at("script_cameras")?,
        set_collision: at("set_collision")?,
        teleport: at("teleport")?,
        set_time: at("set_time")?,
        weather_index: at("weather_index")?,
        set_weather: at("set_weather")?,
        player: at("player")?,
        scripts: at("scripts")?,
        script_count: at("script_count")?,
        clock_held: at("clock_held")?,
        system_pause: at("system_pause")?,
        user_pause: at("user_pause")?,
        menu_pause: at("menu_pause")?,
        front_end_open: at("front_end_open")?,
        camera_director: at("camera_director")?,
    })
}

/// Installs the benchmark on the image loaded at `image_base`, whose measured
/// identity is `observed`. `ended` gets the flight and ends the process.
pub fn install(image_base: usize, observed: &ImageIdentity, ended: Ended) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed, ended)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, ended: Ended) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let engine = engine(&rows, image_base)?;
    ENDED.get_or_init(|| ended);
    *RUN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Run::new(engine));
    rows.iter().filter(|row| row.what.writes()).try_for_each(|row| write(row, image_base))
}

/// Writes one row, whose bytes were just compared with the image.
fn write(row: &Row<'_>, image_base: usize) -> Result<(), Refusal> {
    let at = image_base + row.rva;
    let nothing = super::nothing as *const () as usize;
    let done = match row.what {
        What::AlwaysJump => {
            let mut always = row.bytes.to_vec();
            // `jne` to `jmp`, both with the same 8-bit way.
            always[2] = 0xEB;
            // SAFETY: the same instructions, the short jump without its
            // condition; the title has not started.
            unsafe { patch(at, row.bytes, &always) }
        }
        What::CallRedirect => {
            let call: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
            // SAFETY: a direct call whose result the title does not read; the
            // title has not started.
            unsafe { call_site(at, call, nothing) }
        }
        // SAFETY: whole instructions of the entry; no caller reads a result or
        // waits for one; the title has not started.
        What::Replace => unsafe { replace(at, row.bytes, nothing) },
        What::Detour => {
            let (hook, original): (usize, &'static AtomicUsize) = match row.name {
                "start_script" => (super::start_script as *const () as usize, &START),
                "script_update" => (super::script_update as *const () as usize, &UPDATE),
                "camera_commit" => (super::camera_commit as *const () as usize, &COMMIT),
                _ => return Err(BAD_ROW),
            };
            // SAFETY: whole instructions of the entry without a relative
            // operand; the hook has the function's signature; the title has
            // not started.
            unsafe { detour(at, row.bytes, &[], hook, original) }
        }
        What::Callee | What::Global(_) => return Ok(()),
    };
    done.map_err(|_| PATCH_FAILED)
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("benchmark", BAD_TABLE);
    };
    crate::audit::run(
        "benchmark",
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
