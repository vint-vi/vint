//! Host pipelines are made by workers, from the start on: every pipeline
//! the list of an earlier run names ([`listed`], `super::created`) and
//! every one the title creates is queued at once, and the title is kept at
//! its menu until the queue is empty ([`holding_input`]), with the count
//! across the top of the picture ([`progress`]). Translating a shader and
//! the host driver's compile take from milliseconds to seconds each, and
//! the title draws with any of its 84,000 pipelines with no word before:
//! made at the first draw, each held the title's thread for its making
//! (one run: 1,050 first uses in 19 minutes of driving, 809 made by
//! title threads).
//!
//! A draw or dispatch whose pipeline is still not made (a first run has no
//! list, and the title creates its second batch 23 s before its world)
//! asks for it ahead of the queue and waits ([`ready`]).
//!
//! A graphics pipeline made before any draw asked for it is released as
//! soon as it is made ([`Pending::make`]): what its making leaves is its
//! cached blob on disk (`super::blobs`), compiled if the host had none or
//! refused the one it had, and the first draw with it makes it again from
//! that blob, in milliseconds, on the thread that asks ([`claim`]). Kept
//! alive, each of the 95,000 held its own cache of the driver's code and
//! its SPIR-V in the host's memory for the whole run (11.7 GB resident in
//! one run, the size of the blobs on disk), for the few thousand a
//! session draws with.
//!
//! A compute pipeline is kept from its making on, as the title holds its
//! own: it creates each of its few thousand before its world. They are the
//! slowest to make again from a blob, a thread that dispatches with one not
//! made makes it itself, and a dispatch dropped meanwhile loses what later
//! passes and frames read ([`Pending::lasting`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::Shader;
use super::host::{GraphicsState, HostPipeline};
use super::learned;
use super::variants::Variants;

/// Previously drawn graphics PSOs stay live on the next startup.
static PREWARMING: AtomicBool = AtomicBool::new(false);
static DRAWN_COMMIT_LOW: AtomicBool = AtomicBool::new(false);
static DRAWN_COMMIT_WARNED: AtomicBool = AtomicBool::new(false);
const DRAWN_LOW_COMMIT_HEADROOM_BYTES: u64 = 4 << 30;
const DRAWN_COMMIT_CHECK_STRIDE: u64 = 64;

#[repr(C)]
struct MemoryStatusEx {
    dw_length: u32,
    dw_memory_load: u32,
    ull_total_phys: u64,
    ull_avail_phys: u64,
    ull_total_page_file: u64,
    ull_avail_page_file: u64,
    ull_total_virtual: u64,
    ull_avail_virtual: u64,
    ull_avail_extended_virtual: u64,
}

fn system_commit() -> Option<(u64, u64)> {
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }
    let mut mem: MemoryStatusEx = unsafe { std::mem::zeroed() };
    mem.dw_length = size_of::<MemoryStatusEx>() as u32;
    // SAFETY: initialized MEMORYSTATUSEX with its required structure size.
    (unsafe { GlobalMemoryStatusEx(&mut mem) } != 0).then_some((
        mem.ull_total_page_file
            .saturating_sub(mem.ull_avail_page_file),
        mem.ull_total_page_file,
    ))
}

fn drawn_commit_headroom_low(headroom: u64) -> bool {
    headroom < DRAWN_LOW_COMMIT_HEADROOM_BYTES
}

fn refresh_drawn_commit_guard() {
    if DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
        return;
    }
    if let Some((used, limit)) = system_commit()
        && drawn_commit_headroom_low(limit.saturating_sub(used))
    {
        DRAWN_COMMIT_LOW.store(true, Ordering::Relaxed);
        if !DRAWN_COMMIT_WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                used_mib = used >> 20,
                limit_mib = limit >> 20,
                headroom_mib = limit.saturating_sub(used) >> 20,
                floor_mib = DRAWN_LOW_COMMIT_HEADROOM_BYTES >> 20,
                "pipelines: Windows commit headroom fell below 4 GiB. Pausing extra compute, drawn-pipeline and quad mask variant retention to avoid OOM"
            );
        }
    }
}

fn default_on(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no"
        )
    })
}

fn keep_drawn_pipelines_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        preload() && default_on(std::env::var("VINT_KEEP_DRAWN_PIPELINES").ok().as_deref())
    })
}

/// One immutable snapshot for racing live creations and the list scanner.
/// The text files were written sequentially. If a run ended between them,
/// any surviving first-use record identifies a graphics state exactly.
struct Usage {
    used: HashSet<String>,
    drawn: HashSet<String>,
    hot: Vec<String>,
}

impl Usage {
    fn graphics(&self, key: &str) -> bool {
        self.drawn.contains(key) || self.used.contains(key)
    }

    fn mask(&self, parent: &str) -> bool {
        if self.drawn.is_empty() && self.used.is_empty() {
            return false;
        }
        self.graphics(&quad_digest(parent).to_hex()[..32])
    }
}

fn usage() -> &'static Usage {
    static USAGE: OnceLock<Usage> = OnceLock::new();
    USAGE.get_or_init(|| {
        refresh_drawn_commit_guard();
        let used = super::created::used();
        let mut drawn = super::created::drawn();
        let hot = super::created::hots_ordered();
        tracing::info!(
            used = used.len(),
            drawn = drawn.len(),
            hot = hot.len(),
            "pipelines: previous use records for compute selection and graphics retention"
        );
        drawn.extend(hot.iter().cloned());
        Usage { used, drawn, hot }
    })
}

fn keep_drawn_pipeline(key: &str) -> bool {
    keep_drawn_pipelines_enabled()
        && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
        && usage().graphics(key)
}

fn learned_compute(key: &str) -> bool {
    preload()
        && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
        && (learned::previous().compute(key) || super::predictive::promote(key))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColdDriver {
    Off,
    Drawn,
    All,
}

fn parse_cold_driver(value: Option<&str>) -> ColdDriver {
    match value.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("0" | "off" | "false" | "no") => ColdDriver::Off,
        Some("all") => ColdDriver::All,
        _ => ColdDriver::Drawn,
    }
}

fn cold_driver_mode() -> ColdDriver {
    static MODE: OnceLock<ColdDriver> = OnceLock::new();
    *MODE.get_or_init(|| parse_cold_driver(std::env::var("VINT_PRELOAD_COLD").ok().as_deref()))
}

fn warms_driver_for(
    mode: ColdDriver,
    compute: bool,
    maybe_cold: bool,
    drawn: impl FnOnce() -> bool,
) -> bool {
    !compute
        && maybe_cold
        && match mode {
            ColdDriver::Off => false,
            ColdDriver::All => true,
            ColdDriver::Drawn => drawn(),
        }
}

fn warms_driver(compute: bool, key: &str) -> bool {
    let mode = cold_driver_mode();
    warms_driver_for(
        mode,
        compute,
        mode != ColdDriver::Off && super::blobs::driver_cache_maybe_cold(),
        || usage().graphics(key),
    )
}

const DEFAULT_HOT_MAX: usize = 4096;
fn parse_hot_max(raw: Option<&str>) -> usize {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return DEFAULT_HOT_MAX;
    };
    match raw.to_ascii_lowercase().as_str() {
        "0" | "off" | "false" => 0,
        "all" | "max" | "unlimited" => usize::MAX,
        other => other.parse::<usize>().unwrap_or(DEFAULT_HOT_MAX),
    }
}

fn hot_max() -> usize {
    static MAX: OnceLock<usize> = OnceLock::new();
    *MAX.get_or_init(|| {
        let max = parse_hot_max(std::env::var("VINT_PRELOAD_HOT_MAX").ok().as_deref());
        tracing::info!(
            hot_max = max,
            "pipelines: hot-PSO resident preload cap (VINT_PRELOAD_HOT_MAX)"
        );
        max
    })
}

fn preload_resident_enabled() -> bool {
    if PREWARMING.load(Ordering::Relaxed) {
        return false;
    }
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        !std::env::var("VINT_PRELOAD_RESIDENT").is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "off" | "false"
            )
        })
    })
}

/// What a host pipeline is made from, and the host pipeline once made.
pub(crate) struct Pending {
    shaders: Vec<Arc<Shader>>,
    /// The quad mask variant of another pipeline's ([`Pending::quad_of`]): the
    /// driver compiles its pixel program as another program.
    quad: bool,
    pub(crate) graphics: Option<Box<GraphicsState>>,
    queue_state: AtomicU8,
    made: OnceLock<Option<Variants>>,
    /// What identifies it across runs (shader containers and state).
    key: String,
    /// The first frame in which a draw or dispatch requested this pipeline.
    asked: AtomicU64,
    /// It was made with nothing asking for it and released
    /// ([`Pending::make`]): the title's creation of it queues it no more
    /// ([`queue`]), the first draw or dispatch with it does.
    warmed: AtomicBool,
    /// A compute pipeline normally loaded at first dispatch. A successful
    /// expensive use can promote it while commit headroom permits.
    lazy: AtomicBool,
    /// Draws and dispatches dropped while it was being made: how many, the
    /// first and the last frame ([`note_dropped`]).
    #[cfg(feature = "diagnostics")]
    dropped: Mutex<Option<(u64, u64, u64)>>,
    /// A budgeted wait already dropped a draw or dispatch with this
    /// pipeline: never budget-drop it again (`ready` waits in full), so a
    /// one-time draw unknown to [`Pending::lasting`] can only be lost once
    /// per pipeline, not forever (#335).
    dropped_once: AtomicBool,
    /// When a budgeted wait first dropped a draw with it ([`may_drop`]'s window starts there).
    dropped_since: OnceLock<Instant>,
    /// The quad mask variant of this one's pipeline ([`Pending::quad_of`]),
    /// made with its graphics state.
    base: Option<Arc<Pending>>,
    /// Marked from the previous run's first-draw-ordered hot list.
    preload_resident: AtomicBool,
    family_pick: AtomicBool,
    expedited: AtomicBool,
    learned: learned::Candidate,
}

// SAFETY: D3D12 objects are free-threaded; the graphics state (whose input
// elements point into its own names) is only read after creation.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

impl Pending {
    pub(crate) fn new(shaders: Vec<Arc<Shader>>, graphics: Option<Box<GraphicsState>>) -> Pending {
        let key = key_of(
            shaders.iter().map(|s| (s.stage, s.hash.as_str())),
            graphics.as_deref(),
        );
        Pending {
            shaders,
            graphics,
            queue_state: AtomicU8::new(NOT_QUEUED),
            made: OnceLock::new(),
            key,
            asked: AtomicU64::new(u64::MAX),
            warmed: AtomicBool::new(false),
            lazy: AtomicBool::new(false),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            dropped_once: AtomicBool::new(false),
            dropped_since: OnceLock::new(),
            base: None,
            preload_resident: AtomicBool::new(false),
            family_pick: AtomicBool::new(false),
            expedited: AtomicBool::new(false),
            learned: learned::Candidate::default(),
            quad: false,
        }
    }

    /// Each of its shaders as the host driver compiles it: a quad mask
    /// variant's pixel program is another program than its base's.
    fn stage_keys(&self) -> impl Iterator<Item = usize> + '_ {
        let quad = self.quad;
        self.shaders
            .iter()
            .map(move |s| Arc::as_ptr(s) as usize | usize::from(quad && s.stage == "pixel"))
    }

    /// What the quad mask variant of `base`'s host pipeline is made from
    /// (`super::quad_pipeline`): the same shaders and graphics state, and a key
    /// of its own.
    pub(crate) fn quad_of(base: &Arc<Pending>) -> Pending {
        Pending {
            shaders: base.shaders.clone(),
            quad: true,
            graphics: None,
            queue_state: AtomicU8::new(NOT_QUEUED),
            made: OnceLock::new(),
            key: quad_key(&base.key),
            asked: AtomicU64::new(u64::MAX),
            warmed: AtomicBool::new(false),
            lazy: AtomicBool::new(false),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            dropped_once: AtomicBool::new(false),
            dropped_since: OnceLock::new(),
            base: Some(base.clone()),
            preload_resident: AtomicBool::new(false),
            family_pick: AtomicBool::new(false),
            expedited: AtomicBool::new(false),
            learned: learned::Candidate::default(),
        }
    }

    /// What identifies it across runs ([`key_of`]).
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    fn note_learned(&self) {
        if let Some(parent) = &self.base {
            super::created::note_learned(true, &parent.key);
        } else if self.computes() {
            super::created::note_learned(false, &self.key);
        }
    }

    /// Snapshot only. Never trigger or wait for creation to explain a missed draw.
    pub(crate) fn audit_state(&self) -> u64 {
        match self.made.get() {
            Some(Some(_)) => 1,
            None => 2,
            Some(None) if left_out(&self.shaders).is_some() => 5,
            Some(None)
                if self
                    .shaders
                    .iter()
                    .any(|s| matches!(s.translated.get(), Some(None))) =>
            {
                4
            }
            Some(None) => 3,
        }
    }

    /// Makes the host pipeline, and keeps it if it is a compute pipeline,
    /// if a draw has asked for it or if it cannot be made (which is kept
    /// as the answer); a graphics pipeline nothing has asked for is
    /// released, its blob on disk, and stands as not queued again. That
    /// choice is made under the queue's lock, where a first ask queues it
    /// ([`start`]): an ask before the choice is seen by it, and one after
    /// finds the pipeline not queued.
    fn make(&self) {
        #[cfg(feature = "bench")]
        let _make = trace_pipeline(self, "compile");
        if self.made.get().is_some() {
            return;
        }
        if let Some(why) = left_out(&self.shaders) {
            tracing::info!(pipeline = %self.key, reason = why, "pipeline: left out");
            let _ = self.made.set(None);
            let (lock, done) = &DONE;
            let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
            done.notify_all();
            return;
        }
        let host = || match &self.base {
            None => HostPipeline::new(&self.shaders, self.graphics.as_deref(), false),
            Some(base) => {
                let made = HostPipeline::new(&self.shaders, base.graphics.as_deref(), true);
                if let Some(p) = &made {
                    tracing::debug!(shaders = ?self.shaders, pixel_stage_added = p.quad_stage, "quad mask variant: made");
                    #[cfg(feature = "diagnostics")]
                    crate::draw::quad_variant_made(p.quad_stage);
                }
                made
            }
        };
        // A graphics pipeline nothing has asked for is made only for its
        // blob (released below), so not at all when its blob is there
        // already (`super::blobs::unless_on_disk`): at a start after the
        // first, the listed ones were all read and created from their blobs
        // and released again, 102,687 in 43 to 47 s of the menu's hold
        // (two runs: 17 GB of blobs read). A draw asking for it
        // since makes it now; one asking later finds it released.
        let prewarming = PREWARMING.load(Ordering::Relaxed);
        let computes = self.computes();
        let lazy = computes && self.lazy.load(Ordering::Relaxed);
        // The scan can enqueue thousands of jobs before the workers catch
        // up. Check headroom again when actually retaining an extra PSO.
        let promoted = lazy && learned_compute(&self.key);
        let defer_compute = lazy && !promoted;
        let keep_drawn = !prewarming && !computes && keep_drawn_pipeline(&self.key);
        let hot = !prewarming
            && !computes
            && self.preload_resident.load(Ordering::Relaxed)
            && preload_resident_enabled()
            && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
        let keep_quad = !prewarming
            && !computes
            && self.base.is_some()
            && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed);
        let keep_resident =
            !prewarming && ((computes && !defer_compute) || keep_drawn || keep_quad || hot);
        let for_driver = !prewarming && !keep_resident && warms_driver(computes, &self.key);
        let warming = (!keep_resident && (defer_compute || !computes))
            && self.asked.load(Ordering::Relaxed) == u64::MAX
            && !for_driver
            && !self.warm_material_companions();
        let track =
            (computes || self.quad).then(|| (super::blobs::compiled_here(), Instant::now()));
        let (mut made, passed) = super::blobs::unless_on_disk(warming, host);
        if passed {
            let released = {
                let _queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
                let asked = self.asked.load(Ordering::Relaxed) != u64::MAX;
                if !asked {
                    self.warmed.store(true, Ordering::Relaxed);
                    self.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
                }
                !asked
            };
            if released {
                let (lock, done) = &DONE;
                let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
                done.notify_all();
                return;
            }
            made = host();
        }
        let compute = made.is_some() && computes;
        let keep = made.is_none() || compute || keep_resident || {
            let _queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
            let asked = self.asked.load(Ordering::Relaxed) != u64::MAX;
            if !asked {
                self.warmed.store(true, Ordering::Relaxed);
                self.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
            }
            asked
        };
        if keep {
            let kept = if compute {
                &KEPT_COMPUTE
            } else if hot {
                &KEPT_HOT
            } else {
                &KEPT_FOR_DRAWS
            };
            let prev = kept.fetch_add(u64::from(made.is_some()), Ordering::Relaxed);
            if (keep_drawn || keep_quad || hot || promoted)
                && made.is_some()
                && (prev + 1).is_multiple_of(DRAWN_COMMIT_CHECK_STRIDE)
            {
                refresh_drawn_commit_guard();
            }
            let variants = made.map(|host| {
                let graphics = self.base.as_deref().unwrap_or(self).graphics.as_deref();
                Variants::new(host, &self.shaders, graphics, self.quad)
            });
            let success = variants.is_some();
            let _ = self.made.set(variants);
            if success
                && let Some((before, began)) = track
                && self.learned.ready(
                    self.quad,
                    super::blobs::compiled_here() != before,
                    began.elapsed(),
                )
            {
                self.note_learned();
            }
        } else {
            RELEASED.fetch_add(1, Ordering::Relaxed);
            if for_driver && made.is_some() {
                MADE_FOR_DRIVER.fetch_add(1, Ordering::Relaxed);
            }
            drop(made);
        }
        {
            let (lock, done) = &DONE;
            let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
            done.notify_all();
        }
        #[cfg(feature = "diagnostics")]
        if let Some((count, first, last)) = self
            .dropped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            tracing::debug!(
                count,
                first,
                last,
                shaders = %self.named(),
                "pipeline: made after draws or dispatches with it were dropped while it was being made"
            );
        }
    }

    // Each selected PS gets a distinct blob for its companion. A cache
    // hit on the ordinary PS would otherwise skip the whole family before
    // we ever look up the other keys. Preserve normal retirement below.
    fn warm_material_companions(&self) -> bool {
        use crate::native_pass::{light_records, resolved};
        if self.quad
            || self.shaders.len() != 2
            || !(light_records::enabled() || resolved::enabled())
            || !vint_shader::emit::host_is_amd_vendor()
        {
            return false;
        }
        let stage = |name: &str| self.shaders.iter().find(|s| s.stage == name);
        match (stage("vertex"), stage("pixel")) {
            (Some(vs), Some(ps)) => light_records::needs_companions(
                &vs.hash,
                &ps.hash,
                light_records::grouped() || resolved::enabled(),
            ),
            _ => false,
        }
    }

    /// Whether it is a compute pipeline.
    fn computes(&self) -> bool {
        matches!(self.shaders.as_slice(), [only] if only.stage == "compute")
    }

    /// Whether what a draw or dispatch with it would have written can be
    /// lost for good when it is dropped ([`wait_lasting`]): a dispatch's
    /// results are read by later passes and frames, and the title's
    /// decoration bake draws its characters' skin once, while it loads.
    fn lasting(&self) -> bool {
        self.computes()
            || self
                .shaders
                .iter()
                .any(|s| crate::draw::BAKE_PIXEL_SHADERS.contains(&s.hash.as_str()))
    }

    /// Its shaders with the title's names for them, from their containers
    /// (diagnostics).
    #[cfg(feature = "diagnostics")]
    fn named(&self) -> String {
        let named: Vec<String> = self
            .shaders
            .iter()
            .map(|s| {
                format!(
                    "{} {} {}",
                    s.stage,
                    s.hash,
                    entry_name(&s.container).unwrap_or("?")
                )
            })
            .collect();
        named.join(", ")
    }
}

