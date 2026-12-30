//! The title's per-frame budgets at the end of the frame, second by second
//! (`title-budgets.tsv`).

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};

use super::install::Fact;

const HEADER: &str = "t_s\tbudget\tlimit\tframes\tlast\tmean\tpeak\tfull\trefused\trefused_bytes\n";

/// The title's functions, by `install`.
pub(super) static SKIN_RESET: AtomicUsize = AtomicUsize::new(0);
pub(super) static SKIN_TAKE: AtomicUsize = AtomicUsize::new(0);
pub(super) static SCENE_BEGIN: AtomicUsize = AtomicUsize::new(0);
pub(super) static MOVING_TAKE: AtomicUsize = AtomicUsize::new(0);
/// The address of each fact.
pub(super) static AT: [AtomicUsize; Fact::COUNT] = [const { AtomicUsize::new(0) }; Fact::COUNT];

/// One budget over the frames of a second.
pub(super) struct Budget {
    name: &'static str,
    sums: [AtomicU64; 7],
}

const LIMIT: usize = 0;
const FRAMES: usize = 1;
const LAST: usize = 2;
const SUM: usize = 3;
const PEAK: usize = 4;
const FULL: usize = 5;
const REFUSED: usize = 6;

impl Budget {
    pub(super) const fn new(name: &'static str) -> Self {
        Self { name, sums: [const { AtomicU64::new(0) }; 7] }
    }

    /// The value a frame ended with. The title's own check decides what full
    /// is: a counter it could no longer raise stands at the limit or past it.
    pub(super) fn frame(&self, value: u64, limit: u64) {
        self.sums[LIMIT].store(limit, Relaxed);
        self.sums[LAST].store(value, Relaxed);
        self.sums[SUM].fetch_add(value, Relaxed);
        self.sums[PEAK].fetch_max(value, Relaxed);
        self.sums[FULL].fetch_add(u64::from(limit != 0 && value >= limit), Relaxed);
        self.sums[FRAMES].fetch_add(1, Relaxed);
    }

    /// The second's row, and starts the next one; `None` without a frame.
    pub(super) fn row(&self, second: u64, refused: [u64; 2], out: &mut String) {
        let take = |i: usize| self.sums[i].swap(0, Relaxed);
        let frames = take(FRAMES);
        let (limit, last) = (self.sums[LIMIT].load(Relaxed), self.sums[LAST].load(Relaxed));
        let (sum, peak, full, own) = (take(SUM), take(PEAK), take(FULL), take(REFUSED));
        if frames != 0 {
            let [times, bytes] = refused;
            let _ = writeln!(out, "{second}\t{}\t{limit}\t{frames}\t{last}\t{}\t{peak}\t{full}\t{}\t{bytes}", self.name, sum / frames, times + own);
        }
    }
}

static SKIN: [Budget; 3] = [Budget::new("skin-first-buffer"), Budget::new("skin-second-buffer"), Budget::new("skin-asked")];
static MOVING: [Budget; 3] = [Budget::new("rt-moving-rows"), Budget::new("rt-moving-objects"), Budget::new("rt-moving-third")];
static HAIR: [Budget; 2] = [Budget::new("rt-hair-first"), Budget::new("rt-hair-second")];
static AREA: Budget = Budget::new("rt-area-planned");
/// One batch of the title's bottom-level builds in its scratch buffer; refused
/// are the batches the title ended because the next build did not fit.
static SCRATCH: Budget = Budget::new("rt-scratch-batch");
/// The option (1) and the buffers (2) of the meshes with 35 MiB of their own:
/// the title uses them only when both are set, 3 of 3.
static MESH: Budget = Budget::new("mesh-buffers-on");
/// Records of the geometry the card makes; the title gives no limit here.
static CARD_GEOMETRY: Budget = Budget::new("card-geometry-records");
/// The title's nine streaming budgets, one look a second.
static KINDS: [Budget; 9] = [
    Budget::new("streaming-kind-0"),
    Budget::new("streaming-kind-1"),
    Budget::new("streaming-kind-2"),
    Budget::new("streaming-kind-3"),
    Budget::new("streaming-kind-4"),
    Budget::new("streaming-kind-5"),
    Budget::new("streaming-kind-6"),
    Budget::new("streaming-kind-7-people"),
    Budget::new("streaming-kind-8"),
];
/// Times and bytes the title was refused skinning room; times for a moving object.
static SKIN_REFUSED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static MOVING_REFUSED: AtomicU64 = AtomicU64::new(0);

fn at(fact: Fact) -> usize {
    AT[fact as usize].load(Relaxed)
}

/// # Safety
/// The fact names an aligned word of the title, set by `install`.
unsafe fn word(fact: Fact) -> u64 {
    // SAFETY: by contract.
    u64::from(unsafe { (at(fact) as *const u32).read_volatile() })
}

/// # Safety
/// As [`word`], for a 64-bit one; `index` is in the title's array.
unsafe fn long(fact: Fact, index: usize) -> u64 {
    // SAFETY: by contract.
    unsafe { (at(fact) as *const u64).add(index).read_volatile() }
}

/// # Safety
/// As [`word`], for a flag.
unsafe fn flag(fact: Fact) -> bool {
    // SAFETY: by contract.
    unsafe { (at(fact) as *const u8).read_volatile() == 1 }
}

