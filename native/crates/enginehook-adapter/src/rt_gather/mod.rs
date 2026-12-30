//! Seam `list/rt-gather`: the walk that turns a ray-tracing scene's
//! entities into instances is ours (`enginehook-rt-gather`), in the title's
//! place at its one call. Our walk looks at a block of records (reads
//! only) and commits it in the title's order through the title's own
//! functions; a helper thread of ours looks at blocks ahead of the walk's
//! thread, the commit never leaves that thread. The answer, the calls and
//! their order are the title's.
//!
//! On unless the settings file says `rt_gather = off`: then no row is
//! installed and the title's walk stands as it was. The measuring build
//! can also run the title's walk timed, ours beside it call by call, or
//! both by turns (`measure`).

mod hand;
mod helpers;
mod install;
#[cfg(feature = "telemetry")]
mod measure;
mod ours;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use enginehook_rt_gather::compare::ARMS;
use enginehook_rt_gather::fade::{fade, Fades};
use enginehook_rt_gather::head::Tangent;
use enginehook_rt_gather::mem::{Memory, Process};
use enginehook_rt_gather::title::Title;
use enginehook_rt_gather::world::World;

pub use install::{audit, install, install_table, Mode};
#[cfg(feature = "telemetry")]
pub use measure::{start, COUNTERS};

/// Seam of the walk.
pub const SEAM: &str = "list/rt-gather";

/// Records of a block: looked at together, then committed.
const BLOCK: u32 = 64;

/// The title's functions (absolute), set by `install`: its walk, "find or
/// make the geometry", "add an instance", the function of each arm (in the
/// order of [`ARMS`]), "near", the walk's last one and the row of the
/// tagged kinds.
static WALK: AtomicUsize = AtomicUsize::new(0);
static GEOMETRY: AtomicUsize = AtomicUsize::new(0);
static INSTANCE: AtomicUsize = AtomicUsize::new(0);
static GIVEN: [AtomicUsize; ARMS.len()] = [const { AtomicUsize::new(0) }; ARMS.len()];
static PART: AtomicUsize = AtomicUsize::new(0);
static NEAR: AtomicUsize = AtomicUsize::new(0);
static TAIL: AtomicUsize = AtomicUsize::new(0);
static TAGGED: AtomicUsize = AtomicUsize::new(0);
/// What the walk's row names, as absolute addresses.
static PLACES: OnceLock<Places> = OnceLock::new();

type GeometryFn = extern "system" fn(
    usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize,
    usize, usize, usize, usize, usize, usize, usize, usize, usize, usize,
) -> usize;
type InstanceFn =
    extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize) -> usize;
type GivenFn = extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize;
type NearFn = extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> usize;
type TailFn = extern "system" fn(usize) -> usize;
type TaggedFn = extern "system" fn(usize, usize, usize) -> usize;

/// A function of the title at `at` (absolute), as `F`.
///
/// # Safety
/// `at` is the address of a function of the title with the signature `F`,
/// taken from the seam's verified rows.
unsafe fn title<F: Copy>(at: usize) -> F {
    debug_assert_eq!(size_of::<F>(), size_of::<usize>());
    // SAFETY: by contract.
    unsafe { std::mem::transmute_copy(&at) }
}

/// The title's function kept in `slot`, as `F`.
///
/// # Safety
/// `F` is the signature of the function whose address `install` puts there.
unsafe fn kept<F: Copy>(slot: &AtomicUsize) -> F {
    // SAFETY: by contract; `install` fills the slots before it writes a call.
    unsafe { title(slot.load(Ordering::Acquire)) }
}