/// What identifies a title pipeline across runs: its shaders, by stage and
/// container hash, and all its graphics state holds.
pub(crate) fn key_of<'a>(
    shaders: impl Iterator<Item = (&'a str, &'a str)>,
    graphics: Option<&GraphicsState>,
) -> String {
    let mut key = blake3::Hasher::new();
    for (stage, hash) in shaders {
        key.update(stage.as_bytes());
        key.update(hash.as_bytes());
    }
    key.update(
        graphics
            .map(|g| g.describe())
            .unwrap_or_default()
            .as_bytes(),
    );
    key.finalize().to_hex()[..32].to_owned()
}

/// The title's name of a shader (`PS_<name>_<hash>_Wrapped`), as its
/// container holds it (diagnostics).
#[cfg(any(feature = "diagnostics", all(test, windows)))]
pub(super) fn entry_name(container: &[u8]) -> Option<&str> {
    const END: &[u8] = b"_Wrapped";
    let end = container.windows(END.len()).position(|w| w == END)? + END.len();
    let start = container[..end]
        .iter()
        .rposition(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .map_or(0, |i| i + 1);
    std::str::from_utf8(&container[start..end]).ok()
}

/// A draw or dispatch with `p` was dropped while it was being made
/// (diagnostics): its first such drop is said at once, with the shaders'
/// names; how many there were, and in which frames, when it is made. (The
/// frame lines' counts of drops by reason cover one second in five.)
#[cfg(feature = "diagnostics")]
pub(crate) fn note_dropped(p: &Pending) {
    let frame = crate::frame::current();
    let mut dropped = p.dropped.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((count, _, last)) = dropped.as_mut() {
        *count += 1;
        *last = frame;
        return;
    }
    *dropped = Some((1, frame, frame));
    drop(dropped);
    tracing::debug!(
        frame,
        lasting = p.lasting(),
        shaders = %p.named(),
        "pipeline: a draw or dispatch dropped while it is being made (the first with this pipeline)"
    );
}

/// Why a pipeline has no host pipeline (diagnostics): its shaders that do
/// not translate, else "refused" or "being made"; `None` if it has one.
#[cfg(feature = "diagnostics")]
pub(crate) fn missing(p: &Pending) -> Option<String> {
    match p.made.get() {
        Some(Some(_)) => None,
        None => Some("being made".into()),
        Some(None) => {
            let failed: Vec<String> = p
                .shaders
                .iter()
                .filter(|s| matches!(s.translated.get(), Some(None)))
                .map(|s| format!("{} {}", s.stage, s.hash))
                .collect();
            Some(if failed.is_empty() {
                format!("refused {:?}", p.shaders)
            } else {
                failed.join(" + ")
            })
        }
    }
}

/// Graphics pipelines kept for the draws that asked for them, compute
/// pipelines (all kept), and the graphics pipelines released as soon as
/// made because nothing had asked ([`Pending::make`]).
static KEPT_HOT: AtomicU64 = AtomicU64::new(0);
static MADE_FOR_DRIVER: AtomicU64 = AtomicU64::new(0);
static KEPT_FOR_DRAWS: AtomicU64 = AtomicU64::new(0);
static KEPT_COMPUTE: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);

/// Signalled whenever a worker has made a pipeline.
static DONE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

/// Waiting allowed per title frame, over all threads.
const WAIT_BUDGET: Duration = Duration::from_millis(500);

/// Pipelines queued and not made yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Pipelines queued and not made yet (for the frame line).
pub(crate) fn waiting() -> u64 {
    WAITING.load(Ordering::Relaxed)
}

/// The host pipeline if it is made (or is made within the frame's budget);
/// queues it on first use.
pub(crate) fn ready(p: &Arc<Pending>) -> Option<&HostPipeline> {
    let frame = crate::frame::current();
    let first = p.asked.load(Ordering::Relaxed) == u64::MAX
        && p.asked
            .compare_exchange(u64::MAX, frame, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok();
    if first {
        let computes = p.computes();
        let demand = if super::predictive::enabled() && preload() {
            let related = p.family_pick.load(Ordering::Relaxed);
            // Capture availability before queuing or waiting. A driver refusal
            // cannot be fixed by starting earlier and must never be promoted.
            match p.made.get() {
                Some(Some(_)) => super::predictive::observe(&p.key, true, related),
                None if left_out(&p.shaders).is_none()
                    && super::skipped_shader(&p.shaders).is_none() =>
                {
                    super::predictive::observe(&p.key, false, related)
                }
                _ => None,
            }
        } else {
            None
        };
        super::created::note_used(
            &p.key,
            !computes,
            p.base.as_deref().map(Pending::key),
            demand,
        );
        if (p.quad || computes) && p.learned.asked() {
            p.note_learned();
        }
    }
    if p.made.get().is_none() {
        let profile = crate::play_profile::Timer::begin();
        #[cfg(feature = "bench")]
        let audit = crate::gpu_profile::audit().then(std::time::Instant::now);
        start(p, REQUESTED);
        if !first && crate::runtime_v7::predictive() {
            crate::runtime_v7::REPEATS.fetch_add(1, Ordering::Relaxed);
            // Reorder exactly once. Keep the original per-frame wait
            // policy and never enqueue a second compile or count it twice.
            if p.queue_state.load(Ordering::Relaxed) == REQUESTED
                && !p.expedited.swap(true, Ordering::Relaxed)
            {
                let mut q = the_queue().lock().unwrap_or_else(|e| e.into_inner());
                q.expedite(p);
            }
        }
        if !p.lasting()
            && may_drop(p)
            && let Some(budget) = pipeline_wait_budget()
        {
            wait_budgeted(p, frame, budget);
            if p.made.get().is_none() {
                // This pipeline has now lost a draw to the budget; past the
                // drop window, if one is set ([`may_drop`]), the next ask
                // waits in full (below).
                p.dropped_once.store(true, Ordering::Relaxed);
                let _ = p.dropped_since.get_or_init(Instant::now);
            }
        } else if waits_for_all() {
            // Work the title does once (bakes, skin, ray-tracing structures) always waits, smooth compiles or not:
            // dropped, it stays wrong for the run (black skin, broken ray tracing).
            wait_for(p, frame);
        } else {
            wait(p, frame);
            if p.made.get().is_none() && p.lasting() && p.asked.load(Ordering::Relaxed) == frame {
                wait_lasting(p, frame);
            }
        }
        if let Some(timer) = profile {
            let kind = if p.computes() {
                "compute"
            } else if p.shaders.iter().any(|s| s.stage == "mesh") {
                "mesh"
            } else {
                "graphics"
            };
            crate::play_profile::pipeline_wait(timer, kind, p.key());
        }
        #[cfg(feature = "bench")]
        if let Some(since) = audit {
            let us = since.elapsed().as_micros() as u64;
            let kind = if p.computes() {
                0
            } else if p.shaders.iter().any(|s| s.stage == "mesh") {
                2
            } else {
                1
            };
            let key = u128::from_str_radix(p.key(), 16).unwrap_or(0);
            crate::gpu_profile::extended(
                "P",
                &[
                    crate::gpu_profile::before(),
                    frame,
                    us,
                    kind,
                    u64::from(p.base.is_some()),
                    p.audit_state(),
                    (key >> 64) as u64,
                    key as u64,
                ],
            );
        }
    }
    p.made.get()?.as_ref().map(Variants::selected)
}

/// Whether a draw with `p` may still be dropped by a budgeted wait: before its first drop, and after it until the
/// pipeline is made, as in 06.1 to 06.3, unless `VINT_PIPELINE_DROP_MS` caps that window (0: only once, as in 06.4
/// and 06.5, #335). A graphics or mesh pipeline whose load the driver turns into a compile (its own shader cache
/// missing the entry: up to a second each on AMD) is made by the workers meanwhile, side by side, and its draws pop
/// in instead of the frame stopping for each in turn.
fn may_drop(p: &Pending) -> bool {
    static WINDOW: OnceLock<Option<Duration>> = OnceLock::new();
    let window = *WINDOW.get_or_init(|| {
        let ms = std::env::var("VINT_PIPELINE_DROP_MS").ok().and_then(|v| v.trim().parse::<u64>().ok());
        if smooth() {
            match ms {
                Some(ms) => tracing::info!(window_ms = ms, "pipelines: smooth compiles drop a draw while its pipeline is made, this long at most (VINT_PIPELINE_DROP_MS)"),
                None => tracing::info!("pipelines: smooth compiles drop a draw until its pipeline is made (VINT_PIPELINE_DROP_MS=<ms> caps it)"),
            }
        }
        ms.map(Duration::from_millis)
    });
    !p.dropped_once.load(Ordering::Relaxed)
        || p.dropped_since
            .get()
            .is_some_and(|t| window.is_none_or(|w| t.elapsed() < w))
}

/// `VINT_PIPELINE_SMOOTH=1`: draws the title repeats every frame wait at most the frame budget (8 ms unless
/// `VINT_PIPELINE_WAIT_MS` says), then are dropped for that frame (pop-in). Once-only work still waits until made.
fn smooth() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VINT_PIPELINE_SMOOTH").is_some_and(|v| v == "1");
        if on {
            tracing::info!(
                "pipelines: smooth compiles (VINT_PIPELINE_SMOOTH=1): no long waits, pop-in instead"
            );
        }
        on
    })
}

fn parse_wait_budget(raw: Option<&str>) -> Option<Duration> {
    let ms = raw?.trim().parse::<u64>().ok()?;
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// Opt-in per-frame wait budget (`VINT_PIPELINE_WAIT_MS=<ms>`) for
/// non-lasting graphics pipelines. Unset or 0 keeps the default wait path.
fn pipeline_wait_budget() -> Option<Duration> {
    static BUDGET: OnceLock<Option<Duration>> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        // Smooth compiles (`VINT_PIPELINE_SMOOTH=1`) with no budget asked: 8 ms a frame.
        let budget = parse_wait_budget(std::env::var("VINT_PIPELINE_WAIT_MS").ok().as_deref())
            .or_else(|| smooth().then(|| Duration::from_millis(8)));
        if let Some(d) = budget {
            tracing::info!(
                budget_ms = d.as_millis() as u64,
                "pipelines: graphics pipelines use opt-in per-frame wait budget (VINT_PIPELINE_WAIT_MS)"
            );
        }
        budget
    })
}

/// Whether a draw or dispatch whose pipeline is being made waits for it,
/// however long that takes: nothing is dropped for a pipeline that is
/// being made. On where the title's watchdog can be fed
/// ([`feed_watchdog_at`]: this build of the title); otherwise the frame's
/// budget ([`wait`]) and the waits past it ([`wait_lasting`]).
///
/// Two cold runs dropped the first frames of work the title
/// sets up once and then carries from frame to frame (hair strands, the
/// sky's and the lights' caches), and stayed wrong minutes after every
/// pipeline was made (hair broken, the scene darker); a warm run,
/// same build, dropped almost nothing and was right. A warm run's late
/// pipeline is rare (18 first drops in all of it) and costs one load or
/// compile (a tenth of a second mostly; graphics ones are made on the
/// waiting thread), so it is waited for too.
fn waits_for_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = HEARTBEAT.load(Ordering::Relaxed) != 0;
        tracing::info!(
            on,
            "pipelines: draws and dispatches wait for every pipeline being made, however long (where the title's \
             watchdog is fed)"
        );
        on
    })
}

/// The title's watchdog heartbeat (0: not known for this build).
static HEARTBEAT: AtomicUsize = AtomicUsize::new(0);

/// The title's watchdog heartbeat is at `at` (`vint_loader::watchdog_heartbeat`).
pub(crate) fn feed_watchdog_at(at: usize) {
    HEARTBEAT.store(at, Ordering::Relaxed);
    feeder();
}

/// Whether the watchdog is fed for the whole run and not only while a title
/// thread waits for a pipeline: with GPU-based validation on
/// (`VINT_D3D12_GBV` with the debug layer; `crate::host`). Validation
/// patches every shader, a pipeline's first use then takes a third of a
/// second to a second with no title thread in [`wait_for`], and the
/// world's first frame outlasts the watchdog's 30 seconds (one run
/// was ended by the watchdog). A frame's time under validation
/// says nothing the watchdog should judge.
fn feeds_always() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("VINT_D3D12_DEBUG").is_some()
            && std::env::var_os("VINT_D3D12_GBV").is_some()
    })
}

