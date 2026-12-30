//! The forced load's runtime (diagnostic build only, feature
//! `chunk-probe-all`): the update hook, the module discovery over the
//! engine's registry and the batch loop over the engine's own request and
//! release (module docs: `probe_all`).

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use enginehook_contract::refusal::{Refusal, stop};

use super::probe_all::{
    BATCH, BATCH_TICKS, Cursor, Gameplay, NO_MODULES, SCAN, SETTLE_TICKS, Slots, Tally, next_batch,
};
use super::probe_all_install::{Layout, Plan, SEAM};

const UNARMED: Refusal = Refusal::new("chunk-probe-all-unarmed");

type Update = unsafe extern "system" fn(*mut c_void, *mut c_void);
type MakeHandle = unsafe extern "system" fn(u32, *mut u32, u32);
type Request = unsafe extern "system" fn(u32, u16, u32);
type ClearFlags = unsafe extern "system" fn(u32, u8);
type Remove = unsafe extern "system" fn(u32);
type Requested = unsafe extern "system" fn(u32) -> u8;
type Loaded = unsafe extern "system" fn(*const u32) -> u8;

/// The plan as absolute addresses and the engine's functions.
struct Runtime {
    image_base: usize,
    plan: Plan,
    update: Update,
    make_handle: MakeHandle,
    request: Request,
    clear_flags: ClearFlags,
    remove: Remove,
    requested: Requested,
    loaded: Loaded,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static GAMEPLAY: Mutex<Gameplay> = Mutex::new(Gameplay::new());
static DRIVER: Mutex<Driver> = Mutex::new(Driver::new());
/// Batches released (progress lines every [`PROGRESS_EVERY`]).
static BATCHES: AtomicUsize = AtomicUsize::new(0);
const PROGRESS_EVERY: usize = 64;
/// Updates between two reader summaries.
const SUMMARY_TICKS: u32 = 7200;

/// Sets the runtime from the decoded rows (install, before the patch).
pub(super) fn arm(image_base: usize, plan: Plan) {
    // SAFETY: each RVA is a call target decoded from a verified row of this
    // image; the signatures are the engine's.
    let runtime = unsafe {
        Runtime {
            image_base,
            update: std::mem::transmute::<usize, Update>(image_base + plan.update),
            make_handle: std::mem::transmute::<usize, MakeHandle>(image_base + plan.make_handle),
            request: std::mem::transmute::<usize, Request>(image_base + plan.request),
            clear_flags: std::mem::transmute::<usize, ClearFlags>(image_base + plan.clear_flags),
            remove: std::mem::transmute::<usize, Remove>(image_base + plan.remove),
            requested: std::mem::transmute::<usize, Requested>(image_base + plan.requested),
            loaded: std::mem::transmute::<usize, Loaded>(image_base + plan.loaded),
            plan,
        }
    };
    let _ = RUNTIME.set(runtime);
}

/// The loading-screen context changed (`loading_screens::set_context`).
pub(crate) fn loading_context(context: u32) {
    if let Some(runtime) = RUNTIME.get() {
        let (min, max) = runtime.plan.gameplay_after;
        GAMEPLAY.lock().unwrap_or_else(|p| p.into_inner()).set(context, min, max);
    }
}

/// The hook of the streaming update's call: one driver step, then the
/// engine's own update.
pub(super) extern "system" fn update(engine: *mut c_void, stats: *mut c_void) {
    let Some(runtime) = RUNTIME.get() else { stop(SEAM, UNARMED) };
    let gameplay = GAMEPLAY.lock().map(|g| g.active()).unwrap_or(false);
    if gameplay && let Ok(mut driver) = DRIVER.try_lock() {
        driver.step(runtime);
    }
    // SAFETY: the engine's update with the arguments its caller passed.
    unsafe { (runtime.update)(engine, stats) }
}

/// One driven module.
struct Module {
    store: u8,
    at: usize,
    base: u32,
    tally: Tally,
}

/// A module's slots read live through the pool template's fields.
struct Live<'a> {
    at: usize,
    layout: &'a Layout,
}

impl Slots for Live<'_> {
    fn count(&self) -> u32 {
        // SAFETY: a registered module (the registry's own entry).
        let (pool, count) = unsafe {
            (
                *((self.at + self.layout.pool) as *const usize),
                *((self.at + self.layout.count) as *const u32),
            )
        };
        if pool == 0 { 0 } else { count }
    }

    fn occupied(&self, slot: u32) -> bool {
        // SAFETY: `slot < count`; the bitmap holds `count` bits.
        unsafe {
            let bitmap = *((self.at + self.layout.bitmap) as *const usize);
            bitmap != 0 && *((bitmap + (slot as usize >> 3)) as *const u8) & (1 << (slot & 7)) != 0
        }
    }
}

struct Item {
    handle: u32,
    loaded: bool,
}

struct Flight {
    module: usize,
    items: Vec<Item>,
    ticks: u32,
    last: bool,
    slot: u32,
}

enum Phase {
    Settle(u32),
    Run,
    Done,
}

struct Driver {
    phase: Phase,
    modules: Vec<Module>,
    cursor: Cursor,
    flight: Option<Flight>,
    ticks: u32,
}

impl Driver {
    const fn new() -> Self {
        Self { phase: Phase::Settle(0), modules: Vec::new(), cursor: Cursor { module: 0, slot: 0 }, flight: None, ticks: 0 }
    }