/// What the walk's row names beside its call: functions and globals (RVAs
/// in the row, absolute once installed) and the slots of an entity's class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Places {
    pub tan: usize,
    pub handle_flag: usize,
    pub level_for: usize,
    pub model_test_a: usize,
    pub model_test_b: usize,
    pub kind9_pool: usize,
    pub kind9_second: usize,
    /// Offsets in the pool's record: what the second question is asked with.
    pub kind9_key_at: usize,
    pub kind9_flags_at: usize,
    pub body_picture: usize,
    pub body_frame: usize,
    pub strand_room: usize,
    pub slot_matrix: usize,
    pub slot_bounds: usize,
    pub slot_centre: usize,
    pub slot_shape_switch: usize,
    pub slot_shape: usize,
    pub slot_shape_other: usize,
    pub slot_fade: usize,
    pub slot_fade_first: usize,
    /// The two getters of the strands' fade, the one each asks first and
    /// what they read beside the entity.
    pub fade_shared: usize,
    pub fade_shared_first: usize,
    pub fade_own: usize,
    pub fade_own_first: usize,
    pub fade_copies: usize,
    pub fade_step: usize,
    pub fade_pick: usize,
    /// The thread's kind in the title's thread-local storage.
    pub thread_kind_at: usize,
    pub frame: usize,
    pub camera: usize,
    pub camera_cell: usize,
    pub fade: usize,
    pub switches: usize,
    pub scales: usize,
    pub cell: usize,
    pub one: usize,
    pub cell_weights: usize,
    pub cell_back: usize,
    pub row1: usize,
    pub row2: usize,
    pub height_step: usize,
    pub piece_switch: usize,
    pub heights: usize,
    pub heights_count: usize,
    pub body_axis: usize,
    pub strand_count: usize,
    pub marked_count: usize,
    pub marked_on: usize,
    pub entity_records: usize,
    pub scene_geometry: usize,
    pub build_word: usize,
    /// For the commit of merged bodies.
    pub body_geometry: usize,
    pub marked_list: usize,
    pub marked_rows: usize,
    pub mark_scale: usize,
    /// The title's functions the commit calls beside the walk's rows.
    pub build_record: usize,
    pub entity_record: usize,
    pub tag_row: usize,
    pub touch: usize,
    pub touch_second: usize,
    pub height_place: usize,
    pub kind_record: usize,
    pub pool_room: usize,
    pub body_geometry_own_fn: usize,
    pub body_geometry_fn: usize,
    pub curve: usize,
    pub mark: usize,
    pub grow_marked_rows: usize,
    /// What holds the model of a composite's part of type 0, when loaded:
    /// of the levels before 3, and of level 3; and the slots of a part's
    /// class that say whether it is drawn, and its type.
    pub part_near: usize,
    pub part_far: usize,
    pub slot_part_drawn: usize,
    pub slot_part_type: usize,
    /// For the commit: the title's globals its writes go through.
    pub head_owner: usize,
    pub head_words: usize,
    pub head_list: usize,
    pub head_base: usize,
    pub build_records: usize,
    pub cleared_word: usize,
    /// The pointer to the title's heap of kept build records, and where
    /// in it the heap keeps its begin.
    pub kept_heap: usize,
    pub kept_heap_begin_at: usize,
    pub heights_halves: usize,
    pub geometry_tables: usize,
    pub geometry_current: usize,
}

impl Places {
    /// The same with every RVA made absolute; the slots stay.
    fn at(self, base: usize) -> Self {
        Self {
            tan: base + self.tan,
            handle_flag: base + self.handle_flag,
            level_for: base + self.level_for,
            model_test_a: base + self.model_test_a,
            model_test_b: base + self.model_test_b,
            kind9_pool: base + self.kind9_pool,
            kind9_second: base + self.kind9_second,
            body_picture: base + self.body_picture,
            body_frame: base + self.body_frame,
            strand_room: base + self.strand_room,
            fade_shared: base + self.fade_shared,
            fade_shared_first: base + self.fade_shared_first,
            fade_own: base + self.fade_own,
            fade_own_first: base + self.fade_own_first,
            fade_copies: base + self.fade_copies,
            fade_step: base + self.fade_step,
            fade_pick: base + self.fade_pick,
            frame: base + self.frame,
            camera: base + self.camera,
            camera_cell: base + self.camera_cell,
            fade: base + self.fade,
            switches: base + self.switches,
            scales: base + self.scales,
            cell: base + self.cell,
            one: base + self.one,
            cell_weights: base + self.cell_weights,
            cell_back: base + self.cell_back,
            row1: base + self.row1,
            row2: base + self.row2,
            height_step: base + self.height_step,
            piece_switch: base + self.piece_switch,
            heights: base + self.heights,
            heights_count: base + self.heights_count,
            body_axis: base + self.body_axis,
            strand_count: base + self.strand_count,
            marked_count: base + self.marked_count,
            marked_on: base + self.marked_on,
            entity_records: base + self.entity_records,
            scene_geometry: base + self.scene_geometry,
            build_word: base + self.build_word,
            body_geometry: base + self.body_geometry,
            marked_list: base + self.marked_list,
            marked_rows: base + self.marked_rows,
            mark_scale: base + self.mark_scale,
            build_record: base + self.build_record,
            entity_record: base + self.entity_record,
            tag_row: base + self.tag_row,
            touch: base + self.touch,
            touch_second: base + self.touch_second,
            height_place: base + self.height_place,
            kind_record: base + self.kind_record,
            pool_room: base + self.pool_room,
            body_geometry_own_fn: base + self.body_geometry_own_fn,
            body_geometry_fn: base + self.body_geometry_fn,
            curve: base + self.curve,
            mark: base + self.mark,
            grow_marked_rows: base + self.grow_marked_rows,
            part_near: base + self.part_near,
            part_far: base + self.part_far,
            head_owner: base + self.head_owner,
            head_words: base + self.head_words,
            head_list: base + self.head_list,
            head_base: base + self.head_base,
            build_records: base + self.build_records,
            cleared_word: base + self.cleared_word,
            kept_heap: base + self.kept_heap,
            heights_halves: base + self.heights_halves,
            geometry_tables: base + self.geometry_tables,
            geometry_current: base + self.geometry_current,
            ..self
        }
    }

