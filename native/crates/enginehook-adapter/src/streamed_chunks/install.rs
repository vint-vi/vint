//! Site rows and installation of the streamed-chunk seam: verify every row
//! against the loaded image first, then patch; no partial install.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{DetourError, call_site, jump_stub, patch, replace};

use std::sync::atomic::{AtomicUsize, Ordering};

use super::{
    SEAM, chunk_alloc, gpu, chunk_free, heap_free_unowned, page_count_map, slab_block_alloc,
    slab_block_free, texture_dictionary_placed, unwritten,
};

/// The site rows, compiled in next to the code that gives them meaning.
const ROWS: &str = include_str!("../../sites/streamed-chunks.toml");

const BAD_TABLE: Refusal = Refusal::new("streamed-chunks-site-table");
const BAD_IMAGE: Refusal = Refusal::new("streamed-chunks-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("streamed-chunks-site-row");
const BAD_BYTES: Refusal = Refusal::new("streamed-chunks-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("streamed-chunks-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// One row decoded: what replaces the instruction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Form {
    /// `call rel32` of a direct chunk ask, redirected to `chunk_alloc`.
    ChunkAlloc,
    /// `call rel32` of the slab's 4 KiB block ask, redirected to `slab_block_alloc`.
    SlabAlloc,
    /// `call rel32` of a direct chunk give-back, redirected to `chunk_free`.
    ChunkFree,
    /// `call rel32` of the slab's block give-back, redirected to `slab_block_free`.
    SlabFree,
    /// `jmp rel32` of the whole-map release, redirected to `page_count_map`.
    PageCountMap,
    /// `lea rcx,[rsp+20h]; call rel32` before the engine heap free's trap:
    /// a jump to a stub that runs both, then asks `heap_free_unowned`.
    HeapFreeUnowned,
    /// `call rel32` of an engine function at the end of the TxdStore place,
    /// redirected to `texture_dictionary_placed`.
    TexturesPlaced,
    /// `call rel32` of an engine function at the end of every other store place,
    /// redirected to `class_b_written` (no PC meaning).
    ClassBWritten,
    /// The same call at the end of the particle store's place, redirected to
    /// `particles_placed`.
    ParticlesPlaced,
    /// `call rel32` of an engine function in the streaming pass, redirected to
    /// `chunk_map_alloc`: the record's store is resolved for the chunk asks of
    /// that map.
    MapAlloc,
    /// `mov r64, imm64` of an address mask in the engine's page-map unpack: a
    /// fact, nothing patched; the GPU chunk tokens must pass through it whole
    /// ([`gpu::fits_page_map`]).
    PageMapMask,
    /// `call rel32` of an engine function for a block that is only a texture's
    /// placement, redirected to `unwritten_block_ask`.
    UnwrittenAsk,
    /// `call rel32` of an engine function in the slot take of every ask of that
    /// store, redirected to `external_slot_taken`.
    ExternalSlot,
}

/// Every form with the number of rows it has.
const FORMS: [(Form, usize); 13] = [
    (Form::ChunkAlloc, 2),
    (Form::SlabAlloc, 1),
    (Form::ChunkFree, 2),
    (Form::SlabFree, 1),
    (Form::PageCountMap, 1),
    (Form::HeapFreeUnowned, 1),
    (Form::TexturesPlaced, 1),
    (Form::ClassBWritten, 29),
    (Form::ParticlesPlaced, 1),
    (Form::MapAlloc, 1),
    (Form::PageMapMask, 2),
    (Form::UnwrittenAsk, 5),
    (Form::ExternalSlot, 1),
];

/// The displaced window of the heap-free row: `lea rcx,[rsp+20h]` then a
/// direct call (the engine's allocator-list release).
const HEAP_FREE_LEA: [u8; 5] = [0x48, 0x8D, 0x4C, 0x24, 0x20];

pub(super) struct Row<'a> {
    pub(super) rva: usize,
    pub(super) bytes: &'a [u8],
    pub(super) form: Form,
    /// The heap-free row's continuation (field `resume_rva`): the free's
    /// epilogue past the trap. `0` for the other forms.
    pub(super) resume: usize,
    /// The map-ask row's registry lookup and globals (fields `lookup_rva`,
    /// `registry_rva`, `registry_count_rva`) and its CPU-read stores (field
    /// `cpu_store_vtables`); zeros and empty for the other forms.
    pub(super) registry: [usize; 3],
    pub(super) stores: gpu::Stores,
    /// The map-ask row's stores whose texture bytes are released at their
    /// place (field `texture_release_vtables`).
    pub(super) texture_release: Vec<usize>,
    /// The map-ask row's stores whose class B the title's reads write whole
    /// (field `loaded_store_vtables`).
    pub(super) loaded_stores: Vec<usize>,
    /// The same stores by file type (fields `module_file_type_offset`,
    /// `cpu_store_file_types`, `facts_store_file_types`).
    pub(super) file_types: gpu::FileTypes,
    /// The page-map-mask row's immediate; `0` for the other forms.
    pub(super) mask: u64,
    /// The external-slot row's store facts (fields `store_vtable`,
    /// `first_id_offset`); `None` for the other forms.
    pub(super) external: Option<unwritten::Facts>,
}

