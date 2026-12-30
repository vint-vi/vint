//! Site rows and installation of the `rt-native-dxr` seam: verify every row
//! against the loaded image first, then patch; a patch that fails puts back
//! what was written. No partial install.
//!
//! Patch forms (field `form`):
//! - `postbuild-dest-gpu-va`: the `add r9, [r8+18h]` (`4d 03 48 18`) of the
//!   batched builds that adds the postbuild record's
//!   console backing `+0x18` to the slot offset; its displacement is
//!   rewritten `old` 0x18 -> `new` 0x38, the record's GPU VA on PC (fields
//!   `old`, `new`; same length). The span is that instruction and the next
//!   one, unchanged (the table's five-byte minimum).
//! - `scratch-gpu-va`: the `mov rax, [rax+18h]` (`48 8b 40 18`) of the
//!   one writer of the builds' scratch base: it reads the console backing
//!   `+0x18` of the scratch buffer record (a 40 MiB bind-0x80 GPU-only UAV
//!   buffer), which is 0 on PC. Rewritten `old` 0x18 -> `new` 0x38, the
//!   record's GPU VA. The span is that instruction and the next one
//!   (`mov [rip+disp32], rax`, unchanged).
//! - `geometry-gpu-va`: one `mov r64, [r64+18h]` or `add r64, [r64+18h]` (REX.W,
//!   `8b`/`03`, ModRM mod 01 without SIB, disp8 `old`) by which a BLAS geometry
//!   writer reads a vertex or index buffer record's console backing `+0x18` to form
//!   the geometry's GPU address (sources at the rows). On PC that word is 0 for a
//!   GPU-only buffer and a CPU pointer for a resource-content or upload buffer;
//!   `create/buffer` writes the GPU VA at `+0x38`. Rewritten `old` 0x18 -> `new` 0x38
//!   (same length). The span is that instruction and the next one, unchanged (8 to 12
//!   bytes).
//! - `rehydrate-dest-owned`: the region allocator (0,2) ownership query
//!   `call [r8+0C0h]` (`41 ff 90 c0 00 00 00`) on a streamed slot's destination at
//!   retirement becomes a call to [`super::rehydrate_dest::dest_owned`].
//! - `hit-positions-deformed`, `hit-positions-strands`, `hit-strand-record`,
//!   `hit-primitive-record`: the 5-byte calls of [`super::hit_positions`].
//!   The functions the calls named are
//!   read out of the rows' own displacements; the strand row also names the
//!   dword of the strands' first vertex (`first_vertex`, an RVA).

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_site, call_stub, patch};

use crate::cpu_heaps::far_jump;

use super::arena_geometry::arena_geometry_va;
use super::hit_positions::{self, Title};
use super::rehydrate_dest::{dest_owned, dest_store_entry};
use super::SEAM;

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/rt-instance-flags.toml");

const BAD_TABLE: Refusal = Refusal::new("xdxr-site-table");
const BAD_IMAGE: Refusal = Refusal::new("xdxr-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("xdxr-site-row");
const BAD_BYTES: Refusal = Refusal::new("xdxr-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("xdxr-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// `add r9, qword [r8+disp8]` without its displacement byte.
const ADD_R9_R8_DISP8: [u8; 3] = [0x4D, 0x03, 0x48];
/// The postbuild record's console backing and its PC GPU VA (`create/buffer`
/// writes the GPU VA at `+0x38`).
const BACKING_OFFSET: u8 = 0x18;
const GPU_VA_OFFSET: u8 = 0x38;
/// The two batched builds that fill postbuild descriptors.
const POSTBUILD_SITES: usize = 2;
/// `mov rax, qword [rax+disp8]` without its displacement byte, and the
/// `mov qword [rip+disp32], rax` opcode that follows it at the scratch site.
const MOV_RAX_RAX_DISP8: [u8; 3] = [0x48, 0x8B, 0x40];
const MOV_RIP_RAX: [u8; 3] = [0x48, 0x89, 0x05];
/// The bytes of the scratch-base site: both instructions.
const SCRATCH_SPAN: usize = 11;
/// The BLAS geometry address reads.
const GEOMETRY_SITES: usize = 21;
/// The span of a geometry row: the 4-byte read and its whole next
/// instruction.
const GEOMETRY_SPAN_MIN: usize = 8;
const GEOMETRY_SPAN_MAX: usize = 12;
/// `mov [r12+20h], r14`: the streamed slot's destination store.
const DEST_STORE: [u8; 5] = [0x4D, 0x89, 0x74, 0x24, 0x20];
/// `call qword [r8+0C0h]`: the allocator's ownership query.
const OWNED_CALL: [u8; 7] = [0x41, 0xFF, 0x90, 0xC0, 0x00, 0x00, 0x00];
/// The ownership queries on a streamed destination (retire record, free).
const OWNED_SITES: usize = 2;
/// The arena geometry address steps (vertex, index) in an engine function.
const ARENA_GEOMETRY_SITES: usize = 2;
/// The calls of [`super::hit_positions`], one of each kind.
const HIT_SITES: usize = 4;
/// `mov r64, r/m64` and `add r64, r/m64`.
const MOV_LOAD: u8 = 0x8B;
const ADD_LOAD: u8 = 0x03;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    PostbuildDest([u8; 8]),
    ScratchBase([u8; SCRATCH_SPAN]),
    GeometryAddress([u8; GEOMETRY_SPAN_MAX]),
    DestStore,
    DestOwned,
    ArenaGeometryCall,
    Hit(Hit),
}

/// The calls of [`super::hit_positions`], one row each.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hit {
    Deformed,
    Strands,
    /// With the RVA of the strands' first vertex.
    StrandRecord(usize),
    PrimitiveRecord,
}

