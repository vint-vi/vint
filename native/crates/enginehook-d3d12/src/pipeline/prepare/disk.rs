//! The PSO create's disk tier: where it lives and what invalidates it.
//!
//! [`install_disk_cache`] opens, once per process, under the cache root the
//! asset cache also uses:
//!
//! - `p2/`: the translated stages ([`super::super::stage::stage_store`]), keyed by the
//!   translator's content key. The set's name is the translator's fingerprint
//!   and the stage encoding ([`stage_identity`]): a changed translator fills a
//!   set of its own, which shares the DXIL that came out equal, and a return to
//!   the earlier one finds its stages; an unrelated rebuild keeps using it. The
//!   old ones stay until the player deletes them ([`super::old_sets`]).
//! - `pipelines/`: what says that the pipelines are prepared, per adapter,
//!   driver and build ([`super::marks`]), and the generation of the driver's own
//!   cache ([`super::epoch`]), which holds the compiled code for every build. No
//!   pipeline is kept here. The manifest names the folder's format only
//!   ([`library_identity`]).
//!   Beside the stages the logs of the pipelines ([`super::sessions`]): the
//!   pre-create list ([`super::precreate`]), kept across translator builds (a
//!   record names stage-store keys, console source and emit inputs, and the
//!   description, never translator output), and what was drawn with.
//! - `pso-list/`: the list of earlier versions, imported once.
//!
//! The boot opens the device first, then the stage store for the
//! precompile ([`super::precompile`]), then the book and the list at the
//! install; all before the title starts.
//!
//! Before the install, or on another device than the one it was opened for,
//! a create compiles as it always does: the tier only remembers results, it
//! never chooses between two answers.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use enginehook_cache::pipeline_logs::{Driver, Opened, Writer};
use enginehook_cache::{Adopted, Identity, adopt_kind, prepare_kind};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1, IDXGIDevice, IDXGIFactory4};
use windows::core::Interface;

use super::marks::Mark;
use super::precreate::known::Known;
use super::super::stage::stage_store::StageStore;
use crate::error::{hr, Error, Result, Step};

/// The shader store and the folder it was opened under. Opened once per
/// process, by the precompile ([`super::precompile`]) that runs before
/// [`install_disk_cache`]. Both
/// receive the same cache root; another root is a refusal, not a second store.
struct Shaders {
    root: PathBuf,
    store: StageStore,
}

static SHADERS: OnceLock<Shaders> = OnceLock::new();
/// What this process holds as prepared.
static MARK: OnceLock<Mark> = OnceLock::new();

fn refused(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Pipeline, shape }
}

/// Opens the disk tier for `device` under `root` (the cache folder the asset
/// cache uses), for a process that plays: its creates read the stages that are
/// stored, store what they translate and list what they make. No listed pipeline is made here
/// ([`walk_listed`]). Called once, after the shader stage and before the title
/// starts.
///
/// Refusals at [`Step::Pipeline`]: `pipeline-cache-installed` for a second
/// call, `pipeline-cache-io` when the cache folder cannot be
/// read, `pipeline-cache-root` when the precompile opened the shader store
/// under another folder. A damaged or stale cache is not a refusal: it is discarded and refilled.
pub fn install_disk_cache(device: &ID3D12Device, root: &Path) -> Result<()> {
    let (mark, tier) = open_tier(device, root, super::super::stage::stage_key::asked(), false)?;
    if let Some(Tier { listed, opened, .. }) = tier {
        super::sessions::play(&opened, &super::precreate::unmade::due(mark.path()).unwrap_or_default());
        super::precreate::list_derived(listed);
        super::used_first::start(device, opened.prepared);
    }
    Ok(())
}

/// The same for `enginehook prewarm`, and starts the walk that makes what is
/// listed. `limit` as [`super::precreate::start`]; `left_out`: the screen
/// effects the settings leave out, which a finished walk writes down
/// ([`super::preparation`]). Refusals as [`install_disk_cache`], and
/// `pipeline-prewarm-walk-thread` when Windows starts no thread.
pub fn walk_listed(device: &ID3D12Device, root: &Path, limit: Option<usize>, left_out: super::super::Effects) -> Result<super::prewarm::PipelineWalk> {
    let (mark, tier) = open_tier(device, root, left_out, true)?;
    let start = |Tier { listed, opened, writer }| super::precreate::start(device, mark, listed, limit, Known::of(opened.prepared, walk_tag()), writer);
    let walk = tier.map(start).transpose();
    Ok(super::prewarm::PipelineWalk::new(walk.map_err(|_| refused("pipeline-prewarm-walk-thread"))?))
}

