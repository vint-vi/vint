//! Rows and installation of the chunk probe's forced load (diagnostic build
//! only, feature `chunk-probe-all`): `sites/chunk-probe-all.toml` decoded
//! once into a [`Plan`] (call targets recomputed from each row's own rel32,
//! the engine's request pair and release mask read from the row's bytes),
//! every row checked against the loaded image, then the streaming update's
//! call redirected to `probe_all_run::update`. No partial install.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::call_site;
use enginehook_seam::call_target;
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};

use super::probe_all_run;

/// The seam name of the forced load's rows.
pub const SEAM: &str = "diagnostics/chunk-probe-all";
/// The rows, compiled in only in the forced-load build.
pub(super) const ROWS: &str = include_str!("../../sites/chunk-probe-all.toml");

const BAD_TABLE: Refusal = Refusal::new("chunk-probe-all-site-table");
const BAD_IMAGE: Refusal = Refusal::new("chunk-probe-all-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("chunk-probe-all-site-row");
const MISSING_ROW: Refusal = Refusal::new("chunk-probe-all-missing-row");
const BAD_BYTES: Refusal = Refusal::new("chunk-probe-all-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("chunk-probe-all-patch-failed");

/// The module layout (row `module_pool_layout`): field offsets in a module.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    /// `u32` base index of the module's handles.
    pub base: usize,
    /// Pool pointer (0: no pool).
    pub pool: usize,
    /// `u32` slot count.
    pub count: usize,
    /// Occupancy bitmap pointer (bit `slot`).
    pub bitmap: usize,
    /// The place's vtable slot, in bytes.
    pub place_slot: usize,
    /// Bytes per registry entry (module pointer at `+0`).
    pub entry_stride: usize,
}

/// Everything the driver needs, as RVAs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The patched call of the streaming update and its bytes.
    pub update_site: usize,
    pub update_bytes: [u8; 5],
    /// The streaming update the hook runs after its step.
    pub update: usize,
    pub make_handle: usize,
    pub request: usize,
    /// The engine's request pair (row `request_call`).
    pub category: u16,
    pub flags: u32,
    pub clear_flags: usize,
    /// The flag the engine clears before its remove (row `clear_flags_call`).
    pub mask: u8,
    pub remove: usize,
    pub requested: usize,
    pub loaded: usize,
    /// The `u16` module count and the entry array pointer of the registry.
    pub registry_count: usize,
    pub registry_array: usize,
    pub layout: Layout,
    /// Loading-screen contexts whose end is gameplay.
    pub gameplay_after: (u32, u32),
    /// The return address of the streamer's call of a place.
    pub place_return: usize,
    /// `(place RVA, store)`: a module whose slot-3 target is the RVA is the
    /// store's.
    pub stores: Vec<(usize, u8)>,
}

fn int(entry: &SiteEntry, key: &str) -> Result<usize, Refusal> {
    entry
        .fields
        .get(key)
        .and_then(|field| field.as_int())
        .and_then(|value| usize::try_from(value).ok())
        .ok_or(BAD_ROW)
}

fn call(rva: usize, bytes: &[u8]) -> Result<usize, Refusal> {
    call_target(rva, bytes).ok_or(BAD_ROW)
}

/// A `rip`-relative load (`prefix`, then disp32, 7 bytes): its target RVA.
fn rip_load(rva: usize, bytes: &[u8], prefix: [u8; 3]) -> Result<usize, Refusal> {
    let [a, b, c, d0, d1, d2, d3] = bytes else { return Err(BAD_ROW) };
    if [*a, *b, *c] != prefix {
        return Err(BAD_ROW);
    }
    let disp = i64::from(i32::from_le_bytes([*d0, *d1, *d2, *d3]));
    usize::try_from(i64::try_from(rva + 7).map_err(|_| BAD_ROW)? + disp).map_err(|_| BAD_ROW)
}