impl Hit {
    fn hook(self) -> usize {
        let hook = match self {
            Hit::Deformed => hit_positions::deformed_positions_view as *const (),
            Hit::Strands => hit_positions::strand_positions_view as *const (),
            Hit::StrandRecord(_) => hit_positions::strand_record_entry as *const (),
            Hit::PrimitiveRecord => hit_positions::primitive_record_entry as *const (),
        };
        hook as usize
    }
}

struct Row<'a> {
    rva: usize,
    bytes: &'a [u8],
    form: Form,
}

fn int(entry: &SiteEntry, key: &str) -> Result<u8, Refusal> {
    entry
        .fields
        .get(key)
        .and_then(|field| field.as_int())
        .and_then(|value| u8::try_from(value).ok())
        .ok_or(BAD_ROW)
}

fn rva_field(entry: &SiteEntry, key: &str) -> Result<usize, Refusal> {
    let value = entry.fields.get(key).and_then(|field| field.as_int());
    value.and_then(|value| usize::try_from(value).ok()).ok_or(BAD_ROW)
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
    let form = match entry.fields.get("form").and_then(|field| field.as_str()) {
        Some("postbuild-dest-gpu-va") if bytes.len() == 8 && bytes[..3] == ADD_R9_R8_DISP8 => {
            let (old, new) = (int(entry, "old")?, int(entry, "new")?);
            if old != BACKING_OFFSET || bytes[3] != old || new != GPU_VA_OFFSET {
                return Err(BAD_ROW);
            }
            let mut patched = [0u8; 8];
            patched.copy_from_slice(bytes);
            patched[3] = new;
            Form::PostbuildDest(patched)
        }
        Some("scratch-gpu-va")
            if bytes.len() == SCRATCH_SPAN
                && bytes[..3] == MOV_RAX_RAX_DISP8
                && bytes[4..7] == MOV_RIP_RAX =>
        {
            let (old, new) = (int(entry, "old")?, int(entry, "new")?);
            if old != BACKING_OFFSET || bytes[3] != old || new != GPU_VA_OFFSET {
                return Err(BAD_ROW);
            }
            let mut patched = [0u8; SCRATCH_SPAN];
            patched.copy_from_slice(bytes);
            patched[3] = new;
            Form::ScratchBase(patched)
        }
        Some("geometry-gpu-va")
            if (GEOMETRY_SPAN_MIN..=GEOMETRY_SPAN_MAX).contains(&bytes.len())
                && geometry_read(bytes) =>
        {
            let (old, new) = (int(entry, "old")?, int(entry, "new")?);
            if old != BACKING_OFFSET || bytes[3] != old || new != GPU_VA_OFFSET {
                return Err(BAD_ROW);
            }
            let mut patched = [0u8; GEOMETRY_SPAN_MAX];
            patched[..bytes.len()].copy_from_slice(bytes);
            patched[3] = new;
            Form::GeometryAddress(patched)
        }
        Some("rehydrate-dest-store") if bytes == DEST_STORE => Form::DestStore,
        Some("rehydrate-dest-owned") if bytes == OWNED_CALL => Form::DestOwned,
        Some("arena-geometry-call") if bytes.len() == 5 && bytes[0] == 0xE8 => {
            Form::ArenaGeometryCall
        }
        Some(name) if bytes.len() == 5 && bytes[0] == 0xE8 => Form::Hit(match name {
            "hit-positions-deformed" => Hit::Deformed,
            "hit-positions-strands" => Hit::Strands,
            "hit-strand-record" => Hit::StrandRecord(rva_field(entry, "first_vertex")?),
            "hit-primitive-record" => Hit::PrimitiveRecord,
            _ => return Err(BAD_ROW),
        }),
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, form })
}

/// A REX.W `mov`/`add` load of `[base + disp8]` with no SIB byte (ModRM
/// mod 01, rm not 100): the displacement is byte 3.
fn geometry_read(bytes: &[u8]) -> bool {
    let (rex, opcode, modrm) = (bytes[0], bytes[1], bytes[2]);
    rex & 0xF8 == 0x48
        && (opcode == MOV_LOAD || opcode == ADD_LOAD)
        && modrm >> 6 == 1
        && modrm & 7 != 4
}