/// A batch of builds that ended with `bytes` of the title's scratch in use.
pub fn scratch_batch(bytes: u64, limit: u64, split: bool) {
    SCRATCH.frame(bytes, limit);
    SCRATCH.sums[REFUSED].fetch_add(u64::from(split), Relaxed);
}

/// The title empties the skinning counters, once a frame.
pub(super) extern "system" fn skin_reset() -> u8 {
    // SAFETY: verified facts, set before the hook could run.
    unsafe {
        let (first, second) = (word(Fact::SkinFirstLimit), word(Fact::SkinSecondLimit));
        // A refused add stays in the title's counters: a value may pass its limit.
        SKIN[0].frame(word(Fact::SkinFirst), first);
        SKIN[1].frame(word(Fact::SkinSecond), second);
        SKIN[2].frame(word(Fact::SkinAsked), first + second);
        MESH.frame(u64::from(flag(Fact::MeshOption)) | u64::from(flag(Fact::MeshMade)) << 1, 3);
        CARD_GEOMETRY.frame(word(Fact::CardGeometry), 0);
        std::mem::transmute::<usize, extern "system" fn() -> u8>(SKIN_RESET.load(Relaxed))()
    }
}

/// Room for one skinned mesh, -1 for none.
pub(super) extern "system" fn skin_take(place: *mut u8, bytes: u32, other: u32) -> i64 {
    // SAFETY: the verified function, set before the hook could run.
    let answer =
        unsafe { std::mem::transmute::<usize, extern "system" fn(*mut u8, u32, u32) -> i64>(SKIN_TAKE.load(Relaxed)) }(place, bytes, other);
    if answer as u32 == u32::MAX {
        SKIN_REFUSED[0].fetch_add(1, Relaxed);
        SKIN_REFUSED[1].fetch_add(u64::from(bytes), Relaxed);
    }
    answer
}

/// With `begin` the title empties the counters of the ray tracing scene, once
/// for each scene it builds.
pub(super) extern "system" fn scene_begin(begin: u8, other: u64) {
    if begin != 0 {
        // SAFETY: as for `skin_reset`; the slot is 0 or 1.
        unsafe {
            MOVING[0].frame(word(Fact::MovingRows), word(Fact::MovingRowsLimit));
            let wide = (at(Fact::MovingWide) as *const u8).read_volatile() != 0;
            MOVING[1].frame(word(Fact::MovingObjects), if wide { 1024 } else { 384 });
            MOVING[2].frame(word(Fact::MovingThird), word(Fact::MovingThirdLimit));
            HAIR[0].frame(word(Fact::HairFirst), word(Fact::HairFirstLimit));
            HAIR[1].frame(word(Fact::HairSecond), word(Fact::HairSecondLimit));
            AREA.frame(long(Fact::AreaPlanned, 0), long(Fact::AreaEnd, 0).saturating_sub(long(Fact::AreaStart, 0)));
            // The slot the title is about to empty holds the refusals since it
            // last began on that slot.
            let slot = word(Fact::AreaSlot) as usize & 1;
            AREA.sums[REFUSED].fetch_add(long(Fact::AreaRefused, slot), Relaxed);
        }
    }
    // SAFETY: the verified function, set before the hook could run.
    let original = unsafe { std::mem::transmute::<usize, extern "system" fn(u8, u64)>(SCENE_BEGIN.load(Relaxed)) };
    original(begin, other);
}

/// Whether one more moving object fits.
pub(super) extern "system" fn moving_take(rows: u32, other: u32) -> u8 {
    // SAFETY: the verified function, set before the hook could run.
    let fits = unsafe { std::mem::transmute::<usize, extern "system" fn(u32, u32) -> u8>(MOVING_TAKE.load(Relaxed)) }(rows, other);
    if fits == 0 {
        MOVING_REFUSED.fetch_add(1, Relaxed);
    }
    fits
}

fn rows(second: u64) -> String {
    let mut out = String::new();
    let skin = [0, 1].map(|i| SKIN_REFUSED[i].swap(0, Relaxed));
    let moving = [MOVING_REFUSED.swap(0, Relaxed), 0];
    for (budget, refused) in SKIN.iter().zip([[0; 2], [0; 2], skin]).chain(MOVING.iter().zip([[0; 2], moving, [0; 2]])) {
        budget.row(second, refused, &mut out);
    }
    if at(Fact::SetsUsed) != 0 {
        for (i, kind) in KINDS.iter().enumerate() {
            // SAFETY: the title's two tables of nine words, set by `install`.
            unsafe { kind.frame(long(Fact::SetsUsed, i), long(Fact::SetsBudget, i)) };
        }
    }
    for budget in HAIR.iter().chain([&AREA, &SCRATCH, &MESH, &CARD_GEOMETRY]).chain(&KINDS) {
        budget.row(second, [0; 2], &mut out);
    }
    out
}

/// Starts the writer of `path`: a row a second for each budget in use.
pub fn start(path: PathBuf) {
    let spawned = std::thread::Builder::new().name("title-budgets".into()).spawn(move || {
        let Ok(mut file) = std::fs::File::create(&path) else { return };
        let _ = file.write_all(HEADER.as_bytes());
        for second in 1.. {
            std::thread::sleep(std::time::Duration::from_secs(1));
            if file.write_all(rows(second).as_bytes()).is_err() {
                return;
            }
        }
    });
    if let Err(error) = spawned {
        enginehook_contract::elog!(perf, warn, "title budgets not started: {error}");
    }
}