    /// What the strands' fade goes through.
    fn fades(&self) -> Fades {
        let at = |a: usize| a as u64;
        Fades {
            slot: at(self.slot_fade),
            slot_first: at(self.slot_fade_first),
            shared: at(self.fade_shared),
            shared_first: at(self.fade_shared_first),
            own: at(self.fade_own),
            own_first: at(self.fade_own_first),
            copies: at(self.fade_copies),
            one: at(self.one),
            step: at(self.fade_step),
            pick: at(self.fade_pick),
        }
    }

    /// The kind of the title's thread this is; `None` on a thread without
    /// the title's storage.
    fn thread_kind(&self) -> Option<u32> {
        match enginehook_seam::title_tls::block() {
            0 => None,
            // SAFETY: a live block of the title's storage, this thread's.
            block => Some(unsafe { ((block + self.thread_kind_at) as *const u32).read() }),
        }
    }

    /// What the walk reads outside the scene, read now.
    fn world<M: Memory>(&self, m: &M) -> World {
        let at = |a: usize| a as u64;
        World {
            frame: m.u32(at(self.frame)),
            camera: m.v4(at(self.camera)),
            camera_cell: m.bytes(at(self.camera_cell)),
            fade: m.v4(at(self.fade)),
            switches: m.bytes(at(self.switches)),
            scales: at(self.scales),
            cell: m.f32(at(self.cell)),
            one: m.f32(at(self.one)),
            cell_weights: m.v4(at(self.cell_weights)),
            cell_back: m.f32(at(self.cell_back)),
            height_step: m.f32(at(self.height_step)),
            piece_switch: m.u8(at(self.piece_switch)),
            heights: at(self.heights),
            heights_count: at(self.heights_count),
            body_axis: m.v4(at(self.body_axis)),
            strand_count: at(self.strand_count),
            marked_count: at(self.marked_count),
            marked_on: at(self.marked_on),
            entity_records: at(self.entity_records),
            scene_geometry: at(self.scene_geometry),
            build_word: at(self.build_word),
            body_geometry: at(self.body_geometry),
            marked_list: at(self.marked_list),
            marked_rows: at(self.marked_rows),
            mark_scale: m.f32(at(self.mark_scale)),
            head_owner: at(self.head_owner),
            head_words: at(self.head_words),
            head_list: at(self.head_list),
            head_base: at(self.head_base),
            build_records: at(self.build_records),
            cleared_word: at(self.cleared_word),
            kept_records: match m.u64(at(self.kept_heap)) {
                0 => 0,
                heap => m.u64(heap + at(self.kept_heap_begin_at)),
            },
            heights_halves: at(self.heights_halves),
            geometry_tables: at(self.geometry_tables),
            geometry_current: at(self.geometry_current),
            row1: [m.f32(at(self.row1)), m.f32(at(self.row1) + 4)],
            row2: [m.i32(at(self.row2)), m.i32(at(self.row2) + 4)],
        }
    }
}

/// Room the title's getters write whole rows into with aligned stores.
#[repr(C, align(16))]
struct Rows([[f32; 4]; 4]);

/// The title's pure functions, asked on the thread that runs its walk.
struct Asked(&'static Places);

impl Asked {
    /// The function at `slot` of the class of `entity`.
    ///
    /// # Safety
    /// `entity` is a live entity of the title.
    unsafe fn slot(entity: u64, slot: usize) -> usize {
        // SAFETY: by contract; an entity begins with its class's table.
        unsafe { (((entity as *const usize).read() + slot) as *const usize).read() }
    }

    fn rows(&self, entity: u64, slot: usize) -> Rows {
        let mut out = Rows([[0.0; 4]; 4]);
        // SAFETY: the look asks for live entities only; the getter of every class
        // writes its answer into the room given and nothing else.
        unsafe {
            let f: unsafe extern "system" fn(u64, *mut Rows) = std::mem::transmute(Self::slot(entity, slot));
            f(entity, &mut out);
        }
        out
    }

    fn word(&self, entity: u64, slot: usize) -> u64 {
        // SAFETY: as `rows`; these getters only answer.
        unsafe {
            let f: unsafe extern "system" fn(u64) -> u64 = std::mem::transmute(Self::slot(entity, slot));
            f(entity)
        }
    }
}

impl Tangent for Asked {
    fn tan(&self, radians: f32) -> f32 {
        // SAFETY: the title's `tanf`, set from the verified row.
        unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(f32) -> f32>(self.0.tan)(radians) }
    }
}