/// Decodes the table into a plan; every form exactly once, stores at least
/// once.
pub fn decode(table: &SiteTable) -> Result<Plan, Refusal> {
    let mut plan = Plan::default();
    let mut seen = std::collections::BTreeSet::new();
    for entry in &table.sites {
        entry.verify().map_err(|_| BAD_ROW)?;
        if entry.seam != SEAM {
            return Err(BAD_ROW);
        }
        let form = entry.fields.get("form").and_then(|field| field.as_str()).ok_or(BAD_ROW)?;
        let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
        let bytes = &entry.bytes[..];
        if form != "store-module" && !seen.insert(form.to_owned()) {
            return Err(BAD_ROW);
        }
        match form {
            "update-call" => {
                plan.update_site = rva;
                plan.update_bytes = bytes.try_into().map_err(|_| BAD_ROW)?;
                plan.update = call(rva, bytes)?;
                let min = u32::try_from(int(entry, "gameplay_after_min")?).map_err(|_| BAD_ROW)?;
                let max = u32::try_from(int(entry, "gameplay_after_max")?).map_err(|_| BAD_ROW)?;
                plan.gameplay_after = (min, max);
            }
            "make-handle-call" => plan.make_handle = call(rva, bytes)?,
            "remove-call" => plan.remove = call(rva, bytes)?,
            "requested-call" => plan.requested = call(rva, bytes)?,
            "loaded-call" => plan.loaded = call(rva, bytes)?,
            "request-call" => {
                // mov dx, imm16; mov r8d, imm32; call rel32
                let [0x66, 0xBA, c0, c1, 0x41, 0xB8, f0, f1, f2, f3, call_bytes @ ..] = bytes else {
                    return Err(BAD_ROW);
                };
                plan.category = u16::from_le_bytes([*c0, *c1]);
                plan.flags = u32::from_le_bytes([*f0, *f1, *f2, *f3]);
                plan.request = call(rva + 10, call_bytes)?;
            }
            "clear-flags-call" => {
                // mov edx, imm32; call rel32
                let [0xBA, m0, m1, m2, m3, call_bytes @ ..] = bytes else { return Err(BAD_ROW) };
                plan.mask = u8::try_from(u32::from_le_bytes([*m0, *m1, *m2, *m3])).map_err(|_| BAD_ROW)?;
                plan.clear_flags = call(rva + 5, call_bytes)?;
            }
            "place-call" => {
                // ...; call qword ptr [rax+18h]
                let [.., 0xFF, 0x50, slot] = bytes else { return Err(BAD_ROW) };
                if usize::from(*slot) != 0x18 {
                    return Err(BAD_ROW);
                }
                plan.place_return = rva + bytes.len();
            }
            "registry-count" => plan.registry_count = rip_load(rva, bytes, [0x0F, 0xB7, 0x15])?,
            "registry-array" => plan.registry_array = rip_load(rva, bytes, [0x48, 0x8B, 0x0D])?,
            "module-layout" => {
                plan.layout = Layout {
                    base: int(entry, "base")?,
                    pool: int(entry, "pool")?,
                    count: int(entry, "count")?,
                    bitmap: int(entry, "bitmap")?,
                    place_slot: int(entry, "place_slot")?,
                    entry_stride: int(entry, "entry_stride")?,
                };
            }
            "store-module" => {
                let store = u8::try_from(int(entry, "store")?).map_err(|_| BAD_ROW)?;
                if usize::from(store) >= super::probe::STORES {
                    return Err(BAD_ROW);
                }
                plan.stores.push((rva, store));
            }
            _ => return Err(BAD_ROW),
        }
    }
    const FORMS: usize = 11;
    if seen.len() != FORMS || plan.stores.is_empty() || plan.layout.entry_stride == 0 {
        return Err(MISSING_ROW);
    }
    Ok(plan)
}

/// Installs the forced load on the image at `image_base`.
pub(super) fn install(image_base: usize, observed: &ImageIdentity) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    table.verify_image(observed).map_err(|_| BAD_IMAGE)?;
    let plan = decode(&table)?;
    for entry in &table.sites {
        let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
        // SAFETY: the loaded image; `verify` bounded the window to 64 bytes.
        let live = unsafe { std::slice::from_raw_parts((image_base + rva) as *const u8, entry.bytes.len()) };
        if live != &entry.bytes[..] {
            return Err(BAD_BYTES);
        }
    }
    let at = image_base + plan.update_site;
    let update_bytes = plan.update_bytes;
    super::probe_readers::set_place_return(image_base + plan.place_return);
    probe_all_run::arm(image_base, plan);
    // SAFETY: the bytes were just compared with the image and the title has
    // not started (the patch writers refuse otherwise).
    unsafe { call_site(at, &update_bytes, probe_all_run::update as *const () as usize) }.map_err(|_| PATCH_FAILED)?;
    tracing::warn!(
        target: "enginehook::chunk_probe",
        "chunk probe forced load armed: every store's assets are asked once gameplay begins"
    );
    Ok(())
}
