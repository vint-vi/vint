//! Site rows and installation of `create/cpu-heaps`: verify every row
//! against the loaded image first, then patch; no partial install.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_site, call_stub, call_target, patch};

use super::{Commit, SEAM, arena_alloc, arena_free, first_use, on_demand};

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/cpu-heaps.toml");

/// Arena call sites in the table.
pub const ARENA_SITES: usize = 4;

/// The range jump and teardown rows the table must also hold.
const RANGE_SITES: usize = 1;
/// The block allocator's state-allocation call.
const BLOCK_SITES: usize = 1;
/// The constructor call of the heap that waits for its first block.
const CONSTRUCT_SITES: usize = 1;
const TEARDOWN_SITES: usize = 9;

const BAD_TABLE: Refusal = Refusal::new("cpu-heap-site-table");
const BAD_IMAGE: Refusal = Refusal::new("cpu-heap-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("cpu-heap-site-row");
const BAD_BYTES: Refusal = Refusal::new("cpu-heap-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("cpu-heap-patch-failed");
const ROWS_MISSING: Refusal = Refusal::new("cpu-heap-site-rows-missing");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Arena site facts for the boot log, written once by `install` before any
/// byte of the title is patched; read only on the four boot calls.
static SITE_RVA: [AtomicUsize; ARENA_SITES] = [const { AtomicUsize::new(0) }; ARENA_SITES];
static SITE_SLOT: [AtomicUsize; ARENA_SITES] = [const { AtomicUsize::new(0) }; ARENA_SITES];
static SITE_COMMIT: [AtomicU8; ARENA_SITES] = [const { AtomicU8::new(Commit::Whole as u8) }; ARENA_SITES];

/// The RVA, the engine slot and the commit of arena site `index`.
pub(super) fn arena_site(index: usize) -> (usize, usize, Commit) {
    let commit = SITE_COMMIT[index].load(Ordering::Relaxed);
    (
        SITE_RVA[index].load(Ordering::Relaxed),
        SITE_SLOT[index].load(Ordering::Relaxed),
        [Commit::OnAllocation, Commit::OnFirstUse].into_iter().find(|form| *form as u8 == commit).unwrap_or(Commit::Whole),
    )
}

/// One row decoded: where, what it must hold, what replaces it.
enum Form {
    /// `call rel32` of an arena site, redirected to `arena_alloc::<arena>`.
    Arena { arena: usize, slot: usize, commit: Commit },
    /// The block allocator's `call rel32` to its state allocation (an RVA),
    /// redirected to the hook that runs it and commits the range.
    BlockAlloc(usize),
    /// The `call rel32` that constructs the heaps of slots 4 and 5 (RVAs of
    /// the constructor, its method table and the table's allocation).
    HeapConstruct { construct: usize, table: usize, allocate: usize },
    /// A 5-byte `jmp rel32` over the window, to `to` (an RVA).
    RangeJump { to: usize },
    /// A 6-byte `call [rip+disp]` replaced by `call rel32; nop` to `arena_free`.
    Teardown,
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
    let form = match entry.fields.get("form").and_then(|field| field.as_str()) {
        Some("call-redirect") => {
            let arena = int(entry, "arena")
                .filter(|arena| *arena < ARENA_SITES)
                .ok_or(BAD_ROW)?;
            let slot = int(entry, "slot").ok_or(BAD_ROW)?;
            if entry.bytes.len() != 5 || entry.bytes[0] != 0xE8 {
                return Err(BAD_ROW);
            }
            let commit = match entry.fields.get("commit").and_then(|field| field.as_str()) {
                Some("whole") => Commit::Whole,
                Some("on-allocation") => Commit::OnAllocation,
                Some("on-first-use") => Commit::OnFirstUse,
                _ => return Err(BAD_ROW),
            };
            Form::Arena { arena, slot, commit }
        }
        Some("block-alloc-call") => {
            let alloc = int(entry, "alloc_rva").ok_or(BAD_ROW)?;
            if call_target(rva, &entry.bytes) != Some(alloc) {
                return Err(BAD_ROW);
            }
            Form::BlockAlloc(alloc)
        }
        Some("heap-construct-call") => {
            let construct = int(entry, "construct_rva").ok_or(BAD_ROW)?;
            if call_target(rva, &entry.bytes) != Some(construct) {
                return Err(BAD_ROW);
            }
            Form::HeapConstruct {
                construct,
                table: int(entry, "table_rva").ok_or(BAD_ROW)?,
                allocate: int(entry, "allocate_rva").ok_or(BAD_ROW)?,
            }
        }
        Some("range-jmp") => {
            if entry.bytes.len() != 5 {
                return Err(BAD_ROW);
            }
            Form::RangeJump {
                to: int(entry, "jump_to").ok_or(BAD_ROW)?,
            }
        }
        Some("indirect-call-redirect") => {
            if entry.bytes.len() != 6 || entry.bytes[..2] != [0xFF, 0x15] {
                return Err(BAD_ROW);
            }
            Form::Teardown
        }
        _ => return Err(BAD_ROW),
    };
    Ok(Row {
        rva,
        bytes: &entry.bytes,
        form,
    })
}

/// `jmp [rip+0]; <address>`: the stub body of a teardown call. The call lands
/// here (a page near the site) and the jump reaches the hook at any distance;
/// the hook's `ret` returns to the call site.
pub(crate) fn far_jump(hook: usize) -> [u8; 14] {
    let mut stub = [0u8; 14];
    stub[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    stub[6..].copy_from_slice(&(hook as u64).to_le_bytes());
    stub
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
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
            Form::Arena { arena, .. } => {
                let hook = arena_hooks()[arena];
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook)
                    .map_err(detour_failed)?;
            }
            Form::BlockAlloc(_) => {
                let hook = on_demand::block_state_alloc as *const () as usize;
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook).map_err(detour_failed)?;
            }
            Form::HeapConstruct { .. } => {
                let hook = first_use::construct as *const () as usize;
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook).map_err(detour_failed)?;
            }
            Form::RangeJump { to } => {
                let rel = i32::try_from(to as i64 - (row.rva as i64 + 5)).map_err(|_| BAD_ROW)?;
                let mut new = [0xE9u8; 5];
                new[1..].copy_from_slice(&rel.to_le_bytes());
                patch(at, row.bytes, &new).map_err(detour_failed)?;
            }
            Form::Teardown => {
                call_stub(at, row.bytes, &far_jump(arena_free as *const () as usize))
                    .map_err(detour_failed)?;
            }
        }
        Ok(std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec())
    }
}

