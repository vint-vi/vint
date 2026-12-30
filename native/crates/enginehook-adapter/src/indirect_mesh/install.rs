//! Site rows and installation of the host-record mesh executes: every row is
//! verified against the loaded image first, then the calls are redirected.
//!
//! - `host-records-execute-call`: the tessellation draw pass's 5-byte
//!   `call rel32` to the engine execute (`execute_rva`), on the buffer in the
//!   engine slot `buffer_rva`.
//! - `record-buffer-load`: `mov rdx, [rip+d32]` (read only), the load of that
//!   buffer; its rip target must be `buffer_rva`.
//! - `ring-execute-call`: the batch-cull pass's call to the same execute, on
//!   one of the three ring buffers at `ring_rva`.
//! - `ring-base-load`: `lea rdx, [rip+d32]` (read only), the ring array the
//!   call above indexes; its rip target must be `ring_rva`.
//! - `ring-product` (read only): the load of the batch's instances x meshlets
//!   into `r15`, and the title's own use of it, both before the ring call.
//! - `arena-execute-call`: a call to the engine's per-drawable arena execute
//!   (`execute_rva`); `arena-batch-execute-call`: the one made with the batch
//!   in `r13`, which `batch-load` (`mov r13, [rsi]`, read only) put there and
//!   whose per-instance flag `batch-flag-test` (read only) tests.
//! - `arena-direct-call`: the same function's call (read only) to the
//!   engine's draw of a count the CPU knows (`direct_rva`).
//! - `ring-create-call`: a call to the buffer create (`create_rva`) whose
//!   result `ring-create-store` (`mov [rip+d32], rax`, read only) stores into
//!   ring slot `slot_rva`.
//! - `batch-tasks-load`: `mov rdx, imm64` / `mov ax, imm16`, the two places
//!   that hold the batch cull's task records per batch (field `tasks`, 1024):
//!   rewritten to [`BATCH_TASKS`], so the engine itself starts a new batch
//!   before one could hold more groups than a host dispatch.

use enginehook_contract::refusal::Refusal;
pub use enginehook_seam::call_target;
use enginehook_seam::{call_site, patch};
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::batch::{BATCH_FLAGS, PER_INSTANCE, arena_batch_entry};
use super::{
    SEAM, arena_execute, host_records_execute, ring_create, ring_entry, set_arena, set_create, set_direct,
    set_execute, set_ring,
};

const ROWS: &str = include_str!("../../sites/indirect-mesh.toml");