pub(super) fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry
        .rva
        .and_then(|rva| usize::try_from(rva).ok())
        .ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let direct_call = bytes.len() == 5 && bytes[0] == 0xE8;
    let direct_jump = bytes.len() == 5 && bytes[0] == 0xE9;
    let heap_free_window = bytes.len() == 10 && bytes[..5] == HEAP_FREE_LEA && bytes[5] == 0xE8;
    // `REX.W (+B) B8+r imm64`: `mov r64, imm64`.
    let move_imm64 = bytes.len() == 10 && matches!(bytes[0], 0x48 | 0x49) && (0xB8..=0xBF).contains(&bytes[1]);
    if entry.seam != SEAM {
        return Err(BAD_ROW);
    }
    let form = match entry.fields.get("form").and_then(|field| field.as_str()) {
        Some("chunk-alloc") if direct_call => Form::ChunkAlloc,
        Some("slab-block-alloc") if direct_call => Form::SlabAlloc,
        Some("chunk-free") if direct_call => Form::ChunkFree,
        Some("slab-block-free") if direct_call => Form::SlabFree,
        Some("page-count-map-release") if direct_jump => Form::PageCountMap,
        Some("heap-free-unowned") if heap_free_window => Form::HeapFreeUnowned,
        Some("texture-dictionary-placed") if direct_call => Form::TexturesPlaced,
        Some("class-b-written") if direct_call => Form::ClassBWritten,
        Some("particles-placed") if direct_call => Form::ParticlesPlaced,
        Some("map-alloc") if direct_call => Form::MapAlloc,
        Some("page-map-mask") if move_imm64 => Form::PageMapMask,
        Some("unwritten-block-ask") if direct_call => Form::UnwrittenAsk,
        Some("external-slot") if direct_call => Form::ExternalSlot,
        _ => return Err(BAD_ROW),
    };
    let resume = match form {
        Form::HeapFreeUnowned => entry
            .fields
            .get("resume_rva")
            .and_then(|field| field.as_int())
            .and_then(|resume| usize::try_from(resume).ok())
            .filter(|&resume| resume > rva + bytes.len())
            .ok_or(BAD_ROW)?,
        _ => 0,
    };
    let rva_field = |name: &str| {
        entry.fields.get(name).and_then(|field| field.as_int()).and_then(|v| usize::try_from(v).ok()).filter(|&v| v != 0).ok_or(BAD_ROW)
    };
    let vtables = |name: &str| entry.fields.get(name).and_then(|f| f.as_str()).and_then(gpu::parse_vtables).ok_or(BAD_ROW);
    let (registry, stores, file_types) = match form {
        Form::MapAlloc => {
            let stores = gpu::Stores { cpu: vtables("cpu_store_vtables")?, facts: vtables("facts_store_vtables")? };
            let registry = [rva_field("lookup_rva")?, rva_field("registry_rva")?, rva_field("registry_count_rva")?];
            (registry, stores, file_types(entry)?)
        }
        _ => ([0; 3], gpu::Stores::default(), gpu::FileTypes::default()),
    };
    let texture_release = match form {
        Form::MapAlloc => vtables("texture_release_vtables")?,
        _ => Vec::new(),
    };
    let loaded_stores = match form {
        Form::MapAlloc => vtables("loaded_store_vtables")?,
        _ => Vec::new(),
    };
    let mask = match form {
        Form::PageMapMask => u64::from_le_bytes(bytes[2..10].try_into().map_err(|_| BAD_ROW)?),
        _ => 0,
    };
    let external = match form {
        Form::ExternalSlot => Some(unwritten::Facts { store_vtable: rva_field("store_vtable")?, first_id_offset: rva_field("first_id_offset")? }),
        _ => None,
    };
    Ok(Row {
        rva,
        bytes,
        form,
        resume,
        registry,
        stores,
        texture_release,
        loaded_stores,
        file_types,
        mask,
        external,
    })
}