/// The hooks by arena index.
fn arena_hooks() -> [usize; ARENA_SITES] {
    [
        arena_alloc::<0> as *const () as usize,
        arena_alloc::<1> as *const () as usize,
        arena_alloc::<2> as *const () as usize,
        arena_alloc::<3> as *const () as usize,
    ]
}

/// The whole row set: every arena index once, the range jump, the block
/// allocator's call and the heap construction (each with exactly one arena
/// that needs it) and every teardown call. A short or repeated set is [`ROWS_MISSING`] and the error
/// line lists what is absent, so no partial table installs.
fn complete(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let mut missing = Vec::new();
    for arena in 0..ARENA_SITES {
        let n = rows.iter().filter(|row| matches!(row.form, Form::Arena { arena: a, .. } if a == arena)).count();
        if n != 1 {
            missing.push(format!("arena[{arena}] rows={n}"));
        }
    }
    let ranges = rows.iter().filter(|row| matches!(row.form, Form::RangeJump { .. })).count();
    if ranges != RANGE_SITES {
        missing.push(format!("range-jmp rows={ranges} want={RANGE_SITES}"));
    }
    let blocks = rows.iter().filter(|row| matches!(row.form, Form::BlockAlloc(_))).count();
    let on_allocation =
        rows.iter().filter(|row| matches!(row.form, Form::Arena { commit: Commit::OnAllocation, .. })).count();
    if blocks != BLOCK_SITES || on_allocation != BLOCK_SITES {
        missing.push(format!("block-alloc-call rows={blocks} arenas={on_allocation} want={BLOCK_SITES}"));
    }
    let constructs = rows.iter().filter(|row| matches!(row.form, Form::HeapConstruct { .. })).count();
    let on_first_use =
        rows.iter().filter(|row| matches!(row.form, Form::Arena { commit: Commit::OnFirstUse, .. })).count();
    if constructs != CONSTRUCT_SITES || on_first_use != CONSTRUCT_SITES {
        missing.push(format!("heap-construct-call rows={constructs} arenas={on_first_use} want={CONSTRUCT_SITES}"));
    }
    let teardowns = rows.iter().filter(|row| matches!(row.form, Form::Teardown)).count();
    if teardowns != TEARDOWN_SITES {
        missing.push(format!("indirect-call-redirect rows={teardowns} want={TEARDOWN_SITES}"));
    }
    if missing.is_empty() {
        return Ok(());
    }
    tracing::error!(
        target: "enginehook::cpu_heaps",
        refusal = ROWS_MISSING.name(),
        missing = missing.join("; "),
        "cpu heap site rows incomplete"
    );
    Err(ROWS_MISSING)
}

/// Installs the seam on the image loaded at `image_base`, whose measured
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
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    complete(&rows)?;
    // SAFETY: a caller-supplied loaded image; the site is read for its
    // whole window, which `decode` bounded to a few bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    for row in &rows {
        match row.form {
            Form::Arena { arena, slot, commit } => {
                SITE_RVA[arena].store(row.rva, Ordering::Relaxed);
                SITE_SLOT[arena].store(slot, Ordering::Relaxed);
                SITE_COMMIT[arena].store(commit as u8, Ordering::Relaxed);
            }
            // Before the patch: a redirected call never finds it unset.
            Form::BlockAlloc(alloc) => on_demand::set_state_alloc(image_base + alloc),
            Form::HeapConstruct { construct, table, allocate } => {
                first_use::set_engine(image_base + construct, image_base + allocate, image_base + table);
            }
            _ => {}
        }
    }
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
        return crate::audit::Audit::refused("cpu-heaps", BAD_TABLE);
    };
    crate::audit::run(
        "cpu-heaps",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        complete,
    )
}
