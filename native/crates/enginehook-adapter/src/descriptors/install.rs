//! Site rows and installation of the fill seam: verify every row against the
//! loaded image first, record the facts, then patch; a patch that fails puts
//! back what was written. No partial install.
//!
//! Forms (field `form`): `fill-call` (field `filler` = `a` | `b`), `entry-tripwire`
//! (field `filler`), `shared-fill`, `builder` (patches nothing), `fill-layout` (patches
//! nothing; the object-relative tables and the default array RVAs). Of the shared
//! tables' two builders: `shared-once` and `shared-block` (their calls of the fill and
//! of the constants block's writer), `shared-tables`, `shared-flags` and `shared-blocks`
//! (patch nothing; the instruction that names the address).

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_site, call_target, patch, patch_data, replace};

use super::arena_rows::{self, SEAM_NODES};
use super::regions;
use super::shared::{Shared, fill_shared_once, shared_block};
use super::walk::{Builder, Builders, Layout};
use super::{FACTS, Facts, SEAM, fill_a, fill_b, fill_shared, raw_fill_tripwire};

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/descriptors.toml");

/// Fill rows the table carries: three calls, two entry tripwires, the shared
/// tables' writer, four builders, one layout, nine of the shared tables' two
/// builders. The regions and node-arena rows are [`arena_rows::ROW_COUNT`].
pub const ROW_COUNT: usize = 20;

const BAD_TABLE: Refusal = Refusal::new("descriptors-site-table");
const BAD_IMAGE: Refusal = Refusal::new("descriptors-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("descriptors-site-row");
const BAD_BYTES: Refusal = Refusal::new("descriptors-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("descriptors-patch-failed");
const SECOND: Refusal = Refusal::new("descriptors-second-install");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// The shared tables' writer saves seven registers and makes its frame.
const SHARED_ENTRY: [u8; 14] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Filler {
    A,
    B,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SharedPart {
    Tables,
    Flags,
    Blocks,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Form {
    Call(Filler),
    Tripwire(Filler),
    /// The entry of the shared tables' writer.
    Shared,
    /// A shared table builder's call of that writer; the value is its RVA.
    SharedOnce(usize),
    /// Its call of the constants block's writer; the same.
    SharedBlock(usize),
    /// The instruction that names the tables, the flags or the bitmap's
    /// pointer; the value is the address it names.
    SharedAt(SharedPart, usize),
    Builder(usize),
    Layout(Layout),
}

pub(super) struct Row<'a> {
    pub rva: usize,
    pub bytes: &'a [u8],
    pub form: Form,
}

fn text<'a>(entry: &'a SiteEntry, key: &str) -> Option<&'a str> {
    entry.fields.get(key).and_then(|field| field.as_str())
}

fn int(entry: &SiteEntry, key: &str) -> Result<usize, Refusal> {
    entry
        .fields
        .get(key)
        .and_then(|field| field.as_int())
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(BAD_ROW)
}

fn filler(entry: &SiteEntry) -> Result<Filler, Refusal> {
    match text(entry, "filler") {
        Some("a") => Ok(Filler::A),
        Some("b") => Ok(Filler::B),
        _ => Err(BAD_ROW),
    }
}

/// `add rcx, imm32; jmp rel32`: the shape of every fill and builder entry.
fn is_entry_thunk(bytes: &[u8]) -> bool {
    bytes.len() == 12 && bytes[..3] == [0x48, 0x81, 0xC1] && bytes[7] == 0xE9
}

/// The RVA a 7-byte `lea`/`mov r64, [rip + disp32]` with the opcode `opcode` names.
fn named(rva: usize, bytes: &[u8], opcode: [u8; 3]) -> Result<usize, Refusal> {
    let [a, b, c, rel @ ..] = bytes else { return Err(BAD_ROW) };
    let rel: [u8; 4] = rel.try_into().map_err(|_| BAD_ROW)?;
    if [*a, *b, *c] != opcode {
        return Err(BAD_ROW);
    }
    (rva + bytes.len()).checked_add_signed(i32::from_le_bytes(rel) as isize).ok_or(BAD_ROW)
}

/// Decodes one row (`image_base` makes the default RVAs absolute).
pub(super) fn decode(entry: &SiteEntry, image_base: usize) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    if entry.seam != SEAM {
        return Err(BAD_ROW);
    }
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let form = match text(entry, "form") {
        Some("fill-call") if bytes.len() == 5 && bytes[0] == 0xE8 => Form::Call(filler(entry)?),
        Some("entry-tripwire") if is_entry_thunk(bytes) => Form::Tripwire(filler(entry)?),
        Some("shared-fill") if bytes == SHARED_ENTRY => Form::Shared,
        Some("shared-once") => Form::SharedOnce(call_target(rva, bytes).ok_or(BAD_ROW)?),
        Some("shared-block") => Form::SharedBlock(call_target(rva, bytes).ok_or(BAD_ROW)?),
        // lea rdx / lea r12 / mov rax
        Some("shared-tables") => Form::SharedAt(SharedPart::Tables, named(rva, bytes, [0x48, 0x8D, 0x15])?),
        Some("shared-flags") => Form::SharedAt(SharedPart::Flags, named(rva, bytes, [0x4C, 0x8D, 0x25])?),
        Some("shared-blocks") => Form::SharedAt(SharedPart::Blocks, named(rva, bytes, [0x48, 0x8B, 0x05])?),
        Some("builder") if is_entry_thunk(bytes) => Form::Builder(match text(entry, "builder") {
            Some("a1") => 0,
            Some("a3") => 1,
            Some("b1") => 2,
            Some("b3") => 3,
            _ => return Err(BAD_ROW),
        }),
        Some("fill-layout") => Form::Layout(Layout {
            dirty1: int(entry, "dirty1")?,
            node1: int(entry, "node1")?,
            node2: int(entry, "node2")?,
            dirty3: int(entry, "dirty3")?,
            node3: int(entry, "node3")?,
            default1: image_base + int(entry, "default1_rva")?,
            default2: image_base + int(entry, "default2_rva")?,
            default3: image_base + int(entry, "default3_rva")?,
        }),
        _ => return Err(BAD_ROW),
    };
    Ok(Row { rva, bytes, form })
}

