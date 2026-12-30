//! Site rows and installation of `create/bvh-memory`: verify every row
//! against the loaded image first, then patch; no partial install.
//!
//! Patch forms (field `form`):
//! - `node-alloc-call`: a 5-byte `call rel32` to an engine function is
//!   redirected to the host allocation of the object named by field `node`.
//! - `structure-alloc-call`: a 5-byte `call rel32` to the node-alloc core's
//!   thunk (field `alloc_rva`) with flag 0, one structure of the title's
//!   arena, is redirected to the host allocation of a bottom level.
//! - `free-entry`: the first instructions of the title's free become a jump to
//!   the host free, which takes every address (same `rcx`).
//! - `scene-build-call`: the 5-byte `call rel32` by which the title's
//!   top-level build loop asks whether a scene has content (field
//!   `valid_rva`) is redirected to [`scene::build_scene`]; the other fields
//!   place the scene's top-level addresses ([`Layout`]).
//! - `instance-writer-call`: the 5-byte `call rel32` by which the same loop
//!   writes a structure's instance list (field `writer_rva`) is redirected to
//!   [`instances::write_instances`], which runs it; the other fields place
//!   the list's records ([`instances::Layout`]).
//! - `instance-loop`: the start of the loop of that function that writes the
//!   descriptors becomes a call of [`instances::write_rows`] and a jump to the
//!   code after the loop. The rows `instance-loop-rest` and
//!   `instance-loop-end` follow it without a gap and are compared, not
//!   written; the last one ends with a short jump to that code.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_site, call_target, patch, place_code, replace};

use super::scene::{self, Layout};
use super::{
    Node, SEAM, instance_rows, instances, node_alloc_arena_base, node_alloc_bottom_level, node_alloc_top_level, node_free,
    structure_alloc,
};

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/bvh-memory.toml");

/// The node-alloc call sites: one per [`Node`].
pub const NODE_SITES: usize = 3;
/// The allocations of one structure of the title's arena: two build and two
/// compaction destinations.
pub const STRUCTURE_SITES: usize = 4;
/// The build decision of the title's top-level loop.
pub const SCENE_SITES: usize = 1;
/// The instance list writer's call in that loop.
pub const WRITER_SITES: usize = 1;
/// The writer's loop: the bytes written over, and the rest of it in three.
pub const LOOP_SITES: usize = 4;
/// `jmp rel8`, the last instruction of the loop.
const JMP_SHORT: u8 = 0xEB;

const BAD_TABLE: Refusal = Refusal::new("bvh-memory-site-table");
const BAD_IMAGE: Refusal = Refusal::new("bvh-memory-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("bvh-memory-site-row");
const BAD_BYTES: Refusal = Refusal::new("bvh-memory-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("bvh-memory-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Alloc(Node),
    /// The allocation of one arena structure; the RVA of the engine function
    /// called.
    Structure(usize),
    /// The scene build decision; the RVA of the title's own test.
    Scene(usize, Layout),
    /// The instance list writer; the RVA of the title's own function.
    Writer(usize, instances::Layout),
    /// The start of the writer's loop.
    Loop,
    LoopRest,
    /// The last of it; the RVA of the code after the loop.
    LoopEnd(usize),
    Free,
}

struct Row<'a> {
    rva: usize,
    bytes: &'a [u8],
    form: Form,
}

fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    if entry.seam != SEAM {
        return Err(BAD_ROW);
    }
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let text = |key: &str| entry.fields.get(key).and_then(|field| field.as_str());
    let number = |key: &str| {
        let value = entry.fields.get(key).and_then(|field| field.as_int());
        value.and_then(|value| usize::try_from(value).ok()).ok_or(BAD_ROW)
    };
    let form = match text("form") {
        Some("node-alloc-call") if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::Alloc(text("node").and_then(Node::from_name).ok_or(BAD_ROW)?)
        }
        Some("structure-alloc-call") => {
            let alloc = number("alloc_rva")?;
            if call_target(rva, bytes) != Some(alloc) {
                return Err(BAD_ROW);
            }
            Form::Structure(alloc)
        }
        Some("scene-build-call") => {
            let valid = number("valid_rva")?;
            if call_target(rva, bytes) != Some(valid) {
                return Err(BAD_ROW);
            }
            Form::Scene(
                valid,
                Layout {
                    count: number("count_at")?,
                    records: number("records_at")?,
                    stride: number("record_stride")?,
                    node: number("record_node_at")?,
                    entities: [number("entities_a_at")?, number("entities_b_at")?],
                },
            )
        }
        Some("instance-writer-call") => {
            let writer = number("writer_rva")?;
            if call_target(rva, bytes) != Some(writer) {
                return Err(BAD_ROW);
            }
            let bits = |key: &str| number(key).and_then(|value| u32::try_from(value).map_err(|_| BAD_ROW));
            let layout = instances::Layout {
                sources: number("sources_at")?,
                entries: number("entries_at")?,
                entries_mask: bits("entries_mask")?,
                select: number("select_at")?,
                stride: number("source_stride")?,
                member: number("source_member_at")?,
                member_shift: bits("source_member_shift")?,
                member_bits: bits("source_member_bits")?,
                address: number("source_address_at")?,
                written: number("record_count_at")?,
                descs: number("record_descs_at")?,
                result: number("record_result_at")?,
                scratch: number("record_scratch_at")?,
            };
            if !layout.is_sound() || !instance_rows::is_the_layout(&layout) {
                return Err(BAD_ROW);
            }
            Form::Writer(writer, layout)
        }
        Some("instance-loop") if bytes.len() == instance_rows::SPAN => Form::Loop,
        Some("instance-loop-rest") => Form::LoopRest,
        Some("instance-loop-end") => match bytes {
            [.., JMP_SHORT, over @ 0..=0x7F] => Form::LoopEnd(rva + bytes.len() + usize::from(*over)),
            _ => return Err(BAD_ROW),
        },
        Some("free-entry") if bytes.len() == 5 => Form::Free,
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, form })
}