/// Title threads waiting in [`wait_for`] now.
static IN_WAIT: AtomicU64 = AtomicU64::new(0);

/// A stretch of time in which title threads waited for pipelines
/// ([`wait_for`]), from the first wait to the last one's end with less
/// than a second between waits.
struct Episode {
    began: Instant,
    frame: u64,
    /// Library loads and compiles so far when it began, and those made by
    /// title threads ([`MADE_HERE`]).
    made: u64,
    here: u64,
    waits: u64,
    longest: Duration,
    /// When the last wait ended (`None` while one is under way).
    ended: Option<Instant>,
    /// When it was last said while under way ([`tell_episode`]).
    told: Option<Instant>,
}

static EPISODE: Mutex<Option<Episode>> = Mutex::new(None);

/// Library loads and compiles so far.
fn made_so_far() -> u64 {
    super::blobs::MADE.load(Ordering::Relaxed) + super::blobs::LOADED.load(Ordering::Relaxed)
}

/// Episodes under a second, and their milliseconds (said in the
/// "host pipelines: all made" line).
static SHORT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Waits for `p` until it is made: on this thread if no worker has taken
/// it, else until the worker is done. The watchdog is fed meanwhile
/// ([`feeder`]).
///
/// A compute pipeline is made here too, not put at the front of the queue
/// for a worker: in one cold run a thread that waited hid the title's next
/// dispatch, so one pipeline was made at a time (240 compute
/// pipelines, one or two in flight, 7 of the 8 workers idle). With every
/// pipeline queued at creation ([`created`]) the workers are all busy, and
/// a pipeline put at the front waited for one of them to come free; made
/// here, the title's next need is a compiler of its own beside the
/// workers. (The budgeted waits leave compute to the workers: a compile
/// can take many seconds, and those waits can end.)
fn wait_for(p: &Arc<Pending>, frame: u64) {
    #[cfg(feature = "bench")]
    let _wait = trace_pipeline(p, "pipeline_wait");
    let _zone = vint_tracy::zone!("pipeline: wait until made");
    feeder();
    if IN_WAIT.fetch_add(1, Ordering::Relaxed) == 0 {
        let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
        match episode.as_mut() {
            Some(e) => e.ended = None,
            None => {
                *episode = Some(Episode {
                    began: Instant::now(),
                    frame,
                    made: made_so_far(),
                    here: MADE_HERE.load(Ordering::Relaxed),
                    waits: 0,
                    longest: Duration::ZERO,
                    ended: None,
                    told: None,
                })
            }
        }
    }
    let started = Instant::now();
    if claim(p) {
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineMake, frame);
        make_here(p);
    } else {
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineWait, frame);
        let (lock, done) = &DONE;
        let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut said = Duration::from_secs(60);
        while p.made.get().is_none() {
            held = done
                .wait_timeout(held, Duration::from_secs(1))
                .unwrap_or_else(|e| e.into_inner())
                .0;
            if started.elapsed() >= said {
                said *= 2;
                tracing::warn!(
                    s = started.elapsed().as_secs(),
                    being_made = waiting(),
                    shaders = ?p.shaders,
                    "pipeline: a draw or dispatch is still waiting for it"
                );
            }
        }
    }
    let waited = started.elapsed();
    // Include queue time when the worker's creation alone was quick.
    if (p.computes() || p.quad)
        && p.made.get().is_some_and(Option::is_some)
        && p.learned.ready(p.quad, false, waited)
    {
        p.note_learned();
    }
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = episode.as_mut() {
        e.waits += 1;
        e.longest = e.longest.max(waited);
        if IN_WAIT.fetch_sub(1, Ordering::Relaxed) == 1 {
            e.ended = Some(Instant::now());
        }
    } else {
        IN_WAIT.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Ends the episode if no wait is under way and the last ended a second
/// ago or more: said in a line if it took a second or more.
fn end_episode() {
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_ref() else { return };
    let Some(ended) = e.ended else { return };
    if IN_WAIT.load(Ordering::Relaxed) != 0 || ended.elapsed() < Duration::from_secs(1) {
        return;
    }
    let took = ended.duration_since(e.began);
    if took >= Duration::from_secs(1) {
        tracing::debug!(
            frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
            first_frame = e.frame,
            s = format_args!("{:.1}", took.as_secs_f64()),
            pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
            waits = e.waits,
            longest_s = format_args!("{:.1}", e.longest.as_secs_f64()),
            still_being_made = waiting(),
            "pipelines: title threads waited for pipelines being made"
        );
    } else {
        SHORT[0].fetch_add(1, Ordering::Relaxed);
        SHORT[1].fetch_add(took.as_millis() as u64, Ordering::Relaxed);
    }
    *episode = None;
}

/// Says an episode under way every 30 s (its end is said by
/// [`end_episode`]; in one run it never ended, and no single wait reached
/// the minute that [`wait_for`] warns at): how long so far, the pipelines
/// made meanwhile (by anyone: loaded or compiled), and who is making what.
fn tell_episode() {
    const EVERY: Duration = Duration::from_secs(30);
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_mut() else { return };
    if e.told.unwrap_or(e.began).elapsed() < EVERY {
        return;
    }
    e.told = Some(Instant::now());
    let workers = WORKERS.load(Ordering::Relaxed);
    let busy = BUSY.load(Ordering::Relaxed);
    tracing::debug!(
        s = e.began.elapsed().as_secs(),
        first_frame = e.frame,
        frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
        pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
        made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
        waits_ended = e.waits,
        title_threads_waiting = IN_WAIT.load(Ordering::Relaxed),
        title_threads_making = HERE_NOW.load(Ordering::Relaxed),
        workers_making = busy,
        workers_idle = workers.saturating_sub(busy),
        being_made = waiting(),
        "pipelines: title threads are waiting for pipelines being made (every 30 s while it lasts)"
    );
}

/// Starts, once, the thread that feeds the title's watchdog twice a second
/// while pipelines are queued or being made ([`WAITING`]) or a title thread
/// waits for one, or all the time ([`feeds_always`]) (its heartbeat changes,
/// as when the title advances: the watchdog ends the title after 30 seconds
/// without a change), and ends the wait episodes ([`end_episode`]).
///
/// While the queue is not empty, and not only while a title thread waits
/// in here: at its start the title maps its memory pool for some hundred
/// frames' worth of time without ending a frame, in no call of ours, and
/// that stretch grows with what the workers compile beside it (2.3 s with
/// every pipeline loaded from its blob in one run; with the blobs refused
/// and compiled anew, 88 s in another, and three more were ended by
/// the watchdog 30 s into it with no wait of ours under way).
fn feeder() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("vint-watchdog-feed".into()).spawn(|| {
            let mut fed = false;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let at = HEARTBEAT.load(Ordering::Relaxed);
                if at != 0
                    && (WAITING.load(Ordering::Relaxed) != 0
                        || IN_WAIT.load(Ordering::Relaxed) != 0
                        || AT_PHASES.load(Ordering::Relaxed)
                        || feeds_always())
                {
                    // SAFETY: the heartbeat of this build of the title
                    // (`vint_loader::watchdog_heartbeat`), an aligned
                    // 8-byte value in its mapped data; the title only
                    // stores times there and compares them.
                    unsafe { (*(at as *const AtomicU64)).fetch_add(1, Ordering::Relaxed) };
                    FEEDS.fetch_add(1, Ordering::Relaxed);
                    if !fed {
                        fed = true;
                        if feeds_always() {
                            tracing::info!("title's watchdog: fed for the whole run (GPU-based validation is on)");
                        } else {
                            tracing::info!("title's watchdog: fed while pipelines are being made");
                        }
                    }
                }
                end_episode();
                tell_episode();
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "title's watchdog: no thread to feed it");
        }
    });
}

/// Times the watchdog was fed ([`feeder`]).
static FEEDS: AtomicU64 = AtomicU64::new(0);

/// The waits past the frame's budget ([`wait_lasting`]) go only to work
/// the title asks for once (as first made they did not):
///
/// - Only in the frame a pipeline is first asked for. A program the title
///   runs every frame asks again in the next one and loses one frame's
///   output; one it runs once has no next frame. At world entry in one cold run
///   753 pipelines' lasting work and 562 others
///   were dropped in one frame; "made after drops" showed most of them
///   running every frame (CS_ComputeImposterTransform: 16,294 dispatches
///   dropped over 54 frames), and 15 of the 17 waits were lost, at
///   4 s a frame, until the 60 s the run had were gone.
/// - The pipeline waited for goes to the front of the queue: it waited
///   behind the 1,145 asked for before it, which a 4 s wait cannot outlast.
/// - In place of 60 s per run: waits bank a quarter of the time that
///   passes, up to this, so later once-work (a character baked as it
///   streams in) still finds some, and frames are held for no more than a
///   quarter of any long stretch.
const LASTING_BANK: Duration = Duration::from_secs(8);

/// Puts `p`, asked for and not taken by a worker yet, at the front of the queue.
fn bump(p: &Arc<Pending>) {
    let mut queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
    if p.queue_state.load(Ordering::Relaxed) == REQUESTED {
        // The entry further back is passed over once a worker has taken it.
        queue.requested.push_front(p.clone());
    }
}

/// A draw or dispatch keeps what it would write when its pipeline is still
/// being made:
///
/// - A graphics pipeline no worker has taken yet is made by the title's
///   thread that waits for it, within the frame's wait ([`wait`]), not
///   behind the queued ones. In one run the workers were
///   at the compute programs a change had made new (1,757 queued), and the
///   decoration bake's first draw (`PS_BakeDecorations`) waited
///   its 500 ms for one of them to come free and was dropped: its pipeline
///   was made 0.8 s after its first bind, the driver's part in 11 ms.
///   Graphics pipelines took a driver at most 2.1 s in those runs
///   (90% under 0.45 s); compute pipelines up to 14 s (90% under 2.6 s),
///   and are left to the workers.
/// - A draw or dispatch whose loss lasts ([`Pending::lasting`]) waits on
///   past the frame's wait ([`wait_lasting`]).
///
/// Takes `p` from the queue for the calling thread to make, if it is queued
/// and no worker has taken it ([`Queue::pop`] passes it over then); whether
/// it did.
fn claim(p: &Pending) -> bool {
    let _queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
    let state = p.queue_state.load(Ordering::Relaxed);
    if state != QUEUED && state != REQUESTED {
        return false;
    }
    p.queue_state.store(MAKING, Ordering::Relaxed);
    true
}

/// Makes `p` on this thread ([`claim`]ed): counted as a worker counts it,
/// and the last one made says the queue ran out as a worker would (in one run
/// title threads made the last ones of world entry, and the "all
/// made" line after it never came).
fn make_here(p: &Pending) {
    HERE_NOW.fetch_add(1, Ordering::Relaxed);
    p.make();
    HERE_NOW.fetch_sub(1, Ordering::Relaxed);
    MADE_HERE.fetch_add(1, Ordering::Relaxed);
    finished();
}

/// Pipelines made by the title's threads that waited for them ([`claim`]).
static MADE_HERE: AtomicU64 = AtomicU64::new(0);
/// Title threads making a pipeline now ([`make_here`]), workers making one
/// now, and workers started ([`workers`]).
static HERE_NOW: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicU64 = AtomicU64::new(0);
static WORKERS: AtomicU64 = AtomicU64::new(0);

/// Pipelines being made now, by workers and by title threads.
pub(crate) fn making_now() -> u64 {
    BUSY.load(Ordering::Relaxed) + HERE_NOW.load(Ordering::Relaxed)
}

/// What all of a frame's waits past its budget may take ([`wait_lasting`]).
const LASTING_FRAME: Duration = Duration::from_secs(4);

/// Waits on for `p` after the frame's budget ([`wait`]) when what its draw
/// or dispatch writes would be lost for good: up to [`LASTING_FRAME`] for
/// all of a frame's such waits together, and what is banked
/// ([`LASTING_BANK`]), so no frame is held anywhere near the title's watchdog (about 30 s
/// without its main thread advancing, `vint-loader` `hooks`). A compute
/// pipeline is waited for, not made here: one can take a driver many
/// seconds, and a wait can end.
fn wait_lasting(p: &Arc<Pending>, frame: u64) {
    #[cfg(feature = "bench")]
    let _wait = trace_pipeline(p, "pipeline_wait");
    let _zone = vint_tracy::zone!("pipeline: wait past the frame's budget");
    /// The frame `frame_spent` is of; what was taken of it; what is
    /// banked ([`LASTING_BANK`]) and when that was last counted.
    struct Spent {
        frame: u64,
        frame_spent: Duration,
        bank: Option<(Duration, Instant)>,
    }
    static SPENT: Mutex<Spent> = Mutex::new(Spent {
        frame: u64::MAX,
        frame_spent: Duration::ZERO,
        bank: None,
    });
    let left = {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame != frame {
            (spent.frame, spent.frame_spent) = (frame, Duration::ZERO);
        }
        let now = Instant::now();
        let (banked, at) = spent.bank.unwrap_or((LASTING_BANK, now));
        let room = (banked + now.duration_since(at) / 4).min(LASTING_BANK);
        spent.bank = Some((room, now));
        let left = LASTING_FRAME.saturating_sub(spent.frame_spent).min(room);
        spent.frame_spent += left;
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = banked.saturating_sub(left);
        }
        left
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    if !p.computes() && claim(p) {
        make_here(p);
    } else {
        bump(p);
        until_made(p, left);
    }
    let waited = started.elapsed().min(left);
    {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame == frame {
            spent.frame_spent = spent.frame_spent.saturating_sub(left - waited);
        }
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = (*banked + (left - waited)).min(LASTING_BANK);
        }
    }
    let kept = p.made.get().is_some();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::debug!(
            frame,
            ms = waited.as_millis() as u64,
            kept,
            "pipeline: a draw or dispatch whose loss would last waited for it past the frame's budget (the first)"
        );
    });
    KEPT[usize::from(!kept)].fetch_add(1, Ordering::Relaxed);
    KEPT_MS.fetch_add(waited.as_millis() as u64, Ordering::Relaxed);
}

/// Waits past the frames' budgets ([`wait_lasting`]) that ended with the
/// pipeline made, and those that did not; and their milliseconds.
static KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static KEPT_MS: AtomicU64 = AtomicU64::new(0);

