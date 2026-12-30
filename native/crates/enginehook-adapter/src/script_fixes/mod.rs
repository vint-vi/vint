//! Seam `policy/script-fixes`: faults of the title's own scripts, corrected
//! in the script's code once each time the title loads it.
//!
//! The title reads, decrypts, unpacks and links a script itself; the hook is
//! the one call that links it, before anything can run it. A fix is data
//! ([`rows`], `sites/script-fix-rows.toml`): a few new bytes in place of as
//! many old ones, so it holds no memory and the script runs at its own speed.
//! A constant that counts updates can follow the frame time ([`time`],
//! `sites/script-time-rows.toml`). With no row of a fix that is on nothing is
//! hooked.

mod clock;
mod rows;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_time;
pub mod time;

use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_seam::{call_site, call_target};
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_settings::fixes::Fixes;

use rows::Row;

/// Seam of the script fixes.
pub const SEAM: &str = "policy/script-fixes";

const SITES: &str = include_str!("../../sites/script-fixes.toml");
const ROWS: &str = concat!(include_str!("../../sites/script-fix-rows.toml"), "\n", include_str!("../../sites/script-time-rows.toml"));

const BAD_TABLE: Refusal = Refusal::new("script-fixes-site-table");
const BAD_IMAGE: Refusal = Refusal::new("script-fixes-image-mismatch");
const BAD_SITE: Refusal = Refusal::new("script-fixes-site-row");
const BAD_BYTES: Refusal = Refusal::new("script-fixes-site-bytes");
const HOOK_FAILED: Refusal = Refusal::new("script-fixes-hook-failed");
const NOT_INSTALLED: Refusal = Refusal::new("script-fixes-hook-without-install");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_SITE, bytes: BAD_BYTES };

/// The program object: its name hash (u32), its code and the code's bytes
/// (u32).
const NAME: usize = 0x10;
const CODE: usize = 0xE8;
const CODE_LEN: usize = 0xF8;

type Construct = extern "system" fn(*mut u8, usize) -> *mut u8;

struct Installed {
    construct: Construct,
    rows: Vec<Row>,
}

static INSTALLED: OnceLock<Installed> = OnceLock::new();

/// In place of the store's call of the program's constructor.
extern "system" fn construct(program: *mut u8, context: usize) -> *mut u8 {
    let Some(installed) = INSTALLED.get() else { stop(SEAM, NOT_INSTALLED) };
    let made = (installed.construct)(program, context);
    // SAFETY: the program its constructor just finished; the store hands it
    // out only after this call.
    unsafe { correct(program, &installed.rows) };
    made
}

/// Applies the rows of the script `program`.
///
/// # Safety
/// `program` is a constructed program object that nothing else uses yet.
unsafe fn correct(program: *mut u8, all: &[Row]) {
    // SAFETY: by this function's contract, as the three below.
    let rows = rows::of(all, unsafe { program.add(NAME).cast::<u32>().read() });
    if rows.is_empty() {
        return;
    }
    // SAFETY: the code is one run of bytes: the interpreter goes from one
    // instruction to the next, and jumps, by adding to its address.
    let code = unsafe {
        let at = program.add(CODE).cast::<*mut u8>().read();
        std::slice::from_raw_parts_mut(at, program.add(CODE_LEN).cast::<u32>().read() as usize)
    };
    rows::apply(rows, code, |row, outcome| {
        if outcome.is_ok() {
            row.slots().for_each(time::used);
        }
        if row.told.swap(true, Ordering::Relaxed) {
            return;
        }
        let script = format_args!("{:#010x}", row.script);
        match outcome {
            Ok(()) => tracing::info!(fix = row.fix.key(), %script, "script-fixes: applied"),
            Err(refusal) => tracing::warn!(fix = row.fix.key(), %script, refusal = refusal.name(), "script-fixes: the script is another version, it stays as it is"),
        }
    });
}

/// The call site: its address, its bytes and the constructor it calls.
struct Site {
    rva: usize,
    call: [u8; 5],
    target: usize,
}

fn decode(entry: &SiteEntry) -> Result<Site, Refusal> {
    entry.verify().map_err(|_| BAD_SITE)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_SITE)?;
    let call: [u8; 5] = entry.bytes[..].try_into().map_err(|_| BAD_SITE)?;
    let stated = entry.fields.get("target_rva").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok());
    let target = call_target(rva, &call).ok_or(BAD_SITE)?;
    if stated == Some(target) { Ok(Site { rva, call, target }) } else { Err(BAD_SITE) }
}

fn shape(sites: &[Site]) -> Result<(), Refusal> {
    if sites.len() == 1 { Ok(()) } else { Err(BAD_SITE) }
}

/// Hooks the script store in the image loaded at `image_base`, whose measured
/// identity is `observed`, if a fix of `fixes` that is on has a row.
pub fn install(image_base: usize, observed: &ImageIdentity, fixes: Fixes) -> Result<(), Refusal> {
    install_rows(ROWS, image_base, observed, fixes)
}

fn install_rows(rows: &str, image_base: usize, observed: &ImageIdentity, fixes: Fixes) -> Result<(), Refusal> {
    let (rows, slots) = rows::parse(rows)?;
    let rows = rows::on(rows, fixes);
    if rows.is_empty() {
        return Ok(());
    }
    let table = SiteTable::parse(SITES).map_err(|_| BAD_TABLE)?;
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    let sites = table.by_seam(SEAM).into_iter().map(decode).collect::<Result<Vec<_>, _>>()?;
    shape(&sites)?;
    let site = &sites[0];
    let at = image_base + site.rva;
    // SAFETY: a caller-supplied loaded image that holds the site.
    unsafe { install::live(image_base, [(site.rva, &site.call[..])], REFUSALS) }?;
    let clock = rows.iter().any(|row| row.slots().next().is_some()).then(|| time::check(image_base, observed)).transpose()?;
    // SAFETY: the constructor of the verified image, `ptr(program, context)`.
    let title = unsafe { std::mem::transmute::<usize, Construct>(image_base + site.target) };
    let count = rows.len();
    INSTALLED.set(Installed { construct: title, rows }).map_err(|_| HOOK_FAILED)?;
    // SAFETY: the bytes just compared, a whole call; the title has not
    // started (the writer refuses otherwise) and the hook has its signature.
    unsafe { call_site(at, &site.call, construct as *const () as usize) }.map_err(|_| HOOK_FAILED)?;
    if let Some(clock) = clock {
        clock.install(slots)?;
    }
    tracing::info!(rows = count, "script-fixes: installed");
    Ok(())
}

/// Offline audit of the compiled-in site against `image` (read-only), and of
/// the fixes' rows, whatever the switches.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(SITES) else {
        return crate::audit::Audit::refused("script-fixes", BAD_TABLE);
    };
    crate::audit::run(
        "script-fixes",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |site| (site.rva, site.call.len(), true),
        |sites| shape(sites).and_then(|()| rows::parse(ROWS).map(drop)),
    )
}
