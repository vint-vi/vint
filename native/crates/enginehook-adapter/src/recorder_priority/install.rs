//! Site rows and installation: the creates of the recording workers and of the
//! render thread.

use std::sync::atomic::Ordering::Relaxed;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use super::{CREATE, PRIORITY, Raise, SEAM, Thread, create};

const ROWS: &str = include_str!("../../sites/recorder-priority.toml");

const BAD_TABLE: Refusal = Refusal::new("recorder-priority-site-table");
const BAD_IMAGE: Refusal = Refusal::new("recorder-priority-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("recorder-priority-site-row");
const BAD_BYTES: Refusal = Refusal::new("recorder-priority-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("recorder-priority-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The highest value a row may give: the title's job workers'. Its audio
/// threads are above it and stay above.
const HIGHEST: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    /// The kind of thread the call makes.
    pub thread: Thread,
    pub rva: usize,
    pub bytes: &'a [u8],
    /// The title's thread helper the call reaches.
    pub target_rva: usize,
    /// The priority the thread gets.
    pub priority: i32,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let text = |key: &str| entry.fields.get(key).and_then(|f| f.as_str()).ok_or(BAD_ROW);
    if text("form")? != "create" {
        return Err(BAD_ROW);
    }
    let thread = match text("thread")? {
        "recorder" => Thread::Recorder,
        "render" => Thread::Render,
        _ => return Err(BAD_ROW),
    };
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).ok_or(BAD_ROW);
    let target_rva = usize::try_from(int("target_rva")?).map_err(|_| BAD_ROW)?;
    let priority = i32::try_from(int("priority")?).map_err(|_| BAD_ROW)?;
    if call_target(rva, &entry.bytes) == Some(target_rva) && (1..=HIGHEST).contains(&priority) {
        Ok(Row { thread, rva, bytes: &entry.bytes, target_rva, priority })
    } else {
        Err(BAD_ROW)
    }
}

/// One create for each kind of thread.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let of = |thread| rows.iter().filter(|row| row.thread == thread).count();
    if rows.len() == 2 && of(Thread::Recorder) == 1 && of(Thread::Render) == 1 { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`, for the kinds of thread `raise` names. With none
/// the image is not looked at.
pub fn install(image_base: usize, observed: &ImageIdentity, raise: Raise) -> Result<(), Refusal> {
    if raise == Raise::default() {
        return Ok(());
    }
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed, raise)?;
    if raise.recorders {
        let priority = PRIORITY[Thread::Recorder as usize].load(Relaxed);
        tracing::info!("recorders: the title's recording workers will run at its job workers' priority, {priority} (recorders_priority = off turns this off)");
    }
    if raise.render {
        let priority = PRIORITY[Thread::Render as usize].load(Relaxed);
        tracing::info!("render thread: the title's render thread will run at its job workers' priority, {priority} (render_priority = off turns this off)");
    }
    Ok(())
}

/// [`install`] over a given table: every row checked, also one not asked for,
/// before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, raise: Raise) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; each span is its row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    for row in rows.iter().filter(|row| raise.names(row.thread)) {
        // The title's facts first: the redirected call never finds one unset.
        CREATE[row.thread as usize].store(image_base + row.target_rva, Relaxed);
        PRIORITY[row.thread as usize].store(row.priority, Relaxed);
        let hook = match row.thread {
            Thread::Recorder => create::<{ Thread::Recorder as usize }> as *const () as usize,
            Thread::Render => create::<{ Thread::Render as usize }> as *const () as usize,
        };
        let call: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        unsafe { call_site(image_base + row.rva, call, hook) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("recorder-priority", BAD_TABLE);
    };
    crate::audit::run(
        "recorder-priority",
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