/// Waits until `p` is made or `left` has passed.
fn until_made(p: &Pending, left: Duration) {
    let started = Instant::now();
    let (lock, done) = &DONE;
    let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
    while p.made.get().is_none() {
        let rest = left.saturating_sub(started.elapsed());
        if rest.is_zero() {
            break;
        }
        held = done
            .wait_timeout(held, rest)
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

/// The key of the quad mask variant of the pipeline with `key`.
fn quad_key(key: &str) -> String {
    quad_digest(key).to_hex()[..32].to_owned()
}

/// Preserve the original digest without allocating a string per candidate.
fn quad_digest(key: &str) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    hash.update(key.as_bytes());
    hash.update(b" quad mask");
    hash.finalize()
}

/// One entry per live or restored key. A previous draw may have identified
/// a mask variant that is intentionally left for first use. Remember just its
/// base key until then, without creating a Pending or changing the warm set.
#[derive(Default)]
struct Catalog {
    entries: HashMap<String, Arc<Pending>>,
    bases: u64,
    quad_bases: HashSet<String>,
}

impl Catalog {
    fn share(&mut self, p: Pending, recorded_quad: bool) -> Arc<Pending> {
        let entry = self.entries.entry(p.key.clone()).or_insert_with(|| {
            if !p.quad && !p.shaders.is_empty() {
                self.bases += 1;
            }
            Arc::new(p)
        });
        if let Some(base) = entry.base.as_ref() {
            if !base.shaders.is_empty() && !base.computes() {
                self.quad_bases.insert(base.key.clone());
            }
        } else if recorded_quad
            && !entry.shaders.is_empty()
            && !entry.computes()
            && entry.graphics.is_some()
        {
            self.quad_bases.insert(entry.key.clone());
        }
        Arc::clone(entry)
    }

    fn known(&self) -> u64 {
        self.bases + self.quad_bases.len() as u64
    }
}

static SHARED: Mutex<Option<Catalog>> = Mutex::new(None);
static KNOWN: AtomicU64 = AtomicU64::new(0);

/// An OSD read never walks or locks the pipeline registry.
pub(super) fn known() -> u64 {
    KNOWN.load(Ordering::Relaxed)
}

fn share_recorded(p: Pending, recorded_quad: bool) -> Arc<Pending> {
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    let catalog = shared.get_or_insert_with(Catalog::default);
    let entry = catalog.share(p, recorded_quad);
    KNOWN.store(catalog.known(), Ordering::Relaxed);
    entry
}

/// The one pipeline with this key, including any entry restored at launch.
pub(crate) fn shared(p: Pending) -> Arc<Pending> {
    share_recorded(p, false)
}

/// Hands `p` to the workers unless it is queued or made, or one of its
/// shaders is skipped (`VINT_SKIP_PIPELINES`).
fn queue(p: &Arc<Pending>) {
    // One made and released already has its blob: its first draw makes it.
    if p.warmed.load(Ordering::Relaxed) {
        return;
    }
    if p.shaders.is_empty() || super::skipped_shader(&p.shaders).is_some() {
        return;
    }
    if p.computes() {
        // The same selection applies to a live creation racing the scan.
        // The learned and opening sets already prove previous use, even if
        // the separate usage file was lost.
        let selected = preload()
            && (selected_compute().contains(&p.key) || super::opening::previous().contains(&p.key));
        if !selected && !learned_compute(&p.key) && !compute_all() && !was_used(&p.key) {
            return;
        }
        // A lazy job still builds a missing blob. Loading an existing one
        // is deferred until dispatch unless this key has been promoted.
        if !selected
            && super::opening::enabled()
            && HEARTBEAT.load(Ordering::Relaxed) != 0
            && waits_for_all()
        {
            p.lazy.store(true, Ordering::Relaxed);
        }
    }
    start(p, QUEUED);
}

/// `VINT_COMPUTE_ALL=1`: every listed compute pipeline is made ahead, used or not.
fn compute_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VINT_COMPUTE_ALL").is_some_and(|v| v == "1"))
}

/// Whether an earlier run used this pipeline. With no list yet (first runs) every one counts as used.
fn was_used(key: &str) -> bool {
    let usage = usage();
    usage.used.contains(key)
        || (usage.used.is_empty()
            && usage.drawn.is_empty()
            && learned::previous().counts() == (0, 0)
            && super::opening::previous().is_empty())
}

/// At the title's creation of a pipeline: the one with its key, queued for
/// the workers. The first creation starts the listed ones ([`listed`]).
pub(crate) fn created(p: Pending) -> Arc<Pending> {
    static LISTED: std::sync::Once = std::sync::Once::new();
    if preload() {
        LISTED.call_once(listed);
    }
    CREATED[usize::from(p.computes())].fetch_add(1, Ordering::Relaxed);
    let p = shared(p);
    queue(&p);
    p
}

/// Queues every pipeline the list of earlier runs names
/// (`super::created`), on a thread of its own, and starts the progress
/// ([`progress`]). The title creates its first pipelines in its first
/// seconds, before its menu; from then the workers have the whole set, the
/// second batch included, which the title itself creates only when its
/// world loads.
///
/// With each listed pipeline the quad mask variant ([`Pending::quad_of`])
/// if it draws to a target set a variant was drawn with. The title sets a
/// quad sample mask for the fading draws of its G-buffer draw lists, LOD
/// cross-fades and entity alpha, and one title pipeline serves its masked
/// and unmasked draws:
/// which pipelines fade is said only at the draw, but a creation
/// says what it draws to. In one run 382 of the 451 pipelines with a
/// variant drew to the two six-target sets, which 6,924 of the listed
/// creations do.
/// `VINT_PRELOAD=0`: the pipelines earlier runs met are not made ahead: no hold at the menu, no wait at the world's
/// start; each is made when first drawn (from its blob on disk when an earlier run made it, a quick load). The cost:
/// a pipeline never made before is compiled at its first draw (a hitch, or pop-in with smooth compiles).
fn preload() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VINT_PRELOAD").is_none_or(|v| v != "0");
        if !on {
            tracing::info!(
                "pipelines: none made ahead (VINT_PRELOAD=0); each made at its first draw"
            );
        }
        on
    })
}

/// Whether the scanner also synthesizes speculative variants for other
/// states that share a render-target layout with a recorded mask.
///
/// The host driver compiles a quad mask variant as its own pipeline (its own
/// pixel program), so making all of them ahead of time is a compile of every
/// one of them, and a run may never draw most of them (11,217 of the 88,546
/// on a card whose driver takes seconds a pipeline). Exact learned,
/// recorded and profiled masks do not depend on this heuristic.
///
/// `VINT_QUAD_PREWARM_ALL=1` makes them all ahead of time as before.
fn quad_prewarm() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("VINT_QUAD_PREWARM_ALL").is_ok_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes")
        });
        if on {
            tracing::info!(
                "pipelines (VINT_QUAD_PREWARM_ALL): the quad mask variants of every listed pipeline are made ahead of time"
            );
        }
        on
    })
}

/// The exact keys of prior quad requests are independent of the looser
/// target-set heuristic. Never synthesize variants for compute pipelines.
const MAX_AUTO_MASKS: usize = 4096;

fn exact_masks_enabled() -> bool {
    default_on(std::env::var("VINT_PREWARM_SEEN_QUADS").ok().as_deref())
}

fn room_for_mask(enabled: bool, low_commit: bool, admitted: usize) -> bool {
    enabled && !low_commit && admitted < MAX_AUTO_MASKS
}

fn prewarm_quad(
    graphics: bool,
    matching_targets: bool,
    all_targets: bool,
    seen_only: bool,
    seen: bool,
) -> bool {
    graphics && ((all_targets && matching_targets) || (seen_only && seen))
}

/// The audit emits the variant key. A base key would also match draws
/// without a mask and would give a different profile on each machine.
fn profile_quad(graphics: bool, base: &str, keys: &HashSet<String>) -> bool {
    graphics && !keys.is_empty() && keys.contains(&quad_key(base))
}

fn listed() {
    HOLD.store(true, Ordering::Relaxed);
    let spawned = std::thread::Builder::new()
        .name("vint-pipelines-listed".into())
        .spawn(|| {
            let began = Instant::now();
            let history = super::predictive::enabled().then(super::predictive::previous);
            let mut families = super::predictive::Families::default();
            let mut list = super::created::list();
            let bytes = super::created::container_bytes();
            let mut stored = super::created::ListedShaders::new(&bytes);
            let with_variant = super::created::quads();
            let usage = usage();
            let learned = learned::previous();
            let (learned_compute, learned_masks) = learned.counts();
            let mut learned_compute_matches = HashSet::new();
            let mut learned_mask_matches = HashSet::new();
            let selected_quads = read_profile("VINT_QUAD_PREWARM");
            let mut matched_quads = HashSet::new();
            let seen_only = exact_masks_enabled();
            let all_targets = quad_prewarm();
            tracing::info!(
                recorded = with_variant.len(),
                enabled = seen_only,
                limit = MAX_AUTO_MASKS,
                all_targets,
                "VINT exact mask replay (VINT_PREWARM_SEEN_QUADS=0 disables automatic replay)"
            );
            // Pipelines actually drawn with in earlier runs come first: they are the ones
            // the title will need immediately, and on a cold cache they must not wait
            // behind the tens of thousands it never touches.
            let used = &usage.used;
            let selected = selected_compute();
            let prior = super::opening::previous();
            if history.is_some()
                || !used.is_empty()
                || !selected.is_empty()
                || !prior.is_empty()
                || learned_compute + learned_masks > 0
            {
                list.sort_by_cached_key(|listed| {
                    let key = listed.key();
                    let compute = matches!(listed.shaders.as_slice(), [("compute", _)]);
                    let legacy = if (compute && (selected.contains(&key) || learned.compute(&key)))
                        || (!compute && learned.mask(&key))
                    {
                        0
                    } else if used.contains(&key) || (compute && prior.contains(&key)) {
                        1
                    } else {
                        2
                    };
                    // Keep demand ahead of background compilation and only
                    // rank exact mask variants the replay already knows.
                    history.map_or((legacy + 1, usize::MAX), |h| {
                        let mask = (!compute
                            && (with_variant.contains(&key) || learned.mask(&key)))
                        .then(|| quad_key(&key));
                        let priority = h.priority(&key, mask.as_deref(), legacy);
                        if !compute && priority.0 == 0 && crate::runtime_v7::predictive() && !crate::runtime_v8::consolidate() {
                            families.seed(&listed.shaders);
                        }
                        priority
                    })
                });
                tracing::info!(
                    used = used.len(),
                    "pipelines: previously used pipelines prioritized"
                );
            }
            let reserve = if preload_resident_enabled() {
                families.reserve(hot_max())
            } else { 0 };
            let hot_keys: HashSet<String> = if preload_resident_enabled() {
                // Reserve part of the existing cap for inferred variants.
                // Exact late keys keep first priority.
                let mut candidates: Vec<_> = usage.hot.iter().collect();
                if let Some(h) = history {
                    candidates.sort_by_cached_key(|k| h.priority(k, None, 1));
                }
                candidates.into_iter().take(hot_max() - reserve).cloned().collect()
            } else {
                HashSet::new()
            };
            let mut hot_marked = 0u64;
            // Exact replay needs no second pass over every recipe to hash
            // its graphics state. Collect target-set diagnostics as we go.
            let mut target_sets = HashSet::new();
            if all_targets {
                for listed in &list {
                    let key = listed.key();
                    if (with_variant.contains(&key) || learned.mask(&key) || usage.mask(&key))
                        && let Some(graphics) = listed.graphics()
                    {
                        target_sets.insert(graphics.target_set());
                    }
                }
            }
            let [mut resolved, mut without_shader] = [0u64; 2];
            let mut variants = HashSet::new();
            let mut exact = 0usize;
            let mut recovered_masks = 0usize;
            // The shaders of the listed pipelines, each one once: they are
            // translated ahead of the pipelines that use them ([`Queue::pretranslate`]),
            // so that the driver's own compile of a shader happens at a pipeline
            // that already has the code.
            let mut matched = HashSet::new();
            let mut prior_matches = HashSet::new();
            let mut seen_shaders: HashSet<usize> = HashSet::new();
            let mut unique_shaders: Vec<Arc<Shader>> = Vec::new();
            for listed in &list {
                let shaders: Option<Vec<Arc<Shader>>> = listed
                    .shaders
                    .iter()
                    .map(|(stage, hash)| stored.resolve(stage, hash))
                    .collect();
                let Some(shaders) = shaders else {
                    without_shader += 1;
                    continue;
                };
                for shader in &shaders {
                    if seen_shaders.insert(Arc::as_ptr(shader) as usize) {
                        unique_shaders.push(Arc::clone(shader));
                    }
                }
                let graphics = listed.graphics();
                let has_graphics = graphics.is_some();
                let matching_targets = all_targets
                    && graphics
                        .as_ref()
                        .is_some_and(|g| target_sets.contains(&g.target_set()));
                let pending = Pending::new(shaders, graphics);
                let graphics = has_graphics && !pending.computes();
                let learned_quad = graphics && learned.mask(pending.key());
                let recorded = learned_quad || (graphics && with_variant.contains(pending.key()));
                let recovered = graphics && !recorded && usage.mask(pending.key());
                let recorded_quad = recorded || recovered;
                recovered_masks += usize::from(recovered);
                let p = share_recorded(pending, recorded_quad);
                if !all_targets
                    && recorded_quad
                    && let Some(g) = &p.graphics
                {
                    target_sets.insert(g.target_set());
                }
                if p.computes() && selected.contains(p.key()) {
                    matched.insert(p.key().to_owned());
                }
                if p.computes() && learned.compute(p.key()) {
                    learned_compute_matches.insert(p.key().to_owned());
                }
                if p.computes() && prior.contains(p.key()) {
                    prior_matches.insert(p.key().to_owned());
                }
                let related = reserve != 0 && graphics && !usage.graphics(p.key())
                    && !hot_keys.contains(p.key()) && !DRAWN_COMMIT_LOW.load(Ordering::Relaxed)
                    && left_out(&p.shaders).is_none() && super::skipped_shader(&p.shaders).is_none()
                    && families.admit(&listed.shaders, reserve);
                if related {
                    p.family_pick.store(true, Ordering::Relaxed);
                    crate::runtime_v7::PROMOTED.fetch_add(1, Ordering::Relaxed);
                }
                if related || (!p.computes() && hot_keys.contains(p.key())) {
                    p.preload_resident.store(true, Ordering::Relaxed);
                    hot_marked += 1;
                }
                queue(&p);
                resolved += 1;
                // A learned mask overlaps the existing recorded list and
                // optional profiles. Queue its exact variant only once.
                let profiled = profile_quad(graphics, p.key(), &selected_quads);
                if learned_quad {
                    learned_mask_matches.insert(p.key().to_owned());
                }
                let auto =
                    room_for_mask(seen_only, DRAWN_COMMIT_LOW.load(Ordering::Relaxed), exact);
                if (profiled
                    || prewarm_quad(graphics, matching_targets, all_targets, auto, recorded_quad))
                    && variants.insert(p.key().to_owned())
                {
                    exact += usize::from(auto && recorded_quad);
                    let q = shared(Pending::quad_of(&p));
                    if profiled {
                        matched_quads.insert(q.key().to_owned());
                    }
                    if hot_keys.contains(q.key()) {
                        q.preload_resident.store(true, Ordering::Relaxed);
                        hot_marked += 1;
                    }
                    queue(&q);
                }
            }
            // The shaders first: the workers translate them before they make the
            // pipelines that use them.
            let pretranslate = unique_shaders.len();
            if pretranslate > 0 {
                let mut queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
                SHADERS_QUEUED.store(pretranslate as u64, Ordering::Relaxed);
                queue.pretranslate.extend(unique_shaders);
                AVAILABLE.notify_all();
            }
            tracing::info!(
                listed = list.len(),
                selected_compute = selected.len(),
                matched_compute = matched.len(),
                selected_outside_history = matched.difference(used).count(),
                matched_opening_or_slow = prior_matches.len(),
                prior_outside_used = prior_matches.difference(used).count(),
                learned_compute,
                matched_learned_compute = learned_compute_matches.len(),
                learned_masks,
                matched_learned_masks = learned_mask_matches.len(),
                resolved,
                known_pipelines = known(),
                jobs_submitted = SUBMITTED.load(Ordering::Relaxed),
                pretranslate_shaders = pretranslate,
                quad_mask_variants = variants.len(),
                exact_masks = exact,
                recovered_masks,
                selected_quads = selected_quads.len(),
                matched_quads = matched_quads.len(),
                hot_resident = hot_marked,
                their_target_sets = target_sets.len(),
                without_a_stored_shader = without_shader,
                ms = began.elapsed().as_millis() as u64,
                "pipelines: finished scanning earlier creations"
            );
            LISTED_QUEUED.store(true, Ordering::Release);
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread to queue the listed ones");
        LISTED_QUEUED.store(true, Ordering::Release);
    }
    progress();
}

/// Whether [`listed`] has queued all it had.
static LISTED_QUEUED: AtomicBool = AtomicBool::new(false);

/// Whether the title is kept at its menu ([`holding_input`]).
static HOLD: AtomicBool = AtomicBool::new(false);

/// Whether the title gets no input yet: from its first creation of a
/// pipeline until the workers' queue has been empty for [`HOLD_EMPTY`]
/// with the listed pipelines queued. The title's menu shows and its world
/// does not start; the menu's own first batch is created within 4 s of
/// the first creation (58,003 graphics pipelines), far
/// faster than the workers make it, so a queue that long empty has no
/// more coming before a button is pressed. Held once: the pipelines the title creates
/// later (the second batch of a first run, with no list; tens in play)
/// are made beside the title.
pub fn holding_input() -> bool {
    HOLD.load(Ordering::Relaxed)
}

const HOLD_EMPTY: Duration = Duration::from_secs(3);

/// Whether the title stands in [`wait_until_all_made`] (its watchdog is
/// fed meanwhile, [`feeder`]).
static AT_PHASES: AtomicBool = AtomicBool::new(false);

/// Returns when no pipeline is queued or being made: called on the
/// title's thread where the title itself waits for all its pipeline jobs,
/// at the end of the routine that builds its render phases
/// (`frame_render_phases_create`).
/// That routine's constructors create the
/// title's second batch, some 23,500 pipelines, after the start is
/// pressed, and then wait with no limit for the console's compiles; here
/// a creation returns at once, so that wait is over at once and the world
/// started 23 s later with the batch still being made. In a run whose
/// list named the batch ([`listed`]) the queue is empty by then, and this
/// returns at once; in a first run the title stands on its loading screen
/// until the batch is made, the count at the top ([`progress`]).
pub fn wait_until_all_made() {
    if !preload() {
        return;
    }
    let began = Instant::now();
    let waiting = WAITING.load(Ordering::Relaxed);
    feeder();
    AT_PHASES.store(true, Ordering::Relaxed);
    let mut watch = StartupWatch::new();
    // Hard cap: after this long, let the game start regardless. Pipelines that are
    // still missing will be compiled on-demand at first draw (a hitch, or pop-in
    // with smooth compiles). This prevents the multi-hour menu hold on cold caches.
    let hard_cap = std::env::var("VINT_HOLD_MAX_S")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs)
        .unwrap_or(Duration::from_secs(120));
    let mut left = WAITING.load(Ordering::Relaxed);
    while left > 0 {
        std::thread::sleep(Duration::from_millis(50));
        left = WAITING.load(Ordering::Relaxed);
        if left == 0 {
            break;
        }
        if watch.stalled() {
            tracing::warn!(
                left,
                "no pipeline or shader progress for 60 s, remaining jobs deferred"
            );
            break;
        }
        if began.elapsed() >= hard_cap {
            tracing::warn!(
                left,
                elapsed_s = began.elapsed().as_secs(),
                "pipelines: hard cap reached, remaining pipelines compiled on demand"
            );
            break;
        }
    }
    AT_PHASES.store(false, Ordering::Relaxed);
    tracing::info!(
        queued_at_its_start = waiting,
        remaining_at_release = left,
        ms = began.elapsed().as_millis() as u64,
        "pipelines: render phase wait ended"
    );
}

