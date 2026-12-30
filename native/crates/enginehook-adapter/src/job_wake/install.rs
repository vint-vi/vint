//! Site rows and installation: the worker's sleep and the waker's signal.

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target, patch};

use super::{LOOKING, LOOKS, SEAM, SIGNAL, WAIT, looks_on, sleep, wake};

const ROWS: &str = include_str!("../../sites/job-wake.toml");

const BAD_TABLE: Refusal = Refusal::new("job-worker-wake-site-table");
const BAD_IMAGE: Refusal = Refusal::new("job-worker-wake-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("job-worker-wake-site-row");
const BAD_BYTES: Refusal = Refusal::new("job-worker-wake-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("job-worker-wake-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `mov rcx, [rsi+18h]` and what stands there: `mov rcx, rsi; nop`.
const SLEEP_ARG: ([u8; 4], [u8; 4]) = ([0x48, 0x8B, 0x4E, 0x18], [0x48, 0x89, 0xF1, 0x90]);
/// `mov rax, [rax+rbx+8]` and what stands there: `lea rax, [rax+rbx+0]`.
const WAKE_ARG: ([u8; 5], [u8; 5]) = ([0x48, 0x8B, 0x44, 0x18, 0x08], [0x48, 0x8D, 0x44, 0x18, 0x00]);
/// `mov ebp, edx; mov rcx, rax`, kept.
const WAKE_KEPT: [u8; 5] = [0x89, 0xD5, 0x48, 0x89, 0xC1];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Sleep,
    Wake,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The title's thunk the call reaches.
    pub target_rva: usize,
}

impl Row<'_> {
    /// The argument instruction as it is and as it will be.
    fn argument(&self) -> (&'static [u8], &'static [u8]) {
        match self.form {
            Form::Sleep => (&SLEEP_ARG.0, &SLEEP_ARG.1),
            Form::Wake => (&WAKE_ARG.0, &WAKE_ARG.1),
        }
    }

    /// Where the span's last instruction, the call, starts.
    fn call_at(&self) -> usize {
        self.bytes.len() - 5
    }
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let (form, kept): (_, &[u8]) = match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("sleep") => (Form::Sleep, &[]),
        Some("wake") => (Form::Wake, &WAKE_KEPT),
        _ => return Err(BAD_ROW),
    };
    let target = entry.fields.get("target_rva").and_then(|f| f.as_int());
    let target_rva = target.and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    let row = Row { form, rva, bytes: &entry.bytes, target_rva };
    let argument = row.argument().0;
    let shaped = row.bytes.len() == argument.len() + kept.len() + 5
        && row.bytes.starts_with(argument)
        && row.bytes[argument.len()..].starts_with(kept)
        && call_target(rva + row.call_at(), &row.bytes[row.call_at()..]) == Some(target_rva);
    if shaped { Ok(row) } else { Err(BAD_ROW) }
}

fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let one = |form| rows.iter().filter(|r| r.form == form).count() == 1;
    if rows.len() == 2 && one(Form::Sleep) && one(Form::Wake) { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)?;
    let logical = std::thread::available_parallelism().map_or(1, |n| n.get());
    let frame = enginehook_host::cpus::frame_processors().map_or(logical, |frame| frame.min(logical));
    let looking = looks_on(frame);
    LOOKING.store(looking, Ordering::Relaxed);
    tracing::info!(logical, frame, looking, looks_us = ?LOOKS, "job workers: a queue-0 worker without a job looks for the next one before it sleeps");
    Ok(())
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // The thunks first: a redirected call never finds them unset.
    for row in &rows {
        let slot = if row.form == Form::Sleep { &WAIT } else { &SIGNAL };
        slot.store(image_base + row.target_rva, Ordering::Relaxed);
    }
    for row in &rows {
        let hook = match row.form {
            Form::Sleep => sleep as *const () as usize,
            Form::Wake => wake as *const () as usize,
        };
        let call: &[u8; 5] = row.bytes[row.call_at()..].try_into().map_err(|_| BAD_ROW)?;
        let (old, new) = row.argument();
        let at = image_base + row.rva;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        unsafe { call_site(at + row.call_at(), call, hook).and_then(|()| patch(at, old, new)) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("job-wake", BAD_TABLE);
    };
    crate::audit::run(
        "job-wake",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        shape,
    )
}