/// The listed records, what the pipeline logs say, and their writer.
struct Tier {
    listed: Vec<super::precreate::list::Record>,
    opened: Opened,
    writer: &'static Writer,
}

/// The mark of this process, for a game that leaves `left_out` out, and the
/// records of the pre-create list with what the logs say; neither when the logs
/// could not be opened (logged). `prepares`: this process walks the list.
/// The process's book is made here.
fn open_tier(device: &ID3D12Device, root: &Path, left_out: super::super::Effects, prepares: bool) -> Result<(&'static Mark, Option<Tier>)> {
    if MARK.get().is_some() {
        return Err(refused("pipeline-cache-installed"));
    }
    // The native shader replacement table, decoded once before any create
    // (`shader-replacement-table-malformed` stops the boot here).
    super::super::stage::replace::load()?;
    shader_store(root)?;
    let dir = library_dir(root)?;
    let adapter = AdapterId::of(device)?;
    super::marks::note_driver(&dir, &adapter.stem(), adapter.tag()).map_err(|_| refused("pipeline-cache-io"))?;
    MARK.set(super::preparation::mark(&dir, &adapter, left_out)).map_err(|_| refused("pipeline-cache-installed"))?;
    let mark = MARK.get().ok_or_else(|| refused("pipeline-cache-installed"))?;
    let finished = mark.finished();
    tracing::info!(file = ?mark.path().file_name().unwrap_or_default(), finished, "pipeline: prepared pipelines");
    super::super::make::book::install(device);
    super::compiling::register_backlog();
    // The pre-create list outlives a translator change: its stage keys name
    // console sources, not translator output, so the next preparation is made
    // from it.
    let refused = finished.then(|| super::precreate::refused::Refused::open(mark.path(), mark.tag()));
    let driver = driver_of(&adapter);
    if prepares {
        compact_logs(root, &driver);
    }
    let Some((writer, mut opened)) = super::sessions::open(root, &driver) else { return Ok((mark, None)) };
    let listed = super::precreate::open_list(device, refused.as_ref(), prepares, root, writer, &mut opened);
    Ok((mark, listed.map(|listed| Tier { listed, opened, writer })))
}

/// Whose compiled code this process's prepared log speaks of. After
/// [`prepare_driver_cache`].
pub(in crate::pipeline) fn driver_of(adapter: &AdapterId) -> Driver {
    Driver {
        card: adapter.stem(),
        version: adapter.driver as u64,
        // Another flavour has no application name, and so another cache.
        generation: driver_cache_generation().filter(|_| crate::gpu_build::AGS).unwrap_or("none").to_owned(),
    }
}

/// Writes the pipeline logs anew without their dead records, when those are many.
/// Before this process opens them: a preparation has the program's one lock, so
/// no game writes them, and no player waits for it.
fn compact_logs(root: &Path, driver: &Driver) {
    match enginehook_cache::pipeline_logs::compact(&super::super::stage::stage_store::folder(root), Some(driver)) {
        Ok(0) => {}
        Ok(files) => tracing::info!(files, "pipeline: logs of the pipelines written anew without what no longer counts"),
        Err(refusal) => tracing::warn!(refusal = refusal.name(), "pipeline: logs of the pipelines not written anew; they go on as they are"),
    }
}

/// Something the finished walk vouched for could not be made: the mark goes, so
/// the next start prepares again instead of failing on the same pipeline.
pub(in crate::pipeline) fn not_prepared() {
    if let Some(mark) = MARK.get()
        && let Err(error) = mark.begin()
    {
        tracing::error!(%error, "pipeline: the mark of the preparation was not removed");
    }
}

/// Writes what the disk tier has not written yet. For shutdown; its threads
/// write on their own after a quiet period.
pub fn flush_disk_cache() -> Result<()> {
    super::precreate::flush();
    super::sessions::end();
    if let Some(shaders) = SHADERS.get() {
        shaders.store.flush().map_err(|_| refused("pipeline-cache-io"))?;
    }
    Ok(())
}