fn shape_ok(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let scratch = rows
        .iter()
        .filter(|row| matches!(row.form, Form::ScratchBase(_)))
        .count();
    let geometry = rows
        .iter()
        .filter(|row| matches!(row.form, Form::GeometryAddress(_)))
        .count();
    let stores = rows.iter().filter(|row| row.form == Form::DestStore).count();
    let owned = rows.iter().filter(|row| row.form == Form::DestOwned).count();
    let arena = rows.iter().filter(|row| row.form == Form::ArenaGeometryCall).count();
    let hits = rows.iter().filter(|row| matches!(row.form, Form::Hit(_))).count();
    title(rows, 0)?;
    let dests = rows.len() - scratch - geometry - stores - owned - arena - hits;
    if dests == POSTBUILD_SITES
        && scratch == 1
        && geometry == GEOMETRY_SITES
        && stores == 1
        && owned == OWNED_SITES
        && arena == ARENA_GEOMETRY_SITES
        && hits == HIT_SITES
    {
        Ok(())
    } else {
        Err(BAD_ROW)
    }
}

/// The title's functions behind the [`Hit`] calls, all four rows present;
/// the calls of a pair name one function.
fn title(rows: &[Row<'_>], image_base: usize) -> Result<Title, Refusal> {
    let named = |wanted: fn(Hit) -> bool| -> Result<usize, Refusal> {
        let row = rows.iter().find(|row| matches!(row.form, Form::Hit(hit) if wanted(hit))).ok_or(BAD_ROW)?;
        let rel: [u8; 4] = row.bytes.get(1..5).and_then(|b| b.try_into().ok()).ok_or(BAD_ROW)?;
        Ok((row.rva + 5).wrapping_add_signed(i32::from_le_bytes(rel) as isize))
    };
    let view_create = named(|hit| hit == Hit::Deformed)?;
    let record_word = named(|hit| hit == Hit::PrimitiveRecord)?;
    if named(|hit| hit == Hit::Strands)? != view_create || named(|hit| matches!(hit, Hit::StrandRecord(_)))? != record_word {
        return Err(BAD_ROW);
    }
    let first_vertex = rows
        .iter()
        .find_map(|row| if let Form::Hit(Hit::StrandRecord(at)) = row.form { Some(at) } else { None })
        .ok_or(BAD_ROW)?;
    Ok(Title {
        view_create: image_base + view_create,
        record_word: image_base + record_word,
        strand_first_vertex: image_base + first_vertex,
    })
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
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
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    hit_positions::set_title(title(&rows, image_base)?);
    // Every row verified: patch, putting back what was written on a failure.
    let mut done: Vec<(usize, &[u8], Vec<u8>)> = Vec::with_capacity(rows.len());
    for row in &rows {
        let at = image_base + row.rva;
        // SAFETY: the bytes were just compared with the image and the title
        // has not started (the patch writer refuses otherwise).
        let result = unsafe {
            match row.form {
                Form::PostbuildDest(new) => patch(at, row.bytes, &new),
                Form::ScratchBase(new) => patch(at, row.bytes, &new),
                Form::GeometryAddress(new) => patch(at, row.bytes, &new[..row.bytes.len()]),
                Form::DestStore => {
                    call_stub(at, row.bytes, &far_jump(dest_store_entry as *const () as usize))
                }
                Form::DestOwned => {
                    call_stub(at, row.bytes, &far_jump(dest_owned as *const () as usize))
                }
                Form::ArenaGeometryCall => {
                    let original: [u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
                    call_site(at, &original, arena_geometry_va as *const () as usize)
                }
                Form::Hit(hit) => {
                    let original: [u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
                    call_site(at, &original, hit.hook())
                }
            }
        };
        match result {
            Ok(()) => {
                // SAFETY: the bytes just written.
                let now = unsafe { std::slice::from_raw_parts(at as *const u8, row.bytes.len()) };
                done.push((at, row.bytes, now.to_vec()));
            }
            Err(error) => {
                for (at, old, now) in done.iter().rev() {
                    // SAFETY: restores bytes this call wrote, before the title runs.
                    let _ = unsafe { patch(*at, now, old) };
                }
                return Err(detour_failed(error));
            }
        }
    }
    Ok(())
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("xdxr", BAD_TABLE);
    };
    crate::audit::run(
        "xdxr",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), true),
        shape_ok,
    )
}

#[cfg(test)]
pub(super) fn rows_of(table: &SiteTable) -> Result<Vec<(usize, Option<Vec<u8>>)>, Refusal> {
    let rows: Vec<Row<'_>> = table.by_seam(SEAM).map(decode).collect::<Result<_, _>>()?;
    shape_ok(&rows)?;
    Ok(rows
        .iter()
        .map(|row| match row.form {
            Form::PostbuildDest(new) => (row.rva, Some(new.to_vec())),
            Form::ScratchBase(new) => (row.rva, Some(new.to_vec())),
            Form::GeometryAddress(new) => (row.rva, Some(new[..row.bytes.len()].to_vec())),
            Form::DestStore | Form::DestOwned | Form::ArenaGeometryCall | Form::Hit(_) => (row.rva, None),
        })
        .collect())
}

#[cfg(test)]
pub(super) fn title_of(table: &SiteTable, image_base: usize) -> Result<Title, Refusal> {
    let rows: Vec<Row<'_>> = table.by_seam(SEAM).map(decode).collect::<Result<_, _>>()?;
    title(&rows, image_base)
}