/// The map-ask row's stores by file type.
fn file_types(entry: &SiteEntry) -> Result<gpu::FileTypes, Refusal> {
    let offset = entry.fields.get("module_file_type_offset").and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)?;
    let types = |name: &str| entry.fields.get(name).and_then(|f| f.as_str()).and_then(gpu::parse_file_types).ok_or(BAD_ROW);
    Ok(gpu::FileTypes { offset, cpu: types("cpu_store_file_types")?, facts: types("facts_store_file_types")? })
}

/// The listed stores by file type, from the compiled map-ask row: they say
/// what the conversion makes of a resource's class-B pieces.
pub fn store_file_types() -> Result<gpu::FileTypes, Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let mut rows = table.sites.iter().map(decode).filter(|r| !matches!(r, Ok(row) if row.form != Form::MapAlloc));
    match (rows.next(), rows.next()) {
        (Some(row), None) => row.map(|r| r.file_types),
        _ => Err(BAD_ROW),
    }
}

/// The target of a row's `call rel32`, relative to `at`'s base.
fn call_target(at: usize, bytes: &[u8]) -> Result<usize, Refusal> {
    let rel = bytes.get(1..5).and_then(|b| b.try_into().ok()).map(i32::from_le_bytes).ok_or(BAD_ROW)?;
    Ok((at + 5).wrapping_add_signed(rel as isize))
}

/// Exactly the expected number of rows of each form, and one callee for the
/// asks of unwritten blocks: the function whose slot take is hooked.
pub(super) fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let count = |form| rows.iter().filter(|row| row.form == form).count();
    let total: usize = FORMS.iter().map(|(_, n)| n).sum();
    let mut asks = rows.iter().filter(|row| row.form == Form::UnwrittenAsk).map(|row| call_target(row.rva, row.bytes));
    let first = asks.next();
    let one_callee = asks.all(|ask| Some(ask) == first);
    if one_callee && FORMS.iter().all(|&(form, n)| count(form) == n) && rows.len() == total {
        Ok(())
    } else {
        Err(BAD_ROW)
    }
}

fn detour_failed(_: DetourError) -> Refusal {
    PATCH_FAILED
}

fn hook(form: Form) -> usize {
    match form {
        Form::ChunkAlloc => chunk_alloc as *const () as usize,
        Form::SlabAlloc => slab_block_alloc as *const () as usize,
        Form::ChunkFree => chunk_free as *const () as usize,
        Form::SlabFree => slab_block_free as *const () as usize,
        Form::PageCountMap => page_count_map as *const () as usize,
        Form::HeapFreeUnowned => heap_free_unowned as *const () as usize,
        Form::TexturesPlaced => texture_dictionary_placed as *const () as usize,
        Form::ClassBWritten => class_b_written as *const () as usize,
        Form::ParticlesPlaced => super::particles_placed as *const () as usize,
        Form::MapAlloc => chunk_map_alloc as *const () as usize,
        Form::PageMapMask => 0,
        Form::UnwrittenAsk => super::unwritten_block_ask as *const () as usize,
        Form::ExternalSlot => super::external_slot_taken as *const () as usize,
    }
}