/// The facts the rows name, when the table has exactly the contract's rows:
/// two `a` calls, one `b` call, one tripwire per filler, the shared tables'
/// writer, each builder once, one layout, and the shared tables' two builders
/// agreeing in every address.
pub(super) fn facts(rows: &[Row<'_>], image_base: usize) -> Result<Facts, Refusal> {
    let count = |want: &dyn Fn(&Form) -> bool| rows.iter().filter(|row| want(&row.form)).count();
    if rows.len() != ROW_COUNT
        || count(&|f| *f == Form::Call(Filler::A)) != 2
        || count(&|f| *f == Form::Call(Filler::B)) != 1
        || count(&|f| *f == Form::Tripwire(Filler::A)) != 1
        || count(&|f| *f == Form::Tripwire(Filler::B)) != 1
        || count(&|f| *f == Form::Shared) != 1
        || count(&|f| matches!(f, Form::Layout(_))) != 1
    {
        return Err(BAD_ROW);
    }
    let mut builders: [Option<Builder>; 4] = [None; 4];
    let mut layout = None;
    for row in rows {
        match row.form {
            Form::Builder(index) => {
                if builders[index].is_some() {
                    return Err(BAD_ROW);
                }
                // SAFETY: the row's verified entry is the engine's builder
                // thunk `(obj, page, old, size) -> node` (walk.rs).
                builders[index] = Some(unsafe {
                    std::mem::transmute::<usize, Builder>(image_base + row.rva)
                });
            }
            Form::Layout(value) => layout = Some(value),
            _ => {}
        }
    }
    let [Some(a1), Some(a3), Some(b1), Some(b3)] = builders else {
        return Err(BAD_ROW);
    };
    // `count` rows of one kind, all with one value.
    let agreed = |count: usize, value: &dyn Fn(&Form) -> Option<usize>| {
        let found: Vec<usize> = rows.iter().filter_map(|row| value(&row.form)).collect();
        (found.len() == count && found.iter().all(|one| *one == found[0])).then(|| found[0]).ok_or(BAD_ROW)
    };
    let part = |want: SharedPart| {
        move |form: &Form| match form {
            Form::SharedAt(part, at) if *part == want => Some(*at),
            _ => None,
        }
    };
    let fill = agreed(2, &|form| if let Form::SharedOnce(to) = form { Some(*to) } else { None })?;
    if !rows.iter().any(|row| row.form == Form::Shared && row.rva == fill) {
        return Err(BAD_ROW);
    }
    let block = agreed(2, &|form| if let Form::SharedBlock(to) = form { Some(*to) } else { None })?;
    let shared = Shared {
        tables: image_base + agreed(1, &part(SharedPart::Tables))?,
        flags: image_base + agreed(2, &part(SharedPart::Flags))?,
        blocks: image_base + agreed(2, &part(SharedPart::Blocks))?,
        // SAFETY: the verified calls' own target, `(context, record, 0)`.
        block: unsafe { std::mem::transmute::<usize, super::shared::Block>(image_base + block) },
    };
    Ok(Facts {
        shared,
        layout: layout.ok_or(BAD_ROW)?,
        a: Builders { section1: a1, section3: a3 },
        b: Builders { section1: b1, section3: b3 },
    })
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
}

/// Patches one verified row; `None` for a row that patches nothing.
///
/// # Safety
/// `image_base + row.rva` holds `row.bytes` and no thread executes them.
unsafe fn apply(image_base: usize, row: &Row<'_>) -> Result<Option<Vec<u8>>, Refusal> {
    let at = image_base + row.rva;
    // SAFETY: by this function's contract.
    unsafe {
        match row.form {
            Form::Builder(_) | Form::Layout(_) | Form::SharedAt(..) => return Ok(None),
            Form::Call(which) => {
                let hook = match which {
                    Filler::A => fill_a as *const () as usize,
                    Filler::B => fill_b as *const () as usize,
                };
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook).map_err(detour_failed)?;
            }
            Form::SharedOnce(_) | Form::SharedBlock(_) => {
                let hook = match row.form {
                    Form::SharedOnce(_) => fill_shared_once as *const () as usize,
                    _ => shared_block as *const () as usize,
                };
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook).map_err(detour_failed)?;
            }
            Form::Tripwire(_) => {
                replace(at, row.bytes, raw_fill_tripwire as *const () as usize).map_err(detour_failed)?;
            }
            Form::Shared => {
                replace(at, row.bytes, fill_shared as *const () as usize).map_err(detour_failed)?;
            }
        }
        Ok(Some(std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec()))
    }
}