const BAD_TABLE: Refusal = Refusal::new("indirect-mesh-site-table");
const BAD_IMAGE: Refusal = Refusal::new("indirect-mesh-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("indirect-mesh-site-row");
const BAD_BYTES: Refusal = Refusal::new("indirect-mesh-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("indirect-mesh-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `mov rdx, [rip+d32]`.
const MOV_RDX_RIP: [u8; 3] = [0x48, 0x8B, 0x15];
/// `lea rdx, [rip+d32]`.
const LEA_RDX_RIP: [u8; 3] = [0x48, 0x8D, 0x15];
/// `mov [rip+d32], rax`.
const STORE_RAX_RIP: [u8; 3] = [0x48, 0x89, 0x05];

/// `mov r13, [rsi]`, then `lea r15, [rax+12A8h]`: the batch, and where the
/// title TLS keeps this pass's context.
const BATCH_LOAD: [u8; 10] = [0x4C, 0x8B, 0x2E, 0x4C, 0x8D, 0xB8, 0xA8, 0x12, 0, 0];
/// `test byte [rax+d32], imm8`.
const TEST_RAX_BYTE: [u8; 2] = [0xF6, 0x80];

/// `mov r15, [rsp+90h]`; `lea eax, [r15+rax+0Fh]`: the batch's product and
/// the title's own use of it.
const PRODUCT: [&[u8]; 2] = [&[0x4C, 0x8B, 0xBC, 0x24, 0x90, 0, 0, 0], &[0x41, 0x8D, 0x44, 0x07, 0x0F]];
/// Most bytes from the product's load to the ring call.
const PRODUCT_SPAN: usize = 0x120;

/// The three ring slots, 8 bytes apart.
pub const RING_SLOTS: usize = 3;
/// Meshlets one task record covers, each at most one mesh group (the cull
/// programs' `numthreads(64, 1, 1)` and their one atomic add per thread).
pub const TASK_MESHLETS: u32 = 64;
/// Groups a host dispatch may launch in one dimension.
pub const HOST_GROUPS: u32 = 65_535;
/// Task records per batch: the most whose meshlets fit one host dispatch.
pub const BATCH_TASKS: u32 = HOST_GROUPS / TASK_MESHLETS;
/// The title's task records per batch.
pub const TITLE_TASKS: u32 = 1024;
/// The rows that hold it: the list's capacity and the batch split.
const TASK_SITES: usize = 2;
/// `mov rdx, imm64`, the count in the high dword; `mov ax, imm16`.
const MOV_RDX_IMM64: [u8; 2] = [0x48, 0xBA];
const MOV_AX_IMM16: [u8; 2] = [0x66, 0xB8];
/// The instruction after the `mov ax`, part of its row and kept.
const XOR_EDX_EDX: [u8; 2] = [0x31, 0xD2];

/// Most bytes from the flag test to the arena call of the same arm.
const ARM: usize = 0x80;
/// Most bytes from a call to the load before it, or to the store after it.
const NEAR: usize = 0x40;

pub enum Row<'a> {
    Execute { rva: usize, bytes: &'a [u8], execute_rva: usize, buffer_rva: usize },
    BufferLoad { rva: usize, bytes: &'a [u8], buffer_rva: usize },
    RingExecute { rva: usize, bytes: &'a [u8], execute_rva: usize, ring_rva: usize },
    RingLoad { rva: usize, bytes: &'a [u8], ring_rva: usize },
    ArenaExecute { rva: usize, bytes: &'a [u8], execute_rva: usize },
    ArenaBatchExecute { rva: usize, bytes: &'a [u8], execute_rva: usize },
    ArenaDirect { rva: usize, bytes: &'a [u8], direct_rva: usize },
    BatchLoad { rva: usize, bytes: &'a [u8] },
    BatchFlagTest { rva: usize, bytes: &'a [u8] },
    RingCreate { rva: usize, bytes: &'a [u8], create_rva: usize },
    RingStore { rva: usize, bytes: &'a [u8], slot_rva: usize },
    BatchTasks { rva: usize, bytes: &'a [u8] },
    RingProduct { rva: usize, bytes: &'a [u8] },
}

impl Row<'_> {
    pub fn span(&self) -> (usize, usize) {
        let (rva, bytes) = self.site();
        (rva, bytes.len())
    }

    fn site(&self) -> (usize, &[u8]) {
        match self {
            Row::Execute { rva, bytes, .. }
            | Row::BufferLoad { rva, bytes, .. }
            | Row::RingExecute { rva, bytes, .. }
            | Row::RingLoad { rva, bytes, .. }
            | Row::ArenaExecute { rva, bytes, .. }
            | Row::ArenaBatchExecute { rva, bytes, .. }
            | Row::ArenaDirect { rva, bytes, .. }
            | Row::BatchLoad { rva, bytes }
            | Row::BatchFlagTest { rva, bytes }
            | Row::RingCreate { rva, bytes, .. }
            | Row::RingStore { rva, bytes, .. }
            | Row::BatchTasks { rva, bytes }
            | Row::RingProduct { rva, bytes } => (*rva, bytes),
        }
    }

    /// Whether install writes this row (loads, stores, the flag test and the
    /// direct call are read only).
    pub fn writes(&self) -> bool {
        matches!(
            self,
            Row::Execute { .. }
                | Row::RingExecute { .. }
                | Row::ArenaExecute { .. }
                | Row::ArenaBatchExecute { .. }
                | Row::RingCreate { .. }
                | Row::BatchTasks { .. }
        )
    }
}

/// The bytes of a `batch-tasks-load` that loads `tasks`, in the encoding of
/// `like`; `None` for another instruction.
pub fn tasks_load(like: &[u8], tasks: u32) -> Option<Vec<u8>> {
    let mut out = like.to_vec();
    match (like.len(), like.get(..2)?) {
        (10, op) if op == MOV_RDX_IMM64 => out[2..].copy_from_slice(&(u64::from(tasks) << 32).to_le_bytes()),
        (6, op) if op == MOV_AX_IMM16 && like[4..] == XOR_EDX_EDX => out[2..4].copy_from_slice(&u16::try_from(tasks).ok()?.to_le_bytes()),
        _ => return None,
    }
    Some(out)
}

/// Whether `bytes` test the batch's per-instance flag.
fn flag_test(bytes: &[u8]) -> bool {
    bytes.len() == 7 && bytes[..2] == TEST_RAX_BYTE && bytes[2..6] == (BATCH_FLAGS as u32).to_le_bytes() && bytes[6] == PER_INSTANCE
}

/// The rip target of a 7-byte `opcode [rip+d32]` at `rva`.
fn rip_target(rva: usize, bytes: &[u8], opcode: [u8; 3]) -> Option<usize> {
    if bytes.len() != 7 || bytes[..3] != opcode {
        return None;
    }
    let disp = i32::from_le_bytes(bytes[3..7].try_into().ok()?);
    usize::try_from((rva + 7) as i64 + i64::from(disp)).ok()
}

/// The rip target of a `mov rdx, [rip+d32]` at `rva`.
pub fn load_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    rip_target(rva, bytes, MOV_RDX_RIP)
}

/// The rip target of a `lea rdx, [rip+d32]` at `rva`.
pub fn lea_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    rip_target(rva, bytes, LEA_RDX_RIP)
}

/// The rip target of a `mov [rip+d32], rax` at `rva`.
pub fn store_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    rip_target(rva, bytes, STORE_RAX_RIP)
}

fn int(entry: &SiteEntry, key: &str) -> Result<usize, Refusal> {
    entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
}

/// A 5-byte call row whose target is the field `target`.
fn call_row<'a>(rva: usize, bytes: &'a [u8], entry: &SiteEntry, target: &str) -> Result<(usize, &'a [u8], usize), Refusal> {
    let to = int(entry, target)?;
    if bytes.len() != 5 || call_target(rva, bytes) != Some(to) {
        return Err(BAD_ROW);
    }
    Ok((rva, bytes, to))
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let at = |want: Option<usize>, field: usize| if want == Some(field) { Ok(field) } else { Err(BAD_ROW) };
    match entry.fields.get("form").and_then(|f| f.as_str()) {
        Some("host-records-execute-call") => {
            let (rva, bytes, execute_rva) = call_row(rva, bytes, entry, "execute_rva")?;
            Ok(Row::Execute { rva, bytes, execute_rva, buffer_rva: int(entry, "buffer_rva")? })
        }
        Some("record-buffer-load") => {
            let buffer_rva = at(load_target(rva, bytes), int(entry, "buffer_rva")?)?;
            Ok(Row::BufferLoad { rva, bytes, buffer_rva })
        }
        Some("ring-execute-call") => {
            let (rva, bytes, execute_rva) = call_row(rva, bytes, entry, "execute_rva")?;
            Ok(Row::RingExecute { rva, bytes, execute_rva, ring_rva: int(entry, "ring_rva")? })
        }
        Some("ring-base-load") => {
            let ring_rva = at(lea_target(rva, bytes), int(entry, "ring_rva")?)?;
            Ok(Row::RingLoad { rva, bytes, ring_rva })
        }
        Some("arena-execute-call") => {
            let (rva, bytes, execute_rva) = call_row(rva, bytes, entry, "execute_rva")?;
            Ok(Row::ArenaExecute { rva, bytes, execute_rva })
        }
        Some("arena-batch-execute-call") => {
            let (rva, bytes, execute_rva) = call_row(rva, bytes, entry, "execute_rva")?;
            Ok(Row::ArenaBatchExecute { rva, bytes, execute_rva })
        }
        Some("arena-direct-call") => {
            let (rva, bytes, direct_rva) = call_row(rva, bytes, entry, "direct_rva")?;
            Ok(Row::ArenaDirect { rva, bytes, direct_rva })
        }
        Some("batch-load") if bytes == BATCH_LOAD => Ok(Row::BatchLoad { rva, bytes }),
        Some("ring-product") if PRODUCT.contains(&bytes) => Ok(Row::RingProduct { rva, bytes }),
        Some("batch-flag-test") if flag_test(bytes) => Ok(Row::BatchFlagTest { rva, bytes }),
        Some("ring-create-call") => {
            let (rva, bytes, create_rva) = call_row(rva, bytes, entry, "create_rva")?;
            Ok(Row::RingCreate { rva, bytes, create_rva })
        }
        Some("ring-create-store") => {
            let slot_rva = at(store_target(rva, bytes), int(entry, "slot_rva")?)?;
            Ok(Row::RingStore { rva, bytes, slot_rva })
        }
        Some("batch-tasks-load") => {
            if int(entry, "tasks")? != TITLE_TASKS as usize || tasks_load(bytes, TITLE_TASKS).as_deref() != Some(bytes) {
                return Err(BAD_ROW);
            }
            Ok(Row::BatchTasks { rva, bytes })
        }
        _ => Err(BAD_ROW),
    }
}

/// Whether `later` follows `earlier` within [`NEAR`] bytes.
fn near(earlier: usize, later: usize) -> bool {
    earlier < later && later - earlier <= NEAR
}

/// The rows' shape:
/// - one tessellation call and its load, same buffer, the load first;
/// - one ring call and its ring load, same ring, the load first; before both,
///   the load of the batch's product and its use, in this order;
/// - two arena calls to one execute, one of them with its batch: the batch
///   load, the direct call, the flag test and that call follow in this order,
///   the test close to the call, and the direct call reaches another function;
/// - three create calls to one function, each followed by the store of its
///   result into ring slot `i` (`ring + 8 * i`), the ring of the ring call;
/// - the two loads of the batch's task records, one of each encoding.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let mut tess: (Option<(usize, usize, usize)>, Option<(usize, usize, usize)>) = (None, None);
    let mut ring: (Option<(usize, usize, usize)>, Option<(usize, usize, usize)>) = (None, None);
    let mut arena = (None, None);
    let mut batch = (None, None, None);
    let mut creates = Vec::new();
    let mut stores = Vec::new();
    let mut tasks = Vec::new();
    let mut product = Vec::new();
    // One row of a single form: a second is refused.
    fn once(slot: &mut Option<(usize, usize, usize)>, row: (usize, usize, usize)) -> Result<(), Refusal> {
        if slot.replace(row).is_some() { Err(BAD_ROW) } else { Ok(()) }
    }
    for row in rows {
        match row {
            Row::Execute { rva, execute_rva, buffer_rva, .. } => once(&mut tess.0, (*rva, *execute_rva, *buffer_rva))?,
            Row::BufferLoad { rva, buffer_rva, .. } => once(&mut tess.1, (*rva, 0, *buffer_rva))?,
            Row::RingExecute { rva, execute_rva, ring_rva, .. } => once(&mut ring.0, (*rva, *execute_rva, *ring_rva))?,
            Row::RingLoad { rva, ring_rva, .. } => once(&mut ring.1, (*rva, 0, *ring_rva))?,
            Row::ArenaExecute { rva, execute_rva, .. } => once(&mut arena.0, (*rva, *execute_rva, 0))?,
            Row::ArenaBatchExecute { rva, execute_rva, .. } => once(&mut arena.1, (*rva, *execute_rva, 0))?,
            Row::BatchLoad { rva, .. } => once(&mut batch.0, (*rva, 0, 0))?,
            Row::ArenaDirect { rva, direct_rva, .. } => once(&mut batch.1, (*rva, *direct_rva, 0))?,
            Row::BatchFlagTest { rva, .. } => once(&mut batch.2, (*rva, 0, 0))?,
            Row::RingCreate { rva, create_rva, .. } => creates.push((*rva, *create_rva)),
            Row::RingStore { rva, slot_rva, .. } => stores.push((*rva, *slot_rva)),
            Row::BatchTasks { bytes, .. } => tasks.push(bytes.len()),
            Row::RingProduct { rva, bytes } => product.push((*rva, *bytes)),
        }
    }
    if tasks.len() != TASK_SITES || tasks[0] == tasks[1] {
        return Err(BAD_ROW);
    }
    let (Some(t), Some(tl), Some(r), Some(rl)) = (tess.0, tess.1, ring.0, ring.1) else {
        return Err(BAD_ROW);
    };
    if t.2 != tl.2 || !near(tl.0, t.0) || r.2 != rl.2 || !near(rl.0, r.0) || r.1 != t.1 {
        return Err(BAD_ROW);
    }
    product.sort_unstable();
    let [first, second] = product[..] else { return Err(BAD_ROW) };
    if [first.1, second.1] != PRODUCT || second.0 >= rl.0 || r.0 - first.0 > PRODUCT_SPAN {
        return Err(BAD_ROW);
    }
    let ((Some(pool), Some(call)), (Some(load), Some(direct), Some(test))) = (arena, batch) else {
        return Err(BAD_ROW);
    };
    let ordered = load.0 < direct.0 && direct.0 < test.0 && test.0 < call.0 && call.0 - test.0 <= ARM;
    if pool.1 != call.1 || direct.1 == call.1 || !ordered {
        return Err(BAD_ROW);
    }
    if creates.len() != RING_SLOTS || stores.len() != RING_SLOTS || creates.iter().any(|c| c.1 != creates[0].1) {
        return Err(BAD_ROW);
    }
    creates.sort_unstable();
    stores.sort_unstable();
    for (i, (create, store)) in creates.iter().zip(&stores).enumerate() {
        if !near(create.0, store.0) || store.1 != r.2 + 8 * i {
            return Err(BAD_ROW);
        }
    }
    Ok(())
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
    unsafe { install::live(image_base, rows.iter().map(|row| row.site()), REFUSALS) }?;
    // Targets first: a redirected call never finds its original unset.
    for row in &rows {
        match row {
            Row::Execute { execute_rva, buffer_rva, .. } => set_execute(image_base + execute_rva, image_base + buffer_rva),
            Row::RingExecute { ring_rva, .. } => set_ring(image_base + ring_rva),
            Row::ArenaExecute { execute_rva, .. } => set_arena(image_base + execute_rva),
            Row::ArenaDirect { direct_rva, .. } => set_direct(image_base + direct_rva),
            Row::RingCreate { create_rva, .. } => set_create(image_base + create_rva),
            _ => {}
        }
    }
    for row in &rows {
        let (rva, bytes, hook) = match row {
            Row::Execute { rva, bytes, .. } => (rva, bytes, host_records_execute as *const () as usize),
            Row::RingExecute { rva, bytes, .. } => (rva, bytes, ring_entry as *const () as usize),
            Row::ArenaExecute { rva, bytes, .. } => (rva, bytes, arena_execute as *const () as usize),
            Row::ArenaBatchExecute { rva, bytes, .. } => (rva, bytes, arena_batch_entry as *const () as usize),
            Row::RingCreate { rva, bytes, .. } => (rva, bytes, ring_create as *const () as usize),
            Row::BatchTasks { rva, bytes } => {
                let new = tasks_load(bytes, BATCH_TASKS).ok_or(BAD_ROW)?;
                // SAFETY: the bytes were just compared with the image; the
                // same instruction with another immediate, before the title
                // runs.
                unsafe { patch(image_base + rva, bytes, &new) }.map_err(|_| PATCH_FAILED)?;
                continue;
            }
            _ => continue,
        };
        let old: &[u8; 5] = (*bytes).try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        if unsafe { call_site(image_base + rva, old, hook) }.is_err() {
            return Err(PATCH_FAILED);
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("indirect-mesh", BAD_TABLE);
    };
    crate::audit::run(
        "indirect-mesh",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| {
            let (rva, len) = row.span();
            (rva, len, row.writes())
        },
        shape,
    )
}