/// The version of the stored shaders: the first digits of their identity.
pub fn shaders_version() -> String {
    stage_identity().producer_version.chars().take(8).collect()
}

/// The identity the stage store is kept under: what a stored stage depends on, and nothing
/// else. A stage is the translator's output ([`super::super::stage::translator`]) in this
/// crate's record encoding ([`super::super::stage::stages`]), for one build flavour and one
/// choice of its passes ([`super::super::stage::savings`]). What `enginehook-shader-tuning`
/// does to single programs is in the names of their entries
/// ([`super::super::stage::own_rows`]). These sources are hashed without comments and layout
/// (`build_strip.rs`). A rebuild that changes neither keeps the store; the whole-image hash
/// made another store on every rebuild, so the boot re-translated every stage.
pub(in crate::pipeline) fn stage_identity() -> Identity {
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    h.update(env!("ENGINEHOOK_TRANSLATOR_SOURCE_HASH").as_bytes());
    h.update(crate::gpu_build::FLAVOUR.as_bytes());
    h.update(env!("ENGINEHOOK_STAGES_SOURCE_HASH").as_bytes());
    h.update(super::super::stage::savings::choice().as_bytes());
    identity_of(format!("{:032x}", h.digest128()))
}

/// The set of the store that holds this translator's stages: its identity.
pub(in crate::pipeline) fn stage_set() -> u128 {
    // The version is the hash's own 32 digits ([`stage_identity`]).
    u128::from_str_radix(&stage_identity().producer_version, 16).unwrap_or_default()
}

/// The identity the `pipelines` folder is kept under. It is the one of the
/// pipeline libraries earlier versions kept in it, so that the generation of the
/// driver's cache ([`super::epoch`]) stays the one they filled.
pub(in crate::pipeline) fn library_identity() -> Identity {
    identity_of("psolib-1/name-1".into())
}