/// Installs the fill seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)
}

/// [`install`] over a given table.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    let rows: Vec<Row<'_>> = table
        .by_seam(SEAM)
        .map(|entry| decode(entry, image_base))
        .collect::<Result<_, _>>()?;
    let arena: Vec<arena_rows::Row<'_>> = table
        .sites
        .iter()
        .filter(|entry| entry.seam == regions::SEAM || entry.seam == SEAM_NODES)
        .map(|entry| arena_rows::decode(entry, image_base))
        .collect::<Result<_, _>>()?;
    if rows.len() + arena.len() != table.sites.len() {
        return Err(BAD_ROW);
    }
    let facts = facts(&rows, image_base)?;
    let region_facts = arena_rows::facts(&arena)?;
    let windows = rows.iter().map(|row| (row.rva, row.bytes)).chain(arena.iter().map(|row| (row.rva, row.bytes)));
    // SAFETY: a caller-supplied loaded image; the window is the row's few
    // bytes.
    unsafe { install::live(image_base, windows, REFUSALS) }?;
    // The hooks read the facts: they exist before the first patch.
    FACTS.set(facts).map_err(|_| SECOND)?;
    regions::FACTS.set(region_facts).map_err(|_| SECOND)?;
    // (address, old, new, data): a data row is put back as data.
    let mut done: Vec<(usize, &[u8], Vec<u8>, bool)> = Vec::with_capacity(rows.len() + arena.len());
    let patches = rows.iter().map(|row| (row.rva, row.bytes, Patch::Fill(row)));
    let patches = patches.chain(arena.iter().map(|row| (row.rva, row.bytes, Patch::Arena(row))));
    for (rva, bytes, row) in patches {
        // SAFETY: the bytes were just compared with the image and the title
        // has not started (the patch writers refuse otherwise).
        let (applied, data) = match row {
            // SAFETY: as above, this row's bytes were compared with the image.
            Patch::Fill(row) => (unsafe { apply(image_base, row) }, false),
            // SAFETY: as above, this row's bytes were compared with the image.
            Patch::Arena(row) => (unsafe { arena_rows::apply(image_base, row) }, arena_rows::writes_data(row)),
        };
        match applied {
            Ok(Some(new)) => done.push((image_base + rva, bytes, new, data)),
            Ok(None) => {}
            Err(refusal) => {
                for (at, old, new, data) in done.iter().rev() {
                    // SAFETY: the bytes this function wrote, put back.
                    let _ = unsafe { if *data { patch_data(*at, new, old) } else { patch(*at, new, old) } };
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
        return crate::audit::Audit::refused("descriptors", BAD_TABLE);
    };
    let base = image.as_ptr() as usize;
    crate::audit::run(
        "descriptors",
        &table,
        image,
        observed,
        &[SEAM, regions::SEAM, SEAM_NODES],
        REFUSALS,
        |entry| {
            if entry.seam == SEAM {
                decode(entry, base).map(AnyRow::Fill)
            } else {
                arena_rows::decode(entry, base).map(AnyRow::Arena)
            }
        },
        |row| match row {
            AnyRow::Fill(row) => (row.rva, row.bytes.len(), !matches!(row.form, Form::Builder(_) | Form::Layout(_) | Form::SharedAt(..))),
            AnyRow::Arena(row) => (row.rva, row.bytes.len(), row.patches()),
        },
        |rows| {
            let mut fill = Vec::new();
            let mut arena = Vec::new();
            for row in rows {
                match row {
                    AnyRow::Fill(row) => fill.push(Row { rva: row.rva, bytes: row.bytes, form: row.form }),
                    AnyRow::Arena(row) => arena.push(arena_rows::Row { rva: row.rva, bytes: row.bytes, form: row.form }),
                }
            }
            facts(&fill, base)?;
            arena_rows::facts(&arena).map(|_| ())
        },
    )
}

/// A decoded row of either family (the offline audit).
enum AnyRow<'a> {
    Fill(Row<'a>),
    Arena(arena_rows::Row<'a>),
}

/// One row to patch, of either row family.
enum Patch<'r, 'a> {
    Fill(&'r Row<'a>),
    Arena(&'r arena_rows::Row<'a>),
}