/// The code after the writer's loop, from its rows, which follow one another
/// without a gap.
fn loop_exit(rows: &[Row<'_>]) -> Result<usize, Refusal> {
    let start = rows.iter().position(|row| row.form == Form::Loop).ok_or(BAD_ROW)?;
    let all = rows.get(start..start + LOOP_SITES).ok_or(BAD_ROW)?;
    match all {
        [_, Row { form: Form::LoopRest, .. }, Row { form: Form::LoopRest, .. }, Row { form: Form::LoopEnd(exit), .. }]
            if all.windows(2).all(|two| two[0].rva + two[0].bytes.len() == two[1].rva) =>
        {
            Ok(*exit)
        }
        _ => Err(BAD_ROW),
    }
}

fn shape_ok(rows: &[Row<'_>]) -> Result<(), Refusal> {
    loop_exit(rows)?;
    let count = |want: Form| rows.iter().filter(|row| row.form == want).count();
    let structures: Vec<usize> = rows
        .iter()
        .filter_map(|row| if let Form::Structure(alloc) = row.form { Some(alloc) } else { None })
        .collect();
    let ok = rows.len() == NODE_SITES + STRUCTURE_SITES + SCENE_SITES + WRITER_SITES + LOOP_SITES + 1
        && rows.iter().filter(|row| matches!(row.form, Form::Scene(..))).count() == SCENE_SITES
        && rows.iter().filter(|row| matches!(row.form, Form::Writer(..))).count() == WRITER_SITES
        && structures.len() == STRUCTURE_SITES
        && structures.iter().all(|alloc| *alloc == structures[0])
        && count(Form::Free) == 1
        && count(Form::Loop) == 1
        && [Node::ArenaBase, Node::TopLevel, Node::BottomLevel]
            .into_iter()
            .all(|node| count(Form::Alloc(node)) == 1);
    if ok { Ok(()) } else { Err(BAD_ROW) }
}

fn hook(form: Form) -> usize {
    match form {
        Form::Alloc(Node::ArenaBase) => node_alloc_arena_base as *const () as usize,
        Form::Alloc(Node::TopLevel) => node_alloc_top_level as *const () as usize,
        Form::Alloc(Node::BottomLevel) => node_alloc_bottom_level as *const () as usize,
        Form::Structure(_) => structure_alloc as *const () as usize,
        Form::Scene(..) => scene::build_scene as *const () as usize,
        Form::Writer(..) => instances::write_instances as *const () as usize,
        Form::Loop | Form::LoopRest | Form::LoopEnd(_) => instances::write_rows as *const () as usize,
        Form::Free => node_free as *const () as usize,
    }
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
}

/// Patches one verified row; returns the bytes now at the site. `exit`: the
/// RVA of the code after the writer's loop.
///
/// # Safety
/// `image_base + row.rva` holds `row.bytes` and no thread executes them.
unsafe fn apply(image_base: usize, row: &Row<'_>, exit: usize) -> Result<Vec<u8>, Refusal> {
    let at = image_base + row.rva;
    // SAFETY: by this function's contract.
    unsafe {
        match row.form {
            Form::Alloc(_) | Form::Structure(_) | Form::Scene(..) | Form::Writer(..) => call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook(row.form))
                .map_err(detour_failed)?,
            Form::Loop => {
                let near = place_code(at, &instance_rows::near_jump(hook(row.form))).map_err(detour_failed)?;
                let new = instance_rows::call_over_the_loop(at, near, image_base + exit).ok_or(PATCH_FAILED)?;
                patch(at, row.bytes, &new).map_err(detour_failed)?;
            }
            Form::LoopRest | Form::LoopEnd(_) => {}
            // The function's first instructions: nothing of it runs any more.
            Form::Free => replace(at, row.bytes, hook(row.form)).map_err(detour_failed)?,
        }
        Ok(std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec())
    }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table.
pub fn install_table(
    table: &SiteTable,
    image_base: usize,
    observed: &ImageIdentity,
) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape_ok(&rows)?;
    // SAFETY: a caller-supplied loaded image; the window is the row's five
    // bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let exit = loop_exit(&rows)?;
    // The target first: a redirected call never finds its original unset.
    if let Some((valid, layout)) =
        rows.iter().find_map(|row| if let Form::Scene(valid, layout) = row.form { Some((valid, layout)) } else { None })
    {
        scene::set_title(image_base + valid, layout)?;
    }
    if let Some((writer, layout)) =
        rows.iter().find_map(|row| if let Form::Writer(writer, layout) = row.form { Some((writer, layout)) } else { None })
    {
        instances::set_title(image_base + writer, layout)?;
    }
    let mut done: Vec<(usize, &[u8], Vec<u8>)> = Vec::with_capacity(rows.len());
    for row in &rows {
        // SAFETY: the bytes were just compared with the image and the title
        // has not started (the patch writers refuse otherwise).
        match unsafe { apply(image_base, row, exit) } {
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

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("bvh-memory", BAD_TABLE);
    };
    crate::audit::run(
        "bvh-memory",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), !matches!(row.form, Form::LoopRest | Form::LoopEnd(_))),
        shape_ok,
    )
}

#[cfg(test)]
pub(super) fn loop_exit_of(table: &SiteTable) -> Result<usize, Refusal> {
    let rows: Vec<Row<'_>> = table.by_seam(SEAM).map(decode).collect::<Result<_, _>>()?;
    shape_ok(&rows)?;
    loop_exit(&rows)
}