static MAP_ALLOC: AtomicUsize = AtomicUsize::new(0);

type MapAllocFn = extern "system" fn(usize, usize, usize) -> u8;

/// Resolves the record's store and runs the engine's own map ask with it as
/// the store of its chunk asks ([`gpu::with_store`]). A store that does not
/// resolve stops by name.
pub extern "system" fn chunk_map_alloc(manager: usize, map: usize, out: usize) -> u8 {
    // SAFETY: the streaming pass passes a live record's map.
    let (store, module) = unsafe { gpu::store_of(map) }.unwrap_or_else(|refusal| {
        enginehook_contract::refusal::stop_with(SEAM, refusal, &[("map", enginehook_contract::refusal::hex(map as u64))])
    });
    let original = MAP_ALLOC.load(Ordering::Acquire);
    // SAFETY: the engine function the verified row calls.
    let original = unsafe { std::mem::transmute::<usize, MapAllocFn>(original) };
    // SAFETY: the same live record and the module it just resolved to.
    let placement_only = unsafe { unwritten::is_unwritten(map, store, module) };
    unwritten::asking(placement_only, || gpu::with_store(store, || original(manager, map, out)))
}

/// The call of an engine function that ends every store place but the
/// TxdStore's: the console's cache write-back of class B for its GPU. No PC
/// meaning (no GPU reads the CPU cache), and a GPU chunk's token has no memory
/// to write back: nothing runs.
pub extern "system" fn class_b_written(_map: usize) {
    enginehook_telemetry::count!(super::B_WRITTEN);
}