impl Title for Asked {
    fn centre(&self, entity: u64) -> [f32; 4] {
        self.rows(entity, self.0.slot_centre).0[0]
    }
    fn matrix(&self, entity: u64) -> [[f32; 4]; 4] {
        self.rows(entity, self.0.slot_matrix).0
    }
    fn bounds(&self, entity: u64) -> [[f32; 4]; 4] {
        self.rows(entity, self.0.slot_bounds).0
    }
    fn body_picture(&self, id: u32) -> u64 {
        let mut out = [0u64; 3];
        // SAFETY: a search of the title's tables that fills the room given and writes
        // nothing else.
        unsafe {
            let f = std::mem::transmute::<usize, unsafe extern "system" fn(*mut [u64; 3], u32) -> usize>(self.0.body_picture);
            f(&mut out, id);
        }
        out[0]
    }
    fn body_frame(&self, rows: &[[f32; 4]; 4], axis: [f32; 4], place: [f32; 4], n: [f32; 5], turn: u32, number: u32) -> [[f32; 4]; 4] {
        type Frame = unsafe extern "system" fn(*mut Rows, *const Rows, *const Rows, *const Rows, f32, f32, f32, u32, u32, f32, f32);
        let one = |v: [f32; 4]| Rows([v, [0.0; 4], [0.0; 4], [0.0; 4]]);
        let (mut out, rows, axis, place) = (Rows([[0.0; 4]; 4]), Rows(*rows), one(axis), one(place));
        // SAFETY: the function and its callees only read what they are
        // given and the title's constants and fill the answer (contract);
        // the rows and the axis are aligned as it reads them.
        unsafe { std::mem::transmute::<usize, Frame>(self.0.body_frame)(&mut out, &rows, &axis, &place, n[0], n[1], n[2], turn, number, n[3], n[4]) };
        out.0
    }
    fn strand_room(&self) -> u32 {
        // SAFETY: a constant of the process, read through the title's own
        // function.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn() -> u32>(self.0.strand_room)() }
    }
    fn fade(&self, entity: u64) -> [f32; 4] {
        let answer = self.rows(entity, self.0.slot_fade).0[0];
        #[cfg(feature = "telemetry")]
        measure::beside_fade(self, entity, answer);
        answer
    }
    fn fade_of(&self, entity: u64, kind: u32) -> Option<[f32; 4]> {
        // SAFETY: what the title's getter of the same entity reads.
        let m = unsafe { Process::new() };
        fade(&m, &self.0.fades(), kind, entity)
    }
    fn shape_switch(&self, entity: u64) -> bool {
        self.word(entity, self.0.slot_shape_switch) as u8 != 0
    }
    fn shape_other(&self, entity: u64) -> u64 {
        self.word(entity, self.0.slot_shape_other)
    }
    fn shape(&self, entity: u64) -> u64 {
        self.word(entity, self.0.slot_shape)
    }
    fn kind9_record(&self, id: u32) -> u64 {
        // SAFETY: two pure functions of the title, set from the verified
        // row; the walk asks them the same way for the same entity.
        unsafe {
            let record = std::mem::transmute::<usize, unsafe extern "system" fn(u32) -> usize>(self.0.kind9_pool)(id);
            if record == 0 {
                return 0;
            }
            let key = ((record + self.0.kind9_key_at) as *const u32).read_unaligned();
            let flags = ((record + self.0.kind9_flags_at) as *const u8).read();
            std::mem::transmute::<usize, unsafe extern "system" fn(u32, u8) -> u64>(self.0.kind9_second)(key, flags)
        }
    }
    fn model_test_a(&self, model: u64, flag: u8) -> bool {
        // SAFETY: a pure function of the title, set from the verified row.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u64, u8) -> u8>(self.0.model_test_a)(model, flag) != 0 }
    }
    fn model_test_b(&self, model: u64, flag: u8) -> u8 {
        // SAFETY: as above.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u64, u8) -> u8>(self.0.model_test_b)(model, flag) }
    }
    fn handle_flag(&self, handle: u32) -> u32 {
        // SAFETY: as above.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32) -> u32>(self.0.handle_flag)(handle) }
    }
    fn part_drawn(&self, part: u64) -> bool {
        self.word(part, self.0.slot_part_drawn) as u8 != 0
    }
    fn part_type(&self, part: u64) -> u32 {
        self.word(part, self.0.slot_part_type) as u32
    }
    fn part_model(&self, part: u64, far: bool) -> u64 {
        let at = if far { self.0.part_far } else { self.0.part_near };
        // SAFETY: a pure function of the title, set from the verified row,
        // for a part of a live composite; the composite function asks it
        // the same way.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u64) -> u64>(at)(part) }
    }
    fn level_for(&self, mask: u32, levels: u64) -> u32 {
        // SAFETY: as above.
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(u32, u64) -> u32>(self.0.level_for)(mask, levels) }
    }
}