/// Listed shaders taken for translation ahead of their pipelines: progress too while no pipeline finishes yet
/// (the first start after an update translates them all again, minutes of it).
static TRANSLATING: AtomicU64 = AtomicU64::new(0);

// A single listing queues shader work ahead of the background PSOs.
// Count returns separately from claims (TRANSLATING) and pipeline jobs.
static SHADERS_QUEUED: AtomicU64 = AtomicU64::new(0);
static SHADERS_FINISHED: AtomicU64 = AtomicU64::new(0);

fn shader_progress() -> Option<(u64, u64)> {
    let total = SHADERS_QUEUED.load(Ordering::Relaxed);
    let done = SHADERS_FINISHED.load(Ordering::Relaxed);
    (done < total).then_some((done, total))
}

/// Both in-game waits and the offline compiler can see a queue of
/// thousands of translations before the next pipeline finishes. Keep
/// translation activity separate from the HUD's completed job count.
struct StartupWatch {
    activity: (u64, u64),
    last_change: Instant,
    idle: Duration,
}

impl StartupWatch {
    fn activity() -> (u64, u64) {
        (
            FINISHED.load(Ordering::Relaxed),
            TRANSLATING.load(Ordering::Relaxed),
        )
    }

    fn new() -> Self {
        Self {
            activity: Self::activity(),
            last_change: Instant::now(),
            idle: Duration::from_secs(60),
        }
    }

    fn stalled(&mut self) -> bool {
        self.observe(Self::activity(), Instant::now())
    }

    fn observe(&mut self, activity: (u64, u64), now: Instant) -> bool {
        if self.activity != activity {
            self.activity = activity;
            self.last_change = now;
        }
        now.duration_since(self.last_change) > self.idle
    }
}