/// The stub the heap-free row jumps to (position independent; entered by
/// `jmp` at the window's stack, `rsp % 16 == 0`, the free's 0x20 bytes of
/// shadow space at `rsp`, its return address at `rsp+0x48`, the pointer in
/// `rsi`):
///
/// ```text
///   lea  rcx, [rsp+20h]      ; the window's own first instruction
///   call [rip+release]       ; the window's own call (allocator-list release)
///   mov  rcx, rsi            ; the pointer no allocator owned
///   lea  rdx, [rsp+48h]      ; the free's return slot (its caller above)
///   call [rip+hook]          ; heap_free_unowned: returns, or stops by name
///   jmp  [rip+resume]        ; the free's epilogue past the trap
///   int3
///   release, hook, resume    ; absolute slots
/// ```
pub(super) fn heap_free_stub(release: usize, hook: usize, resume: usize) -> Vec<u8> {
    let mut code = Vec::with_capacity(56);
    code.extend_from_slice(&HEAP_FREE_LEA);
    code.extend_from_slice(&[0xFF, 0x15, 21, 0, 0, 0]); // 5..11 -> slot 32
    code.extend_from_slice(&[0x48, 0x89, 0xF1]); // 11..14
    code.extend_from_slice(&[0x48, 0x8D, 0x54, 0x24, 0x48]); // 14..19
    code.extend_from_slice(&[0xFF, 0x15, 15, 0, 0, 0]); // 19..25 -> slot 40
    code.extend_from_slice(&[0xFF, 0x25, 17, 0, 0, 0]); // 25..31 -> slot 48
    code.push(0xCC); // 31
    for slot in [release, hook, resume] {
        code.extend_from_slice(&(slot as u64).to_le_bytes());
    }
    code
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
            Form::PageCountMap => {
                // The tail jump is the last instruction of an engine function after its
                // epilogue: the hook is entered as the callee would be (`rcx` = the map) and
                // returns to its caller.
                replace(at, row.bytes, hook(row.form)).map_err(detour_failed)?;
            }
            Form::MapAlloc => {
                MAP_ALLOC.store(call_target(at, row.bytes)?, Ordering::Release);
                let [lookup, table, count] = row.registry;
                gpu::set_registry(gpu::Registry { lookup: image_base + lookup, table: image_base + table, count: image_base + count });
                gpu::set_stores(image_base, row.stores.clone());
                gpu::set_file_types(row.file_types.clone());
                gpu::set_texture_release(row.texture_release.clone());
                gpu::set_loaded(row.loaded_stores.clone());
                call_site(at, row.bytes.try_into().map_err(|_| BAD_ROW)?, hook(row.form)).map_err(detour_failed)?;
            }
            Form::HeapFreeUnowned => {
                // The window's call target, from its own rel32.
                let rel = i32::from_le_bytes(row.bytes[6..10].try_into().map_err(|_| BAD_ROW)?);
                let release = (at + row.bytes.len()).wrapping_add_signed(rel as isize);
                let stub = heap_free_stub(release, hook(row.form), image_base + row.resume);
                jump_stub(at, row.bytes, &stub).map_err(detour_failed)?;
            }
            _ => {
                match (row.form, row.external) {
                    (Form::UnwrittenAsk, _) => unwritten::set_ask(call_target(at, row.bytes)?),
                    (Form::ExternalSlot, Some(facts)) => unwritten::set_slot(call_target(at, row.bytes)?, image_base, facts),
                    _ => {}
                }
                call_site(
                    at,
                    row.bytes.try_into().map_err(|_| BAD_ROW)?,
                    hook(row.form),
                )
                .map_err(detour_failed)?;
            }
        }
        Ok(std::slice::from_raw_parts(at as *const u8, row.bytes.len()).to_vec())
    }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed)?;
    // The chunk probe (diagnostic build only) answers the other 30 stores'
    // calls and names the TxdStore's (store 0) by this table's row.
    #[cfg(feature = "chunk-probe")]
    {
        let txd = table
            .sites
            .iter()
            .map(decode)
            .find_map(|row| row.ok().filter(|row| row.form == Form::TexturesPlaced))
            .ok_or(BAD_ROW)?;
        super::probe_install::install(image_base, observed, image_base + txd.rva)?;
        // The forced load (`chunk-probe-all`): every store's assets, asked
        // through the engine's own request once gameplay begins.
        #[cfg(feature = "chunk-probe-all")]
        super::probe_all_install::install(image_base, observed)?;
    }
    Ok(())
}

/// [`install`] over a given table (the compiled-in one in the product).
pub fn install_table(
    table: &SiteTable,
    image_base: usize,
    observed: &ImageIdentity,
) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::every_row(table, observed, REFUSALS, decode)?;
    shape(&rows)?;
    // The chunk probe build answers the other 30 stores' write-back calls itself
    // (`probe_install`, the same call sites): these rows stay unpatched.
    #[cfg(feature = "chunk-probe")]
    let rows: Vec<Row<'_>> = rows.into_iter().filter(|row| !matches!(row.form, Form::ClassBWritten | Form::ParticlesPlaced)).collect();
    for row in &rows {
        // SAFETY: a caller-supplied loaded image; `decode` bounded each
        // row to the five or ten bytes of its form.
        let live = unsafe {
            std::slice::from_raw_parts((image_base + row.rva) as *const u8, row.bytes.len())
        };
        if live != row.bytes {
            return Err(BAD_BYTES);
        }
        if row.form == Form::PageMapMask {
            gpu::fits_page_map(row.mask)?;
        }
    }
    let mut done: Vec<(usize, &[u8], Vec<u8>)> = Vec::with_capacity(rows.len());
    for row in rows.iter().filter(|row| row.form != Form::PageMapMask) {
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

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("streamed-chunks", BAD_TABLE);
    };
    crate::audit::run(
        "streamed-chunks",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), row.form != Form::PageMapMask),
        |rows| shape(rows),
    )
}