/// Whether `have` is the identity the first builds kept the folder under (a
/// 32-digit hash of the translator and the root derivation): the same driver
/// cache.
fn earlier_library(have: &Identity) -> bool {
    let current = library_identity();
    have.image_hash == current.image_hash
        && have.producer == current.producer
        && have.producer_version.len() == 32
        && have.producer_version.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What a finished walk covered: the stages the listed
/// pipelines are made of, the rows of single programs among them, and the code
/// that derives their root signature.
/// With either changed the same list names other pipelines, so the walk runs
/// again ([`super::marks`]) and compiles them ahead of the title.
pub(in crate::pipeline) fn walk_key() -> String {
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    h.update(stage_identity().producer_version.as_bytes());
    h.update(super::super::stage::own_rows::id().as_bytes());
    h.update(env!("ENGINEHOOK_ROOT_SOURCE_HASH").as_bytes());
    format!("{:032x}", h.digest128())
}

/// [`walk_key`] as a number: the build a record of the pre-create list has its
/// driver key in ([`enginehook_cache::pipeline_logs::Prepared::key_of`]).
pub(in crate::pipeline) fn walk_tag() -> u64 {
    xxhash_rust::xxh3::xxh3_64(walk_key().as_bytes())
}

/// The pipelines' folder under `root`, an earlier build's adopted. The driver
/// cache keeps its name with it: the generation an earlier build derived from the old identity is
/// written down before the identity goes.
pub(in crate::pipeline) fn library_dir(root: &Path) -> Result<PathBuf> {
    let io = || refused("pipeline-cache-io");
    let seeded = std::cell::Cell::new(true);
    let dir = root.join("pipelines");
    let adopts = |have: &Identity| {
        earlier_library(have) && {
            seeded.set(super::epoch::seed(&dir, &have.producer_version[..8]));
            seeded.get()
        }
    };
    let adopted = adopt_kind(root, "pipelines", &library_identity(), &adopts).map_err(|_| io())?;
    if !seeded.get() {
        return Err(io());
    }
    if let Adopted::From(_) = adopted {
        tracing::info!("pipeline: folder of an earlier build kept, and its driver cache with it");
    }
    prepare_kind(root, "pipelines", &library_identity()).map_err(|_| io())
}

/// The generation of the driver's own shader cache, once
/// [`prepare_driver_cache`] read it.
static GENERATION: Mutex<Option<&'static str>> = Mutex::new(None);

fn generation() -> std::sync::MutexGuard<'static, Option<&'static str>> {
    GENERATION.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Settles, before the device is made, the generation of the driver's own cache
/// for the folder `root` ([`driver_cache_generation`]: the AGS application name
/// is given at device creation). A new generation, which compiles every pipeline
/// again, is started here when an adapter's driver is another one than last time
/// (they compile again anyway) and when the user asks (`fresh_driver_cache`: `enginehook
/// prewarm --fresh-driver-cache`); a walk starts one too ([`reread_driver_cache`]).
///
/// The standard flavour's device has no application name to change, so there
/// the user's request is refused.
///
/// Refusals at [`Step::Pipeline`]: `pipeline-cache-io`,
/// `fresh-driver-cache-needs-amd`; the DXGI steps.
pub fn prepare_driver_cache(root: &Path, fresh_driver_cache: bool) -> Result<()> {
    if generation().is_some() {
        return Ok(());
    }
    if fresh_driver_cache && !crate::gpu_build::AGS {
        return Err(refused("fresh-driver-cache-needs-amd"));
    }
    let dir = library_dir(root)?;
    let io = |_| refused("pipeline-cache-io");
    let updated = other_driver(&dir)?;
    let fresh = if fresh_driver_cache {
        Some(super::epoch::Fresh::Asked)
    } else {
        (!updated.is_empty()).then_some(super::epoch::Fresh::OtherDriver)
    };
    let begun = super::epoch::begin(&dir, fresh).map_err(io)?;
    *generation() = Some(begun.leak());
    // Only once the new generation is written: one per update.
    for adapter in updated {
        super::marks::note_driver(&dir, &adapter.stem(), adapter.tag()).map_err(io)?;
    }
    Ok(())
}

/// Reads the generation under `root` again: the preparation that ran as a child of
/// this process may have started a new one ([`super::epoch::Fresh::Outlived`]).
/// Call it before the device is made.
///
/// Refusal at [`Step::Pipeline`]: `pipeline-cache-io`.
pub fn reread_driver_cache(root: &Path) -> Result<()> {
    let dir = library_dir(root)?;
    let now = super::epoch::read(&dir).map_err(|_| refused("pipeline-cache-io"))?;
    let mut generation = generation();
    if let Some(now) = now
        && generation.is_some_and(|had| had != now)
    {
        tracing::info!(generation = %now, "pipeline: the preparation started a new driver cache generation");
        *generation = Some(now.leak());
    }
    drop(generation);
    // What the child filled: a reset before the next start is then seen.
    if let Some(files) = super::driver_held::Files::now() {
        files.note(&dir);
    }
    Ok(())
}

/// The adapters of this machine that last used the cache in `dir` under another
/// driver ([`super::marks::other_driver`]). Asked before the device is made, so
/// the driver version comes from DXGI.
fn other_driver(dir: &Path) -> Result<Vec<AdapterId>> {
    let mut other = Vec::new();
    for adapter in AdapterId::present()? {
        if super::marks::other_driver(dir, &adapter.stem(), adapter.tag()).map_err(|_| refused("pipeline-cache-io"))? {
            other.push(adapter);
        }
    }
    Ok(other)
}

/// The generation of the driver's own shader cache: 8 hex digits that change
/// only for the reasons of [`super::epoch::Fresh`], and the
/// AGS application name (and with it the driver's cache files) with them.
/// `None` before [`prepare_driver_cache`].
pub fn driver_cache_generation() -> Option<&'static str> {
    *generation()
}

/// Merges the extra pre-create lists beside the main one under `root`
/// ([`super::precreate::merge`]); `enginehook prewarm` runs it before the walk.
pub(in crate::pipeline) fn merge_extra_lists(root: &Path, shipped: Option<&super::precreate::shipped::ShippedList>) -> std::io::Result<super::precreate::merge::Merged> {
    super::precreate::merge_extra_lists(root, shipped)
}

pub(in crate::pipeline) fn identity_of(producer_version: String) -> Identity {
    Identity {
        image_hash: "content-keyed".into(),
        producer: "enginehook-d3d12/pipeline".into(),
        producer_version,
    }
}

/// Opens this translator's set of the shader store under `root` (another
/// build's stays beside it) with its immediate sampler slots booked.
pub(in crate::pipeline) fn open_shaders(root: &Path) -> Result<StageStore> {
    let store = StageStore::open(root, stage_set()).map_err(|_| refused("pipeline-cache-io"))?;
    super::old_sets::note_device(root);
    Ok(store)
}

/// The process shader store under `root`, opened on first use.
pub(in crate::pipeline) fn shader_store(root: &Path) -> Result<&'static StageStore> {
    static OPEN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = OPEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let store = match SHADERS.get() {
        Some(store) => store,
        None => {
            let store = open_shaders(root)?;
            let shaders = SHADERS.get_or_init(|| Shaders { root: root.to_owned(), store });
            shaders.store.flush_at_stop("shaders");
            shaders
        }
    };
    if store.root != root {
        return Err(refused("pipeline-cache-root"));
    }
    Ok(&store.store)
}