/// Return the jobs scheduled by the launcher, including cache checks and
/// those finished while the list was still being read.
pub(crate) fn precompile() -> u64 {
    PREWARMING.store(true, Ordering::Relaxed);
    struct Offline;
    impl Drop for Offline {
        fn drop(&mut self) {
            PREWARMING.store(false, Ordering::Relaxed);
        }
    }
    let _offline = Offline;
    let began = Instant::now();
    listed();
    while !LISTED_QUEUED.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let initial = Progress::snapshot(0);
    println!("precompile: {} known pipelines", initial.known);
    if initial.total == 0 {
        return 0;
    }
    let total = initial.total;
    let mut last = Instant::now();
    // The last few can be compiles the driver takes minutes over (or never ends): after 60 s without one finished,
    // the rest is left to the game, and the count of those said. Offline
    // bench runs can allow longer for a single expensive driver compile.
    // (Shaders being translated ahead count as progress: none of the pipelines finishes meanwhile.)
    let mut watch = StartupWatch::new();
    #[cfg(feature = "bench")]
    if let Some(seconds) = std::env::var("VINT_PRECOMPILE_IDLE_SECONDS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| (60..=600).contains(v))
    {
        watch.idle = Duration::from_secs(seconds);
    }
    println!("precompile: {total} pipeline jobs including cache checks");
    loop {
        let left = WAITING.load(Ordering::Relaxed);
        let done = total.saturating_sub(left);
        if left > 0 && watch.stalled() {
            println!(
                "precompile: {left} left to the game (the driver is slow on them; {done} / {total} done)"
            );
            break;
        }
        if last.elapsed() >= Duration::from_secs(2) || left == 0 {
            let elapsed = began.elapsed().as_secs_f64();
            let rate = if elapsed > 0.5 {
                done as f64 / elapsed
            } else {
                0.0
            };
            let eta = if rate > 0.1 { left as f64 / rate } else { 0.0 };
            let pct = 100.0 * done as f64 / total as f64;
            if left == 0 {
                println!("precompile: done — {done} / {total} ({pct:.0}%), {elapsed:.0}s");
            } else if let Some((finished, shaders)) = shader_progress() {
                println!(
                    "precompile: shaders {finished} / {shaders}, pipelines {done} / {total}, {elapsed:.0}s"
                );
            } else if eta > 60.0 {
                println!(
                    "precompile: {done} / {total} ({pct:.0}%), {rate:.1}/s, ETA {:.0}m{:.0}s",
                    eta / 60.0,
                    eta % 60.0
                );
            } else {
                println!("precompile: {done} / {total} ({pct:.0}%), {rate:.1}/s, ETA {eta:.0}s");
            }
            last = Instant::now();
        }
        if left == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    total
}

/// Job counts are independent of the number of known pipeline keys. A cache
/// check can finish without creating a host PSO, and the first draw can
/// later submit the same key for a real load. Count each admission once,
/// including work done before the progress thread starts or listing ends.
static SUBMITTED: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Progress {
    done: u64,
    total: u64,
    known: u64,
    shaders: Option<(u64, u64)>,
}

impl Progress {
    fn batch(finished: u64, submitted: u64, known: u64, from: u64) -> Self {
        Self {
            done: finished.saturating_sub(from),
            total: submitted.max(finished).saturating_sub(from),
            known,
            shaders: None,
        }
    }

    fn snapshot(from: u64) -> Self {
        let mut progress = Self::batch(
            FINISHED.load(Ordering::Relaxed),
            SUBMITTED.load(Ordering::Relaxed),
            known(),
            from,
        );
        progress.shaders = shader_progress();
        progress
    }
}

/// Pipelines made of those ever queued (by workers and by title threads).
static FINISHED: AtomicU64 = AtomicU64::new(0);

/// One left the queue made.
fn finished() {
    FINISHED.fetch_add(1, Ordering::Relaxed);
    if WAITING.fetch_sub(1, Ordering::Relaxed) == 1 {
        say_drained();
    }
}

fn idle_long_enough(empty_since: &mut Option<Instant>, waiting: u64, now: Instant) -> bool {
    if waiting != 0 {
        *empty_since = None;
        return false;
    }
    now.duration_since(*empty_since.get_or_insert(now)) >= HOLD_EMPTY
}

#[test]
fn pipeline_osd_restarts_grace_period_on_main_batch() {
    let start = Instant::now();
    let mut empty = None;
    assert!(!idle_long_enough(&mut empty, 0, start));
    let busy = start + HOLD_EMPTY;
    assert!(!idle_long_enough(&mut empty, 85_454, busy));
    assert_eq!(empty, None);
    let drained = busy + HOLD_EMPTY;
    assert!(!idle_long_enough(&mut empty, 0, drained));
    assert!(idle_long_enough(&mut empty, 0, drained + HOLD_EMPTY));
}

/// Starts the thread that shows the queue's progress across the top of
/// the picture while pipelines are being made, a bar and "made / of" for
/// the batch since the queue was last empty (while the title is held, and
/// later for a batch of `SHOWN_FROM` or more), and that ends the hold.
fn progress() {
    /// A batch smaller than this after the hold is not shown: a handful
    /// made in play would flash the bar.
    const SHOWN_FROM: u64 = 10;
    let spawned = std::thread::Builder::new().name("vint-pipelines-progress".into()).spawn(|| {
        // What was finished when the batch began, and since when the queue is empty.
        let mut batch_from = 0;
        let mut empty_since: Option<Instant> = None;
        let mut shown = None;
        let mut watch = StartupWatch::new();
        let mut recorded = false;
        let mut last_counts = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(250));
            // Snapshot dispatched compute PSOs 600 frames (~10 s at 60 fps) after entering the world.
            if !recorded
                && crate::capture::first_world_frame()
                    .is_some_and(|first| crate::queue::presented().saturating_sub(first) >= 600)
            {
                recorded = true;
                let shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
                let keys = shared
                    .as_ref()
                    .into_iter()
                    .flat_map(|catalog| catalog.entries.values())
                    .filter(|p| p.computes() && p.asked.load(Ordering::Relaxed) != u64::MAX)
                    .map(|p| p.key.clone())
                    .collect();
                drop(shared);
                super::opening::record(keys);
            }
            let listed = LISTED_QUEUED.load(Ordering::Acquire);
            let waiting = WAITING.load(Ordering::Relaxed);
            let current = Progress::snapshot(batch_from);
            let hold = HOLD.load(Ordering::Relaxed);
            let finished_now = batch_from + current.done;
            if watch.stalled() && hold && waiting > 0 && listed {
                HOLD.store(false, Ordering::Relaxed);
                tracing::warn!(
                    left = waiting,
                    "no pipeline or shader progress for 60 s, remaining jobs deferred"
                );
            }
            if idle_long_enough(&mut empty_since, waiting, Instant::now()) && hold && listed {
                HOLD.store(false, Ordering::Relaxed);
                tracing::info!(
                    made = current.done,
                    known_pipelines = current.known,
                    "pipelines: every queued one is made, the title gets its input"
                );
            }
            let held = HOLD.load(Ordering::Relaxed);
            if waiting == 0 && !held {
                batch_from = finished_now;
                if shown.take().is_some() {
                    crate::overlay::hide_top();
                }
                continue;
            }
            // Refresh while workers run, even if a smaller batch finished
            // before the catalog reader enqueued the main batch.
            if (held || current.total >= SHOWN_FROM) && shown != Some((current, held)) {
                shown = Some((current, held));
                crate::overlay::show_at_top(progress_panel(current, held));
            }
            // The driver's own compile of a pipeline, said every 10 s while
            // they are being made: the count, the total and the longest, by
            // kind, for the ones made with their blob and without one. This
            // is the number that says whether the queue or the driver is the
            // bottleneck (a driver that takes a second a pipeline needs a
            // different answer than a queue that cannot hand the work out).
            if last_counts.elapsed() >= Duration::from_secs(10) {
                last_counts = Instant::now();
                if let Some((done, total)) = current.shaders {
                    tracing::info!(done, total, waiting, "startup: preparing shaders");
                }
                super::blobs::say("while the pipelines are being made");
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread for their progress, the title is not held at its menu");
        HOLD.store(false, Ordering::Relaxed);
    }
}

/// Show completed work against real jobs and the full catalog separately.
/// A warm launch can know far more states than it needs to prepare now.
fn progress_panel(progress: Progress, held: bool) -> crate::overlay::Panel {
    use crate::overlay::{Band, Panel, Row, Span, Tone};
    use vint_core::i18n::{display_width, text};
    const COLUMNS: u16 = 50;
    let stat = |label: &str, value: String| Row {
        band: Band::Plain,
        spans: vec![
            Span {
                column: 0,
                text: text(label).into(),
                tone: Tone::Text,
            },
            Span {
                column: COLUMNS.saturating_sub(display_width(&value) as u16),
                text: value,
                tone: Tone::Value,
            },
        ],
    };
    let Progress {
        done, total, known, ..
    } = progress;
    let (count, filled) = if total == 0 {
        (String::new(), 0)
    } else {
        let fraction = u128::from(done) * u128::from(u16::MAX) / u128::from(total);
        (format!("{done} / {total}"), fraction as u16)
    };
    let mut rows = vec![
        stat("overlay.compiling_pipelines", count),
        Row {
            band: Band::Meter {
                parts: vec![(filled, crate::overlay::accent())],
                mark: None,
                thick: 4,
            },
            spans: Vec::new(),
        },
        stat("perf.pipelines", known.to_string()),
    ];
    if let Some((done, total)) = progress.shaders {
        rows.push(stat(
            "overlay.preparing_shaders",
            format!("{done} / {total}"),
        ));
    }
    if held {
        rows.push(Row {
            band: Band::Plain,
            spans: vec![Span {
                column: 0,
                text: text("overlay.pipeline_hint").into(),
                tone: Tone::Dim,
            }],
        });
    }
    Panel {
        columns: COLUMNS,
        rows,
    }
}

/// Title pipelines created (with shaders): graphics and mesh, compute.
static CREATED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Waits for `p` while frame `frame` has budget left ([`WAIT_BUDGET`]).
///
/// The frame's budget is one for all threads together: a thread that
/// waits takes what is left of it and gives back what it did not use.
/// Counted only when a wait had ended, the budget was one per thread: each
/// of the title's five recording threads began its first wait of a frame
/// with nothing counted yet and waited the whole half second, 2.5 s of
/// waiting in every frame in which pipelines were being made (several runs:
/// "2504 ms waiting for pipelines" in each such frame).
fn run_with_frame_budget(
    spent_lock: &Mutex<(u64, Duration)>,
    budget: Duration,
    frame: u64,
    f: impl FnOnce(Duration),
) {
    let left = {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        if spent.0 != frame {
            *spent = (frame, Duration::ZERO);
        }
        let left = budget.saturating_sub(spent.1);
        spent.1 += left;
        left
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    f(left);
    let waited = started.elapsed().min(left);
    {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        // A frame that began meanwhile has its own budget.
        if spent.0 == frame {
            spent.1 = spent.1.saturating_sub(left - waited);
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::PipelineWaitUs,
        started.elapsed().as_micros() as u64,
    );
}

fn wait(p: &Pending, frame: u64) {
    #[cfg(feature = "bench")]
    let _wait = trace_pipeline(p, "pipeline_wait");
    let _zone = vint_tracy::zone!("pipeline: wait in the frame's budget");
    // The frame the budget belongs to, and what was waited of it (or is
    // taken by a thread waiting now).
    static SPENT: Mutex<(u64, Duration)> = Mutex::new((u64::MAX, Duration::ZERO));
    run_with_frame_budget(&SPENT, WAIT_BUDGET, frame, |left| {
        // (A graphics pipeline takes a driver well under the budget mostly;
        // one made here can take longer, and the frame's budget is spent then.)
        if !p.computes() && claim(p) {
            make_here(p);
        } else {
            until_made(p, left);
        }
    });
}

/// Waits up to `budget` per title frame (shared across all threads) for a
/// worker to finish `p`, never calling `make_here()` on the title thread.
fn wait_budgeted(p: &Pending, frame: u64, budget: Duration) {
    #[cfg(feature = "bench")]
    let _wait = trace_pipeline(p, "pipeline_wait");
    let _zone = vint_tracy::zone!("pipeline: budgeted worker wait");
    static SPENT: Mutex<(u64, Duration)> = Mutex::new((u64::MAX, Duration::ZERO));
    run_with_frame_budget(&SPENT, budget, frame, |left| {
        until_made(p, left);
    });
}

#[cfg(feature = "bench")]
fn trace_pipeline(p: &Pending, name: &'static str) -> crate::streamtrace::Span {
    let key = if crate::streamtrace::enabled() {
        p.key
            .get(..16)
            .and_then(|s| u64::from_str_radix(s, 16).ok())
            .unwrap_or(0)
    } else {
        0
    };
    crate::streamtrace::span(name, key, p.computes() as u64, 100)
}

/// Where a pipeline stands with the makers.
const NOT_QUEUED: u8 = 0;
/// Listed, or created by the title, and asked for by nothing yet.
const QUEUED: u8 = 1;
/// A draw or dispatch asks for it now ([`ready`]): ahead of the queued.
const REQUESTED: u8 = 2;
const MAKING: u8 = 3;

struct Queue {
    /// The compute pipelines, in their own lane: they are made before the
    /// graphics ones, so the title's dispatches (the ray tracing's, the
    /// simulation's) are ready before the first frame that needs them.
    compute_queued: VecDeque<Arc<Pending>>,
    queued: VecDeque<Arc<Pending>>,
    requested: VecDeque<Arc<Pending>>,
    /// The shaders of the listed pipelines, to be translated ahead of the
    /// pipelines that use them ([`listed`], [`Queue::pop`]): the driver
    /// compiles a shader for the first time at the pipeline it first comes
    /// with, and a shader translated before that is the driver's already
    /// when the pipeline is made. On a cold cache (every shader new, after a
    /// change to the translation) this is the difference between a rebuild
    /// in minutes and one that crawls: with the shader translated at its
    /// pipeline, every pipeline pays for its shaders' first compile, and the
    /// set of shaders the driver is compiling at once (`compiling`) grows
    /// into the thousands, which the graphics lane's scan
    /// ([`Queue::pop_graphics`]) then walks for every pipeline it pops.
    pretranslate: VecDeque<Arc<Shader>>,
    /// Every shader a popped pipeline had ([`Pending::stage_keys`]): the
    /// first pipeline with one has the driver compile it.
    started: std::collections::HashSet<usize>,
    /// Of those, the ones the first pipeline is still being made with, and
    /// by which worker: until that worker pops again ([`Queue::done`]).
    compiling: Vec<(usize, usize)>,
    /// The keys of [`Queue::compiling`], for the graphics lane's lookup
    /// ([`Queue::pop_graphics`]): without it that lookup walks the whole
    /// list for every shader key of every candidate it scans, under the
    /// queue's lock, and with a cold cache's list in the thousands that is
    /// millions of comparisons per pipeline popped.
    compiling_keys: HashSet<usize>,
}

/// How far into the graphics lane [`Queue::pop`] looks for a pipeline whose
/// new shaders no other worker is compiling: a material's variants run to
/// more than 64 in the world's load (a model of the queue over its 22,882
/// pipelines left 441 such starts at 64, 4 at 256).
const GRAPHICS_SCAN: usize = 256;

impl Queue {
    fn new() -> Self {
        Self {
            compute_queued: VecDeque::new(),
            queued: VecDeque::new(),
            requested: VecDeque::new(),
            pretranslate: VecDeque::new(),
            started: std::collections::HashSet::new(),
            compiling: Vec::new(),
            compiling_keys: HashSet::new(),
        }
    }

    /// Worker `worker` has finished what it popped last (or leaves).
    fn done(&mut self, worker: usize) {
        self.compiling.retain(|&(w, _)| w != worker);
        self.compiling_keys = self.compiling.iter().map(|&(_, key)| key).collect();
    }

    /// `p`'s shaders new to the driver are compiled by `worker` from now.
    fn starts(&mut self, worker: usize, p: &Pending) {
        for key in p.stage_keys() {
            if self.started.insert(key) {
                self.compiling.push((worker, key));
                self.compiling_keys.insert(key);
            }
        }
    }

    /// Queues a pipeline, or puts a queued one among those asked for.
    /// Returns whether it is new to the queue, or `None` if nothing changed.
    fn push(&mut self, p: &Arc<Pending>, priority: u8) -> Option<bool> {
        let prev = p.queue_state.load(Ordering::Relaxed);
        if prev >= priority {
            return None;
        }
        p.queue_state.store(priority, Ordering::Relaxed);
        if priority == REQUESTED {
            self.requested.push_back(p.clone());
        } else if p.computes() {
            self.compute_queued.push_back(p.clone());
        } else {
            self.queued.push_back(p.clone());
        }
        Some(prev == NOT_QUEUED)
    }

    fn expedite(&mut self, p: &Arc<Pending>) {
        if p.queue_state.load(Ordering::Relaxed) == REQUESTED
            && let Some(at) = self.requested.iter().position(|other| Arc::ptr_eq(other, p))
            && at > 0
        {
            let pending = self.requested.remove(at).unwrap();
            self.requested.push_front(pending);
        }
    }

    fn pop(&mut self, worker: usize) -> Option<Work> {
        self.done(worker);
        // A requested entry can have been claimed by a title thread ([`claim`]).
        let requested = std::iter::from_fn(|| self.requested.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == REQUESTED);
        // The requested lane returns alone: the compute lane is only reached
        // when nothing is requested (it must not be popped and dropped).
        if let Some(p) = requested {
            self.starts(worker, &p);
            p.queue_state.store(MAKING, Ordering::Relaxed);
            return Some(Work::Pipeline(p));
        }
        // The shaders of the listed pipelines are translated before the
        // pipelines that use them are made: the driver compiles a shader for
        // the first time at the pipeline it first comes with, and a shader
        // already translated is the driver's already by then. The lane comes
        // before the compute one: the compute pipelines are the ones the
        // title's dispatches wait for, and their shaders are the ones the
        // driver is slowest to compile.
        if let Some(shader) = self.pretranslate.pop_front() {
            TRANSLATING.fetch_add(1, Ordering::Relaxed);
            return Some(Work::Shader(shader));
        }
        // The compute lane comes first among the queued: the title's
        // dispatches wait for their pipelines, and the graphics ones wait for
        // the frame.
        let compute = std::iter::from_fn(|| self.compute_queued.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED);
        let p = compute.or_else(|| self.pop_graphics())?;
        self.starts(worker, &p);
        p.queue_state.store(MAKING, Ordering::Relaxed);
        Some(Work::Pipeline(p))
    }

    /// The first queued graphics pipeline none of whose shaders another worker
    /// is compiling for the first time, within [`GRAPHICS_SCAN`] of the front;
    /// else the front one. The host driver compiles each new shader at the
    /// pipeline it first comes with and reuses it whatever the partner or
    /// state, and the title creates a material's variants one after another:
    /// taken in order, workers started pipelines while one of their shaders was
    /// being compiled elsewhere, and the driver compiled it again (-14 %
    /// pipeline CPU on a cold world load). Only the order changes, never what
    /// is made.
    fn pop_graphics(&mut self) -> Option<Arc<Pending>> {
        // A queued entry can have been asked for since, and claimed.
        while self
            .queued
            .front()
            .is_some_and(|p| p.queue_state.load(Ordering::Relaxed) != QUEUED)
        {
            self.queued.pop_front();
        }
        let compiling = &self.compiling_keys;
        let at = if compiling.is_empty() {
            0
        } else {
            self.queued
                .iter()
                .take(GRAPHICS_SCAN)
                .position(|p| {
                    p.queue_state.load(Ordering::Relaxed) == QUEUED
                        && !p.stage_keys().any(|k| compiling.contains(&k))
                })
                .unwrap_or(0)
        };
        let p = self.queued.remove(at)?;
        Some(p)
    }
}

/// What a worker takes from the queue: a pipeline to make, or a shader to
/// translate ahead of the pipelines that use it ([`Queue::pretranslate`]).
enum Work {
    Pipeline(Arc<Pending>),
    Shader(Arc<Shader>),
}

static QUEUE: std::sync::OnceLock<Mutex<Queue>> = std::sync::OnceLock::new();

/// The queue of the pipelines to make, and the shaders the driver is already
/// compiling.
fn the_queue() -> &'static Mutex<Queue> {
    QUEUE.get_or_init(|| Mutex::new(Queue::new()))
}
static AVAILABLE: Condvar = Condvar::new();

/// Queues `p`, or puts it ahead of the queued for a draw that asks. Queue
/// changes and worker claims happen under the same lock.
fn start(p: &Arc<Pending>, priority: u8) {
    // An ask looks under the lock ([`Queue::push`]): a worker may be about
    // to release the pipeline it is making ([`Pending::make`]).
    if priority != REQUESTED && p.queue_state.load(Ordering::Relaxed) >= priority {
        return;
    }
    if !workers() {
        if p.queue_state.swap(MAKING, Ordering::Relaxed) == NOT_QUEUED {
            SUBMITTED.fetch_add(1, Ordering::Relaxed);
            p.make();
            FINISHED.fetch_add(1, Ordering::Relaxed);
        }
        return;
    }
    let mut queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(new) = queue.push(p, priority) {
        if new {
            SUBMITTED.fetch_add(1, Ordering::Relaxed);
            PEAK.fetch_max(
                WAITING.fetch_add(1, Ordering::Relaxed) + 1,
                Ordering::Relaxed,
            );
        }
        AVAILABLE.notify_one();
    }
}

fn next(worker: usize) -> Work {
    let mut queue = the_queue().lock().unwrap_or_else(|e| e.into_inner());
    loop {
        if let Some(work) = queue.pop(worker) {
            return work;
        }
        queue = AVAILABLE.wait(queue).unwrap_or_else(|e| e.into_inner());
    }
}

/// How many workers make pipelines: three quarters of the logical
/// processors, 2 to 24. A worker is busy for the whole of a compile (the
/// driver's compiler runs on the calling thread), and the whole set is
/// made while the title stands at its menu ([`holding_input`]), where it
/// has little to do itself. On a 32-thread PC (16 cores) the
/// driver's compiles run side by side, at a cost each: the 176 compute
/// pipelines over 0.2 s that one run made one or two at a time took 344 s
/// there, 427 s with eight in flight (1.24 times as long each)
/// and 710 s with 24 (an offline warm of that time on an empty cache, our
/// translation on the same threads, 2.06 times): 8 / 1.24 = 6.5 and
/// 24 / 2.06 = 11.7 compiles' worth at once. Offline, 32 threads made the
/// 83,579 listed pipelines anew in 253 s.
fn worker_count() -> usize {
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    let default_workers = if logical <= 12 {
        (logical / 2).clamp(2, 6)
    } else {
        (logical * 3 / 4).clamp(2, 24)
    };
    let env_val = std::env::var("VINT_PRELOAD_THREADS")
        .or_else(|_| std::env::var("VINT_PRELOAD_CPU"))
        .ok();
    let asked = env_val.as_deref().map(|s| s.trim().to_ascii_lowercase());
    let mut workers = match asked.as_deref() {
        Some("low") => (logical / 4).max(1),
        Some("medium" | "med") => (logical / 2).max(2),
        Some("high") => (logical * 3 / 4).clamp(2, 24),
        Some("max" | "full") => logical.clamp(2, 32),
        Some(n) => n
            .parse::<usize>()
            .ok()
            .map(|v| v.clamp(1, 32))
            .unwrap_or(default_workers),
        None => default_workers,
    };
    // On an AMD card the driver's own shader compiler (amdxc64) does not
    // survive a heavy parallel load: the device is suspended
    // (DXGI_ERROR_DEVICE_SUSPENDED, 0x887A0005) and every root signature
    // after it is refused, so the shaders never finish building. The
    // default is capped at 8 workers there; an explicit
    // `VINT_PRELOAD_THREADS` still wins.
    if asked.is_none() && amd_host() {
        workers = workers.min(8);
        tracing::info!(
            workers,
            logical,
            "host pipeline workers: AMD default capped at 8 (the driver's compiler does not survive a heavy parallel load)"
        );
    }
    tracing::info!(workers, "host pipeline workers: started");
    workers
}

/// Whether the host GPU is an AMD card (read-only use of the existing host detector).
fn amd_host() -> bool {
    static AMD: OnceLock<bool> = OnceLock::new();
    *AMD.get_or_init(|| crate::host::host().is_some_and(|h| h.is_amd()))
}

/// Sets the calling worker's own priority: `normal` for normal, below normal
/// otherwise. SAFETY: a plain call on our own thread's pseudo handle.
fn set_own_priority(normal: bool) -> bool {
    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
            THREAD_PRIORITY_NORMAL,
        };
        let priority = if normal {
            THREAD_PRIORITY_NORMAL
        } else {
            THREAD_PRIORITY_BELOW_NORMAL
        };
        SetThreadPriority(GetCurrentThread(), priority).is_ok()
    }
}

/// Raises this worker to normal priority when the title is waiting for the
/// pipeline it makes: a below-normal worker is otherwise preempted by the
/// title's own threads while the title's render thread waits for it (the
/// priority inversion the reference names). Whether it did raise.
///
/// The waiter's mark: a draw or dispatch asked for the pipeline before this
/// worker took it ([`Pending::asked`]). Only then is the title waiting.
fn raise_for_waiter(p: &Pending) -> bool {
    if p.asked.load(Ordering::Relaxed) == u64::MAX {
        return false;
    }
    set_own_priority(true)
}

/// Starts the workers ([`worker_count`]) on first use.
fn workers() -> bool {
    static RUNNING: OnceLock<bool> = OnceLock::new();
    *RUNNING.get_or_init(|| {
        let mut running = false;
        let workers = worker_count();
        for i in 0..workers {
            let worker = i;
            let spawned = std::thread::Builder::new()
                .name(format!("vint-pipelines-{i}"))
                .spawn(move || {
                    // Below the title's own threads (loading, recording), but
                    // only one notch down: at the lowest priority a worker is
                    // preempted by every thread of the running title, and the
                    // title's render thread then waits for a pipeline it is
                    // making (the priority inversion the reference names). The
                    // worker is raised to normal while the title waits for the
                    // pipeline it makes ([`raise_for_waiter`]).
                    // SAFETY: a plain call on our own thread.
                    unsafe {
                        use windows::Win32::System::Threading::*;
                        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                    }
                    loop {
                        let asked = Instant::now();
                        match next(worker) {
                            // A shader of the listed pipelines, translated ahead
                            // of the pipelines that use it ([`Queue::pretranslate`]):
                            // the driver's own compile of it then happens at a
                            // pipeline that already has the code.
                            Work::Shader(shader) => {
                                let _ = shader.translated();
                                SHADERS_FINISHED.fetch_add(1, Ordering::Relaxed);
                                let ns =
                                    |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
                                let took = asked.elapsed();
                                WORKER_NS[0].fetch_add(ns(took), Ordering::Relaxed);
                            }
                            Work::Pipeline(p) => {
                                // A draw asked for it before this worker took it:
                                // the title is waiting for it, so this worker
                                // runs at normal priority until it is made
                                // ([`raise_for_waiter`]).
                                let raised = raise_for_waiter(&p);
                                let began = Instant::now();
                                BUSY.fetch_add(1, Ordering::Relaxed);
                                p.make();
                                BUSY.fetch_sub(1, Ordering::Relaxed);
                                if raised {
                                    set_own_priority(false);
                                }
                                let ns =
                                    |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
                                WORKER_NS[0].fetch_add(ns(began - asked), Ordering::Relaxed);
                                WORKER_NS[1].fetch_add(ns(began.elapsed()), Ordering::Relaxed);
                                finished();
                            }
                        }
                    }
                });
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "host pipeline workers: one not started");
            } else {
                WORKERS.fetch_add(1, Ordering::Relaxed);
                running = true;
            }
        }
        running
    })
}