    fn step(&mut self, rt: &Runtime) {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks % SUMMARY_TICKS == 0 {
            super::probe::summary();
        }
        match self.phase {
            Phase::Settle(ticks) if ticks < SETTLE_TICKS => self.phase = Phase::Settle(ticks + 1),
            Phase::Settle(_) => {
                self.modules = discover(rt);
                if self.modules.is_empty() {
                    tracing::error!(target: "enginehook::chunk_probe", "chunk-probe-all refusal={NO_MODULES}");
                    self.phase = Phase::Done;
                } else {
                    self.phase = Phase::Run;
                }
            }
            Phase::Run => self.run(rt),
            Phase::Done => {}
        }
    }

    fn run(&mut self, rt: &Runtime) {
        if let Some(flight) = self.flight.as_mut() {
            flight.ticks += 1;
            for item in flight.items.iter_mut().filter(|item| !item.loaded) {
                // SAFETY: the engine's own test with a handle it made.
                item.loaded = unsafe { (rt.loaded)(&item.handle) } != 0;
            }
            if flight.items.iter().all(|item| item.loaded) || flight.ticks >= BATCH_TICKS {
                let flight = self.flight.take().expect("in flight");
                self.release(rt, flight);
            }
            return;
        }
        let views: Vec<Live<'_>> =
            self.modules.iter().map(|module| Live { at: module.at, layout: &rt.plan.layout }).collect();
        let Some(batch) = next_batch(&mut self.cursor, &views, BATCH, SCAN) else {
            tracing::warn!(target: "enginehook::chunk_probe", modules = self.modules.len(), "chunk-probe-all done");
            super::probe::summary();
            self.phase = Phase::Done;
            return;
        };
        let module = &mut self.modules[batch.module];
        let mut items = Vec::with_capacity(batch.slots.len());
        for &slot in &batch.slots {
            let mut handle = 0;
            // SAFETY: the engine's own functions, on its streaming thread,
            // before its update, with no engine lock held.
            unsafe {
                (rt.make_handle)(module.base, &mut handle, slot);
                if (rt.requested)(handle) != 0 || (rt.loaded)(&handle) != 0 {
                    module.tally.busy += 1;
                    continue;
                }
                (rt.request)(handle, rt.plan.category, rt.plan.flags);
            }
            module.tally.requested += 1;
            items.push(Item { handle, loaded: false });
        }
        let slot = batch.slots.last().copied().unwrap_or(0);
        let flight = Flight { module: batch.module, items, ticks: 0, last: batch.last, slot };
        if flight.items.is_empty() {
            self.release(rt, flight);
        } else {
            self.flight = Some(flight);
        }
    }

    /// Gives the batch back the engine's way, then tallies and logs.
    fn release(&mut self, rt: &Runtime, flight: Flight) {
        let module = &mut self.modules[flight.module];
        for item in &flight.items {
            // SAFETY: the engine's release of a slot this driver asked.
            unsafe {
                (rt.clear_flags)(item.handle, rt.plan.mask);
                (rt.remove)(item.handle);
            }
            if item.loaded {
                module.tally.placed += 1;
            } else {
                module.tally.timedout += 1;
            }
        }
        let batches = BATCHES.fetch_add(1, Ordering::Relaxed) + 1;
        let t = module.tally;
        let live = Live { at: module.at, layout: &rt.plan.layout };
        if flight.last {
            tracing::warn!(
                target: "enginehook::chunk_probe",
                "chunk-probe-all store={} module=0x{:x} slots={} requested={} placed={} busy={} timedout={} done",
                module.store, module.at, live.count(), t.requested, t.placed, t.busy, t.timedout
            );
        } else if batches % PROGRESS_EVERY == 0 {
            tracing::info!(
                target: "enginehook::chunk_probe",
                "chunk-probe-all store={} module=0x{:x} slot={}/{} requested={} placed={} busy={} timedout={}",
                module.store, module.at, flight.slot, live.count(), t.requested, t.placed, t.busy, t.timedout
            );
        }
    }
}

/// Every registered module whose place (vtable slot 3) is a store row's,
/// ordered by store.
fn discover(rt: &Runtime) -> Vec<Module> {
    let layout = &rt.plan.layout;
    let mut modules = Vec::new();
    // SAFETY: the registry's own count and array (rows `registry_*`), read
    // on the streaming thread that owns it.
    unsafe {
        let count = usize::from(*((rt.image_base + rt.plan.registry_count) as *const u16));
        let array = *((rt.image_base + rt.plan.registry_array) as *const usize);
        for index in 0..if array == 0 { 0 } else { count } {
            let at = *((array + index * layout.entry_stride) as *const usize);
            if at == 0 {
                continue;
            }
            let vtable = *(at as *const usize);
            let place = (*((vtable + layout.place_slot) as *const usize)).wrapping_sub(rt.image_base);
            if let Some(&(_, store)) = rt.plan.stores.iter().find(|(rva, _)| *rva == place) {
                let base = *((at + layout.base) as *const u32);
                modules.push(Module { store, at, base, tally: Tally::default() });
            }
        }
    }
    modules.sort_by_key(|module| (module.store, module.at));
    for module in &modules {
        tracing::warn!(
            target: "enginehook::chunk_probe",
            "chunk-probe-all store={} module=0x{:x} base={} slots={} queued",
            module.store,
            module.at,
            module.base,
            Live { at: module.at, layout }.count()
        );
    }
    modules
}