/// The shader store, once opened.
pub(in crate::pipeline) fn shaders() -> Option<&'static StageStore> {
    SHADERS.get().map(|s| &s.store)
}

/// The adapter a device runs on, without its LUID (which changes per boot).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct AdapterId {
    pub(in crate::pipeline) vendor: u32,
    pub(in crate::pipeline) device: u32,
    pub(in crate::pipeline) subsys: u32,
    pub(in crate::pipeline) revision: u32,
    pub(in crate::pipeline) driver: i64,
}

impl AdapterId {
    pub(in crate::pipeline) fn of(device: &ID3D12Device) -> Result<Self> {
        // SAFETY: `device` is live; the factory and adapter are owned locals.
        let luid = unsafe { device.GetAdapterLuid() };
        let factory: IDXGIFactory4 =
            hr(Step::DxgiFactory, unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) })?;
        let adapter: IDXGIAdapter1 = hr(Step::AdapterSelection, unsafe { factory.EnumAdapterByLuid(luid) })?;
        Self::of_adapter(&adapter)
    }

    /// Every adapter of the machine that names a driver version.
    fn present() -> Result<Vec<Self>> {
        // SAFETY: the factory is an owned local.
        let factory: IDXGIFactory4 = hr(Step::DxgiFactory, unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) })?;
        // SAFETY: as above; the enumeration ends at the first missing index.
        Ok((0..).map_while(|at| unsafe { factory.EnumAdapters1(at) }.ok()).filter_map(|a| Self::of_adapter(&a).ok()).collect())
    }

    /// The adapter a device for `request` is made on, without that device.
    pub(in crate::pipeline) fn chosen(request: crate::device::AdapterRequest) -> Result<Self> {
        Self::of_adapter(&crate::device::chosen_adapter(request)?)
    }

    fn of_adapter(adapter: &IDXGIAdapter1) -> Result<Self> {
        // SAFETY: `adapter` is live; the answers are plain data.
        let desc = hr(Step::AdapterDescription, unsafe { adapter.GetDesc1() })?;
        let driver = hr(Step::AdapterDescription, unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) })?;
        Ok(Self {
            vendor: desc.VendorId,
            device: desc.DeviceId,
            subsys: desc.SubSysId,
            revision: desc.Revision,
            driver,
        })
    }

    /// This adapter's part of its files' names ([`super::marks`]), whatever the
    /// driver.
    pub(in crate::pipeline) fn stem(&self) -> String {
        format!("{:04x}-{:04x}-{:08x}-{:02x}", self.vendor, self.device, self.subsys, self.revision)
    }

    /// What a mark is valid for: adapter and driver.
    pub(in crate::pipeline) fn tag(&self) -> u64 {
        let mut b = [0u8; 24];
        b[0..4].copy_from_slice(&self.vendor.to_le_bytes());
        b[4..8].copy_from_slice(&self.device.to_le_bytes());
        b[8..12].copy_from_slice(&self.subsys.to_le_bytes());
        b[12..16].copy_from_slice(&self.revision.to_le_bytes());
        b[16..24].copy_from_slice(&self.driver.to_le_bytes());
        xxhash_rust::xxh3::xxh3_64(&b)
    }
}

/// The PCI vendor and device ids of the card `device` runs on.
pub(crate) fn adapter_ids(device: &ID3D12Device) -> Option<(u32, u32)> {
    AdapterId::of(device).ok().map(|id| (id.vendor, id.device))
}

#[cfg(test)]
#[path = "tests/disk_identity.rs"]
mod identity_tests;