/// The workers' time since the start, in ns: waiting for a pipeline to
/// make, and making them (of which the translations' and the host's are
/// `TRANSLATION_NS` and the blobs' counts). Read by [`say_drained`].
static WORKER_NS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The most pipelines waiting at once since the workers last ran out.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// The workers ran out of work: the "host pipelines: all made" line, after
/// a batch of 10 or more.
fn say_drained() {
    use super::blobs::{LOADED, MADE};
    if PEAK.swap(0, Ordering::Relaxed) >= 10 {
        tracing::debug!(
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed),
            kept_for_draws = KEPT_FOR_DRAWS.load(Ordering::Relaxed),
            kept_hot = KEPT_HOT.load(Ordering::Relaxed),
            made_for_driver = MADE_FOR_DRIVER.load(Ordering::Relaxed),
            kept_compute = KEPT_COMPUTE.load(Ordering::Relaxed),
            released_unasked = RELEASED.load(Ordering::Relaxed),
            not_made_blob_on_disk = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
            lasting_waits_kept = KEPT[0].load(Ordering::Relaxed),
            lasting_waits_lost = KEPT[1].load(Ordering::Relaxed),
            lasting_wait_ms = KEPT_MS.load(Ordering::Relaxed),
            created_graphics = CREATED[0].load(Ordering::Relaxed),
            created_compute = CREATED[1].load(Ordering::Relaxed),
            short_wait_episodes = SHORT[0].load(Ordering::Relaxed),
            short_wait_episode_ms = SHORT[1].load(Ordering::Relaxed),
            watchdog_feeds = FEEDS.load(Ordering::Relaxed),
            resident_gb = format_args!("{:.1}", crate::host::private_resident() as f64 / 1e9),
            workers_waiting_s = WORKER_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            workers_making_s = WORKER_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            translating_s = super::TRANSLATION_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            waiting_for_translations_s =
                super::TRANSLATION_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            "host pipelines: all made"
        );
    }
}

/// Breakable-glass alpha prepass pixel shader that crashes AMD's `amdxc64`
/// shader compiler on RX 9060 XT / 9070 XT (RDNA 3/4). Skipped automatically
/// on AMD GPUs unless `VINT_AMD_GLASS_PREPASS=1`.
const AMD_GLASS_PREPASS: &str = "cad3ecfdcdcf2a7d";

/// Shader hashes whose pipelines are skipped via `VINT_LEAVE_OUT=<hash>[,...]`.
fn leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| {
        std::env::var("VINT_LEAVE_OUT")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .collect()
    })
}

fn amd_glass_left_out(shaders: &[Arc<Shader>]) -> bool {
    static KEEP: OnceLock<bool> = OnceLock::new();
    if *KEEP.get_or_init(|| std::env::var_os("VINT_AMD_GLASS_PREPASS").is_some_and(|v| v == "1")) {
        return false;
    }
    static IS_AMD: OnceLock<bool> = OnceLock::new();
    let is_amd = *IS_AMD.get_or_init(|| crate::host::host().is_some_and(|h| h.is_amd()));
    is_amd
        && shaders
            .iter()
            .any(|s| s.hash.eq_ignore_ascii_case(AMD_GLASS_PREPASS))
}

/// Mesh program at whose `DispatchMesh` AMD's RX 9000 driver loses the device (page fault, 0x887A0006): GPU crash
/// records with breadcrumbs from RX 9000 cards stopped at it or at [`AMD_MESH_ASKED`] (the gun shop, a party's zoom).
/// Left out by default on an RX 9000 card ([`amd_leave_out`]). (Ported from a GPL-3.0 fork of this layer.)
const AMD_MESH_RX9000: &str = "06a8af4c912176a2";

/// The other mesh program such records stopped at (also the hospital scene's crash, -2005270523 = 0x887A0005):
/// left out on any AMD card by default here, as players' fix for that scene named it.
const AMD_MESH_ASKED: &str = "4cc64e0e379e2541";

/// The draw a player's card hung at in a story mission's dive (two players' crash logs stopped at it); with it
/// left out the dive played to its end.
const AMD_DIVE: &str = "d36148c34da53e8c";

/// Whether an AMD card's PCI device id is an RX 9000 card (RDNA 4: Navi 48 0x7550, Navi 44 0x7590).
fn amd_rx9000(device_id: u32) -> bool {
    device_id & 0xff00 == 0x7500
}

/// The programs `VINT_AMD_LEAVE_OUT` leaves out on an AMD card: unset or `default`, [`AMD_MESH_ASKED`] on every AMD
/// card and [`AMD_MESH_RX9000`] and [`AMD_DIVE`] too; `off` (or `0`, `none`), none; else a list of `default` and
/// 16-digit hashes. A list without `default` replaces it.
fn amd_leave_out_list(value: Option<&str>, _rx9000: bool) -> Vec<String> {
    let value = value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("default");
    if matches!(value.to_ascii_lowercase().as_str(), "off" | "0" | "none") {
        return Vec::new();
    }
    let mut list: Vec<String> = Vec::new();
    for token in value.split(',').map(|t| t.trim().to_ascii_lowercase()) {
        let adds: Vec<String> = match token.as_str() {
            // Players' crash logs: of the device removals that name the command the card stopped at, 7 of 10 stopped
            // at one of these two, on RX 7600 XT, RX 9070 and RX 9070 XT cards alike: both left out on every AMD card.
            "default" => vec![
                AMD_MESH_RX9000.to_owned(),
                AMD_MESH_ASKED.to_owned(),
                AMD_DIVE.to_owned(),
            ],
            h if h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()) => vec![token.clone()],
            _ => continue,
        };
        for add in adds {
            if !list.contains(&add) {
                list.push(add);
            }
        }
    }
    list
}

/// [`amd_leave_out_list`] for this host: none on a card that is not AMD's.
fn amd_leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| match crate::host::host().and_then(|h| h.adapter_ids()) {
        Some((0x1002, device)) => {
            let list = amd_leave_out_list(std::env::var("VINT_AMD_LEAVE_OUT").ok().as_deref(), amd_rx9000(device));
            if !list.is_empty() {
                tracing::info!(programs = ?list, "pipelines: AMD driver crash workarounds: these mesh programs are left out (VINT_AMD_LEAVE_OUT=off draws them)");
            }
            list
        }
        _ => Vec::new(),
    })
}

fn left_out(shaders: &[Arc<Shader>]) -> Option<&'static str> {
    if !leave_out().is_empty() && shaders.iter().any(|s| leave_out().contains(&s.hash)) {
        return Some("named in VINT_LEAVE_OUT");
    }
    if shaders.iter().any(|s| {
        amd_leave_out()
            .iter()
            .any(|h| s.hash.eq_ignore_ascii_case(h))
    }) {
        return Some("AMD driver crash workaround (VINT_AMD_LEAVE_OUT=off draws it)");
    }
    if amd_glass_left_out(shaders) {
        return Some(
            "AMD amdxc64 breakable-glass prepass crash workaround (VINT_AMD_GLASS_PREPASS=1 keeps it)",
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_start_counts_translation_progress_without_inflating_jobs() {
        let start = Instant::now();
        let mut watch = StartupWatch {
            activity: (307, 0),
            last_change: start,
            ..StartupWatch::new()
        };
        let at = |seconds| start + Duration::from_secs(seconds);
        assert!(!watch.observe((307, 500), at(58)));
        assert!(!watch.observe((307, 501), at(111)));
        assert!(!watch.observe((307, 501), at(171)));
        assert!(!watch.observe((308, 501), at(172)));
        assert!(watch.observe((308, 501), at(233)));
        assert!(!watch.observe((309, 501), at(234)));
        watch.idle = Duration::from_secs(300);
        assert!(!watch.observe((309, 501), at(534)));
        assert!(watch.observe((309, 501), at(535)));
    }

    /// Use a private copy as read-only input. New processes exercise the
    /// actual startup queue, driver and writer against an isolated cache.
    /// No title execution, command lists, or changes to the input cache.
    #[test]
    #[ignore = "isolated D3D12 test with VINT_LIST_BENCH_DIR and private TEMP"]
    fn pipeline_learning_device_restart() {
        use super::super::{blobs, created};
        use std::path::PathBuf;
        use std::{env, fs};
        const REPLAY: &str = "VINT_TEST_LEARNING_PID";
        let replay = env::var(REPLAY).ok().map(|s| s.parse::<u32>().unwrap());
        let pid = replay.unwrap_or_else(std::process::id);
        let dir = env::temp_dir().join(format!("vint-learn-test-{pid}"));
        vint_core::policy::ensure_outside_repo(&dir).unwrap();
        let phase = if replay.is_some() {
            assert!(dir.join("private-fixture").is_file());
            env::var("VINT_TEST_LEARNING_PHASE")
                .unwrap()
                .parse::<usize>()
                .unwrap()
        } else {
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("private-fixture"), b"").unwrap();
            0
        };
        blobs::use_pipeline_cache(dir.clone());
        assert_eq!(blobs::dir(), Some(&dir));
        static TEST_HEARTBEAT: AtomicU64 = AtomicU64::new(0);
        feed_watchdog_at(std::ptr::addr_of!(TEST_HEARTBEAT) as usize);
        crate::shader_replace::open().expect("set VINT_SHADER_REPLACE to the built replacements");
        crate::host::host().expect("D3D12 device");
        let check = |total: u64, builds: u64| {
            let deadline = Instant::now() + Duration::from_secs(60);
            while waiting() > 0 || (phase > 0 && !LISTED_QUEUED.load(Ordering::Acquire)) {
                assert!(Instant::now() < deadline, "queue did not drain");
                std::thread::sleep(Duration::from_millis(10));
            }
            let before = Progress::snapshot(0);
            let made = blobs::MADE.load(Ordering::Relaxed);
            let loaded = blobs::LOADED.load(Ordering::Relaxed);
            println!(
                "phase={phase} smooth={} {before:?} built={made} loaded={loaded}",
                smooth()
            );
            let known = if phase == 6 { 8 } else { total };
            assert_eq!(
                (before.known, before.total, before.done),
                (known, total, total)
            );
            assert_eq!(made, builds);
            assert_eq!(loaded, total - builds);
            let entries = SHARED
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .entries
                .values()
                .cloned()
                .collect::<Vec<_>>();
            assert_eq!(entries.len() as u64, total);
            for p in entries {
                assert!(p.made.get().is_some_and(Option::is_some));
                assert!(std::ptr::eq(ready(&p).unwrap(), ready(&p).unwrap()));
            }
            assert_eq!(
                Progress::snapshot(0),
                before,
                "a repeat use submitted new work"
            );
        };
        if phase > 0 {
            listed();
            let previous = phase.min(2);
            check(
                if phase == 6 { 6 } else { 4 * previous as u64 },
                u64::from(phase == 3),
            );
            if phase < 6 {
                let history = if phase == 5 { 0 } else { previous };
                assert_eq!(learned::previous().counts(), (history, history));
            }
        }
        if phase <= 1 {
            let source = PathBuf::from(env::var_os("VINT_LIST_BENCH_DIR").unwrap());
            let mut asked = Vec::new();
            for (record, listed, shaders) in created::private_examples(&source, phase) {
                let p = shared(Pending::new(shaders, listed.graphics()));
                assert_eq!(p.key(), listed.key());
                created::note(p.key(), &record, &p.shaders);
                if phase == 1 && p.computes() {
                    queue(&p);
                    assert_eq!(p.queue_state.load(Ordering::Relaxed), NOT_QUEUED);
                }
                if p.shaders.iter().any(|s| s.stage == "mesh") {
                    asked.push(shared(Pending::quad_of(&p)));
                }
                asked.push(p);
            }
            for p in &asked {
                let immediate = ready(p).is_some();
                until_made(p, Duration::from_secs(60));
                assert!(
                    p.made.get().is_some_and(Option::is_some),
                    "failed: {:?}",
                    p.shaders
                );
                println!(
                    "first request compute={} mask={} ready_on_return={immediate}",
                    p.computes(),
                    p.quad
                );
            }
            check((phase as u64 + 1) * 4, 4);
        }
        super::super::save_pipeline_cache();
        if phase < 5 {
            let records = (phase + 1).min(2);
            assert_eq!(
                learned::History::load(&dir).unwrap().counts(),
                (records, records)
            );
        }
        if replay.is_none() {
            let restart = |phase: usize| {
                let mut command = std::process::Command::new(env::current_exe().unwrap());
                command
                    .args([
                        "--exact",
                        "pipeline::make::tests::pipeline_learning_device_restart",
                        "--ignored",
                        "--nocapture",
                        "--test-threads=1",
                    ])
                    .env(REPLAY, pid.to_string())
                    .env("VINT_TEST_LEARNING_PHASE", phase.to_string())
                    .env("VINT_LAZY_COMPUTE", if phase >= 4 { "0" } else { "1" })
                    .env_remove("VINT_COMPUTE_PREWARM")
                    .env_remove("VINT_QUAD_PREWARM")
                    .env_remove("VINT_QUAD_PREWARM_ALL")
                    .env_remove("VINT_PREWARM_SEEN_QUADS");
                if phase == 6 {
                    command.env("VINT_PREWARM_SEEN_QUADS", "0");
                }
                let status = command.status().unwrap();
                assert!(status.success(), "restart failed");
            };
            restart(1); // original four + new in-game discoveries
            // Simulate lost legacy text metadata in this disposable copy.
            fs::write(dir.join("quad-pipelines.txt"), b"torn").unwrap();
            fs::write(dir.join("used-pipelines.txt"), "0".repeat(32)).unwrap();
            restart(2); // all eight eagerly loaded, no external profiles
            let blob = fs::read_dir(dir.join("blobs"))
                .unwrap()
                .flatten()
                .flat_map(|s| fs::read_dir(s.path()).unwrap().flatten())
                .find(|f| f.path().is_file())
                .unwrap();
            fs::write(blob.path(), b"damaged test blob").unwrap();
            restart(3); // exactly one rebuild
            restart(4); // repair survives, eager compute path
            // An interruption left only the use list. It identifies both
            // ordinary graphics PSOs and mask variants by their exact key.
            for name in [
                "quad-pipelines.txt",
                "drawn-pipelines.txt",
                "hot-pipelines.txt",
                "learned-pipelines-v1.bin",
            ] {
                fs::write(dir.join(name), b"torn").unwrap();
            }
            // One compute request only survives in the old slow-key file.
            // Duplicates and an unrelated full digest cannot add jobs.
            let slow = SHARED
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .entries
                .values()
                .find(|p| p.computes())
                .unwrap()
                .key
                .clone();
            let mut used = created::used();
            assert!(used.remove(&slow));
            fs::write(
                dir.join("used-pipelines.txt"),
                used.into_iter().collect::<Vec<_>>().join("\n"),
            )
            .unwrap();
            fs::write(
                dir.join("slow-compute-keys.txt"),
                format!("\n{slow}\n\n{slow}\n{}\n", "f".repeat(32)),
            )
            .unwrap();
            restart(5);
            restart(6); // explicit opt-out defers masks without losing the known count
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    #[ignore = "selects the process language, run alone with one test thread"]
    fn pipeline_panel_languages() {
        let original = vint_core::i18n::language();
        for (lang, _) in vint_core::i18n::languages() {
            vint_core::i18n::set_language(Some(lang));
            let mut progress = Progress::batch(123_456, 234_567, 345_678, 0);
            progress.shaders = Some((12_345, 23_456));
            let p = progress_panel(progress, true);
            crate::overlay::check_pipeline_panel(&p);
        }
        vint_core::i18n::set_language(Some(original));
    }

    /// Read-only replay of a private list. No translation, queue, driver or title.
    #[test]
    #[ignore = "set VINT_LIST_BENCH_DIR to a private pipeline directory"]
    fn replay_pipeline_catalog() {
        use super::super::{blobs, created};
        use std::path::PathBuf;
        let dir = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").expect("private list"));
        blobs::use_pipeline_cache(dir.clone());
        assert_eq!(blobs::dir(), Some(&dir));
        let list = created::list();
        let containers = created::container_bytes();
        assert!(!list.is_empty() && !containers.is_empty());
        let mut stored = created::ListedShaders::new(&containers);
        let quads = created::quads();
        let learned = learned::previous();
        let selected = selected_compute();
        let history = |var| {
            std::env::var_os(var)
                .map(|file| {
                    std::fs::read_to_string(file)
                        .unwrap()
                        .lines()
                        .map(str::to_owned)
                        .collect::<HashSet<String>>()
                })
                .unwrap_or_default()
        };
        let hot = history("VINT_TEST_HOT");
        let used = history("VINT_TEST_USED");
        let usage = usage();
        let prior = super::super::opening::previous();
        let mut prior_only = 0;
        let seen_only = exact_masks_enabled();
        let mut exact = 0usize;
        let mut eligible_compute = 0usize;
        let mut catalog = Catalog::default();
        let mut expected = HashSet::new();
        let mut targets = HashSet::new();
        let mut kinds = [0usize; 3];
        let mut matched = 0;
        let mut absent = 0;
        let mut history_only = 0;
        let mut hot_base = 0;
        let mut hot_quad = 0;
        let mut extra = 0;
        for listed in &list {
            let shaders = listed
                .shaders
                .iter()
                .map(|(stage, hash)| stored.resolve(stage, hash));
            let Some(shaders) = shaders.collect::<Option<Vec<_>>>() else {
                absent += 1;
                continue;
            };
            let pending = Pending::new(shaders, listed.graphics());
            let key = pending.key().to_owned();
            let previous = pending.graphics.is_some()
                && !pending.computes()
                && (quads.contains(&key) || learned.mask(&key));
            let recovered =
                !previous && pending.graphics.is_some() && !pending.computes() && usage.mask(&key);
            let recorded = previous || recovered;
            let p = catalog.share(pending, recorded);
            if !expected.insert(key.clone()) {
                continue;
            }
            let kind = if p.computes() {
                matched += usize::from(selected.contains(&key));
                prior_only += usize::from(
                    prior.contains(&key)
                        && !usage.used.contains(&key)
                        && !selected.contains(&key)
                        && !learned.compute(&key),
                );
                eligible_compute += usize::from(
                    selected.contains(&key)
                        || learned.compute(&key)
                        || was_used(&key)
                        || prior.contains(&key),
                );
                0
            } else if p.shaders.iter().any(|s| s.stage == "mesh") {
                1
            } else {
                2
            };
            kinds[kind] += 1;
            hot_base += usize::from(hot.contains(&key));
            if let Some(g) = p.graphics.as_ref().filter(|_| !p.computes()) {
                let q = quad_key(&key);
                hot_quad += usize::from(hot.contains(&q));
                if recorded {
                    exact += usize::from(room_for_mask(seen_only, false, exact));
                    history_only += usize::from(recovered);
                    expected.insert(q);
                    targets.insert(g.target_set());
                } else if hot.contains(&q) || used.contains(&q) {
                    history_only += 1;
                }
            }
        }
        assert_eq!(catalog.known(), expected.len() as u64);
        let before = catalog.known();
        for (key, p) in &catalog.entries {
            if let Some(g) = &p.graphics {
                extra += usize::from(!p.computes() && targets.contains(&g.target_set()));
            }
            assert_eq!(key, p.key());
        }
        let understood = catalog.quad_bases.clone();
        for key in understood {
            let p = Pending::quad_of(&catalog.entries[&key]);
            catalog.share(p, false);
        }
        assert_eq!(catalog.known(), before);
        println!(
            "catalog records={} missing={absent} compute={} mesh={} other={} variants={} known={before} matched_compute={matched} selected={} hot_base={hot_base} hot_quad={hot_quad} history_only_variants={history_only} broad_candidates={extra} exact_mask_matches={exact} eligible_compute={eligible_compute} prior_only={prior_only}",
            list.len(),
            kinds[0],
            kinds[1],
            kinds[2],
            catalog.quad_bases.len(),
            selected.len()
        );
    }

    fn example(stage: &'static str) -> Pending {
        Pending::new(
            vec![super::super::shader(stage, stage.as_bytes())],
            (stage != "compute").then(Box::default),
        )
    }

    #[test]
    fn pipeline_osd_counts_history_and_live_discoveries_once_in_either_order() {
        for live_first in [true, false] {
            let mut catalog = Catalog::default();
            let mesh = catalog.share(example("mesh"), false);
            assert_eq!(catalog.known(), 1);
            if live_first {
                catalog.share(Pending::quad_of(&mesh), false);
            }
            let replay = catalog.share(example("mesh"), true);
            assert!(Arc::ptr_eq(&mesh, &replay));
            assert_eq!(catalog.known(), 2);
            // A recorded variant need not be allocated or queued at startup.
            assert_eq!(catalog.entries.len(), if live_first { 2 } else { 1 });
            for _ in 0..3 {
                catalog.share(Pending::quad_of(&mesh), false);
                catalog.share(example("mesh"), true);
                catalog.share(example("compute"), true);
                catalog.share(example("vertex"), false);
            }
            assert_eq!(catalog.known(), 4);
            catalog.share(Pending::new(Vec::new(), None), true);
            assert_eq!(catalog.known(), 4);
        }
    }

    #[test]
    fn pipeline_osd_counts_work_separately_from_unique_states() {
        let mut catalog = Catalog::default();
        let mut queue = Queue::new();
        let p = catalog.share(example("mesh"), true);
        assert_eq!(queue.push(&p, QUEUED), Some(true));
        assert_eq!(queue.push(&p, REQUESTED), Some(false));
        assert_eq!(queue.push(&p, REQUESTED), None);
        // Recreating a warmed, released graphics state is another job for the same key.
        p.warmed.store(true, Ordering::Relaxed);
        p.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
        assert_eq!(queue.push(&p, REQUESTED), Some(true));
        assert_eq!(catalog.known(), 2);
        // A terminal failure still consumes its job without creating a new key.
        assert!(p.made.set(None).is_ok());
        assert!(Arc::ptr_eq(&catalog.share(example("mesh"), false), &p));
        assert_eq!(catalog.known(), 2);
    }

    #[test]
    fn pipeline_osd_includes_work_finished_before_the_first_sample() {
        let initial = Progress::batch(55, 60, 90, 0);
        assert_eq!((initial.done, initial.total, initial.known), (55, 60, 90));
        let drained = Progress::batch(60, 60, 90, 0);
        assert_eq!((drained.done, drained.total), (60, 60));
        let next = Progress::batch(61, 70, 92, drained.done);
        assert_eq!((next.done, next.total, next.known), (1, 10, 92));
        assert_eq!(Progress::batch(70, 69, 92, 60).total, 10);
    }

    #[test]
    fn shader_work_is_visible_while_pipeline_count_is_stationary() {
        let mut progress = Progress::batch(67, 93_671, 94_890, 0);
        for (done, expected) in [(0, "0 / 19102"), (7_288, "7288 / 19102")] {
            progress.shaders = Some((done, 19_102));
            let panel = progress_panel(progress, true);
            assert_eq!(panel.rows[0].spans[1].text, "67 / 93671");
            assert_eq!(panel.rows[2].spans[1].text, "94890");
            assert!(
                panel
                    .rows
                    .iter()
                    .any(|row| row.spans.iter().any(|s| s.text == expected))
            );
        }
    }

    #[test]
    fn pipeline_osd_distinguishes_the_catalog_from_the_meter() {
        use crate::overlay::Band;
        let panel = progress_panel(Progress::batch(45, 60, 94_400, 0), true);
        assert_eq!(panel.rows[0].spans[1].text, "45 / 60");
        assert!(matches!(&panel.rows[1].band, Band::Meter { parts, .. }
            if parts[0].0 == 49_151));
        assert_eq!(panel.rows[2].spans[1].text, "94400");
        assert_eq!(panel.rows.len(), 4);
        let later = progress_panel(Progress::batch(60, 60, 94_401, 0), false);
        assert_eq!(later.rows.len(), 3);
        assert_eq!(later.rows[2].spans[1].text, "94401");
        let empty = progress_panel(Progress::batch(0, 0, 0, 0), true);
        assert!(
            empty.rows[0]
                .spans
                .iter()
                .all(|s| !s.text.contains("0 / 0"))
        );
        assert!(matches!(&empty.rows[1].band, Band::Meter { parts, .. } if parts[0].0 == 0));
    }

    #[test]
    fn profile_quad_requires_the_exact_variant_of_a_graphics_pipeline() {
        let base = "0123456789abcdef0123456789abcdef";
        let variant = "04f8b1f317baa8278a5ce510b63d6af2";
        let profile = super::parse_prewarm_profile(variant).unwrap();
        assert!(super::profile_quad(true, base, &profile));
        assert!(!super::profile_quad(false, base, &profile));
        assert!(!super::profile_quad(true, variant, &profile));
        assert!(!super::profile_quad(
            true,
            base,
            &super::parse_prewarm_profile(base).unwrap()
        ));
        assert!(!super::profile_quad(true, base, &Default::default()));
    }

    #[test]
    fn learned_mask_limits_and_history_require_an_exact_graphics_key() {
        let parent = "0123456789abcdef0123456789abcdef";
        let mut usage = Usage {
            used: HashSet::from([parent.to_owned()]),
            drawn: HashSet::new(),
            hot: Vec::new(),
        };
        assert!(usage.graphics(parent));
        assert!(!usage.mask(parent));
        usage.used.insert(quad_key(parent));
        assert!(usage.mask(parent));
        assert!(room_for_mask(true, false, 1024));
        assert!(room_for_mask(true, false, MAX_AUTO_MASKS - 1));
        assert!(!room_for_mask(true, false, MAX_AUTO_MASKS));
        assert!(!room_for_mask(false, false, 0));
        assert!(!room_for_mask(true, true, 0));
    }

    #[test]
    fn prewarm_quad_obeys_history_and_legacy_mode() {
        for bits in 0u8..32 {
            let g = bits & 1 != 0;
            let matching = bits & 2 != 0;
            let all = bits & 4 != 0;
            let selective = bits & 8 != 0;
            let seen = bits & 16 != 0;
            let expected = match (g, all, selective) {
                (false, _, _) | (_, false, false) => false,
                (true, true, false) => matching,
                (true, false, true) => seen,
                (true, true, true) => matching || seen,
            };
            assert_eq!(
                super::prewarm_quad(g, matching, all, selective, seen),
                expected
            );
        }
    }

    #[test]
    fn parse_wait_budget_handles_opt_in_values() {
        assert_eq!(parse_wait_budget(None), None);
        assert_eq!(parse_wait_budget(Some("")), None);
        assert_eq!(parse_wait_budget(Some("0")), None);
        assert_eq!(parse_wait_budget(Some(" 0 ")), None);
        assert_eq!(parse_wait_budget(Some("-5")), None);
        assert_eq!(parse_wait_budget(Some("invalid")), None);
        assert_eq!(parse_wait_budget(Some("8")), Some(Duration::from_millis(8)));
        assert_eq!(
            parse_wait_budget(Some(" 12 ")),
            Some(Duration::from_millis(12))
        );
    }

    #[test]
    fn cold_driver_policy_keeps_drawn_graphics_only() {
        assert_eq!(parse_cold_driver(None), ColdDriver::Drawn);
        assert_eq!(parse_cold_driver(Some("off")), ColdDriver::Off);
        assert_eq!(parse_cold_driver(Some("all")), ColdDriver::All);
        assert!(warms_driver_for(ColdDriver::Drawn, false, true, || true));
        assert!(!warms_driver_for(ColdDriver::Drawn, false, true, || false));
        assert!(!warms_driver_for(ColdDriver::Off, false, true, || true));
        assert!(!warms_driver_for(ColdDriver::Drawn, false, false, || true));
        assert!(!warms_driver_for(ColdDriver::All, true, true, || true));
        assert!(warms_driver_for(ColdDriver::All, false, true, || false));
    }

    #[test]
    fn hot_cap_accepts_limits_off_and_unlimited() {
        assert_eq!(parse_hot_max(None), DEFAULT_HOT_MAX);
        assert_eq!(parse_hot_max(Some(" ")), DEFAULT_HOT_MAX);
        assert_eq!(parse_hot_max(Some("off")), 0);
        assert_eq!(parse_hot_max(Some("0")), 0);
        assert_eq!(parse_hot_max(Some("256")), 256);
        assert_eq!(parse_hot_max(Some("all")), usize::MAX);
        assert_eq!(parse_hot_max(Some("invalid")), DEFAULT_HOT_MAX);
    }

    #[test]
    fn drawn_policy_and_commit_floor_match_the_ported_defaults() {
        assert!(default_on(None));
        assert!(default_on(Some("on")));
        for raw in ["0", "off", "false", "no"] {
            assert!(!default_on(Some(raw)));
        }
        assert!(!drawn_commit_headroom_low(DRAWN_LOW_COMMIT_HEADROOM_BYTES));
        assert!(drawn_commit_headroom_low(
            DRAWN_LOW_COMMIT_HEADROOM_BYTES - 1
        ));
        assert!(size_of::<MemoryStatusEx>() == 64);
    }
}

// Optional compute and quad variant profiles use the same bounded format.
// Only existing creations qualify. Never fabricate usage or cache records.
fn parse_prewarm_profile(body: &str) -> Option<HashSet<String>> {
    let mut keys = HashSet::new();
    for row in body.lines().map(str::trim).filter(|row| !row.is_empty()) {
        if row.len() != 32 || !row.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        keys.insert(row.to_ascii_lowercase());
        if keys.len() > 1024 {
            return None;
        }
    }
    Some(keys)
}

fn selected_compute() -> &'static HashSet<String> {
    static KEYS: OnceLock<HashSet<String>> = OnceLock::new();
    KEYS.get_or_init(|| read_profile("VINT_COMPUTE_PREWARM"))
}

fn read_profile(variable: &str) -> HashSet<String> {
    let Some(path) = std::env::var_os(variable) else {
        return HashSet::new();
    };
    let read = || -> Option<HashSet<String>> {
        use std::io::Read;
        let mut body = String::new();
        std::fs::File::open(path)
            .ok()?
            .take(65537)
            .read_to_string(&mut body)
            .ok()?;
        if body.len() > 65536 {
            return None;
        }
        parse_prewarm_profile(&body)
    };
    read().unwrap_or_else(|| {
        tracing::warn!(
            "{variable}: unreadable, malformed or oversized profile, using normal preload"
        );
        HashSet::new()
    })
}

#[cfg(test)]
#[test]
fn compute_profile_requires_full_bounded_keys() {
    let key = "12345678abcdef0012345678abcdef00";
    let input = format!("{key}\r\n{}\n", key.to_uppercase());
    let set = parse_prewarm_profile(&input).unwrap();
    assert_eq!(set.len(), 1);
    assert!(set.contains(key));
    assert!(parse_prewarm_profile(&format!("{key}\n12345678abcdef00")).is_none());
    assert!(parse_prewarm_profile(&"x".repeat(32)).is_none());
    let too_many: String = (0..1025).map(|i| format!("{i:032x}\n")).collect();
    assert!(parse_prewarm_profile(&too_many).is_none());
}

#[test]
fn runtime_v7_pending_promotion_preserves_work_and_fifo_peers() {
    let mut q = Queue::new();
    let ps = [(); 3].map(|_| Arc::new(Pending::new(Vec::new(), None)));
    for p in &ps { assert_eq!(q.push(p, REQUESTED), Some(true)); }
    q.expedite(&ps[2]);
    q.expedite(&ps[2]);
    assert_eq!(q.requested.len(), 3);
    for i in [2, 0, 1] {
        assert!(Arc::ptr_eq(&q.requested.pop_front().unwrap(), &ps[i]));
    }
}
