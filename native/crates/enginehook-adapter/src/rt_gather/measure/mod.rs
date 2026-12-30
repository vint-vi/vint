//! The measuring build around our walk: its time (`Mode::Ours`), the
//! title's own walk timed (`Title`), the title's walk checked call by call
//! against our look (`Beside`), and the two by turns in one flight
//! (`Turns`). Counters and one file, `rt-gather.tsv`; nothing of it is in
//! the product.
//!
//! Beside: the look runs first, on the same thread and the same input,
//! then the title's walk. While that runs, the hooks on its calls hand
//! each call's arguments to the check and run the title's function
//! unchanged. Nothing the title reads is changed.

mod again;
pub(super) mod arms;
mod blocks;
mod calls;
pub(super) mod crew;
mod nth;
mod turns;
pub(super) mod wrote;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use enginehook_rt_gather::compare::{Check, SeenCall, SeenGeometry, SeenInstance, Tally, ARMS, KEPT};
use enginehook_rt_gather::entry::Unported;
use enginehook_rt_gather::lanes;
use enginehook_rt_gather::mem::{Memory, Process};
use enginehook_rt_gather::pieces::Geometry;
use enginehook_rt_gather::title::Title;
use enginehook_rt_gather::walk::{look_all, records, Looks};
use enginehook_telemetry::{count, since, stamp};

use super::install::{Form, Mode};
use super::ours::{places, run};
use super::{helpers, kept, Asked, GeometryFn, GivenFn, InstanceFn, BLOCK, GEOMETRY, GIVEN, INSTANCE, PART, PLACES, WALK};

/// The title's walk.
type WalkFn = extern "system" fn(usize, usize, usize, usize) -> usize;

enginehook_telemetry::counters! {
    // Our walk of one scene (timed) and its records (units).
    pub OURS = "rt-gather/walk";
    pub OURS_RECORDS = "rt-gather/walk-records";
    // The title's own walk of one scene, in a run that keeps it (timed).
    pub TITLES = "rt-gather/title-walk";
    // Beside: our look of one scene (timed) and the records it went over.
    pub LOOK = "rt-gather/look";
    pub LOOK_RECORDS = "rt-gather/look-records";
    // Beside: the title's calls found equal, and the differences.
    pub SAME = "rt-gather/same-calls";
    pub DIFFERENT = "rt-gather/differences";
}

/// Whether the run checks our numbers beside the title's (the fade, the
/// lanes): in the runs that compare, not in those that time the product.
static CHECKING: AtomicBool = AtomicBool::new(false);

pub(super) fn set(mode: Mode) {
    let checking = matches!(mode, Mode::Beside | Mode::Turns);
    CHECKING.store(checking, Ordering::Relaxed);
    lanes::check::ON.store(checking, Ordering::Relaxed);
}

/// What the walk's own call is sent to.
pub(super) fn walk_hook(mode: Mode) -> usize {
    match mode {
        Mode::Title => titles_walk as *const () as usize,
        Mode::Beside => beside as *const () as usize,
        Mode::Turns => turned as *const () as usize,
        Mode::Ours => our_walk as *const () as usize,
    }
}

/// What each call of the title's walk is sent to in a run that checks it.
pub(super) fn beside_hook(form: Form) -> usize {
    match form {
        Form::Walk => walk_hook(Mode::Beside),
        Form::Geometry => geometry as *const () as usize,
        Form::Instance => instance as *const () as usize,
        Form::Spot => spot as *const () as usize,
        Form::Strand => strand as *const () as usize,
        Form::Body(0) => body_within as *const () as usize,
        Form::Body(_) => body_apart as *const () as usize,
        Form::Scene => scene_instance as *const () as usize,
        Form::Given(which) => GIVEN_HOOKS[which].1 as *const () as usize,
        Form::Part => part as *const () as usize,
        Form::Near(0) => calls::near_entity as *const () as usize,
        Form::Near(_) => calls::near_strand as *const () as usize,
        Form::Tail => calls::tail as *const () as usize,
        Form::Tagged => calls::tagged as *const () as usize,
    }
}

/// The product's walk, timed whole.
extern "system" fn our_walk(scene: usize, _: usize, _: usize, _: usize) -> usize {
    let places = places(scene);
    // SAFETY: the count of the scene's records, as the walk reads it.
    let size = records(&unsafe { Process::new() }, scene as u64);
    WALKS.fetch_add(1, Ordering::Relaxed);
    let from = stamp();
    calls::ours(size, || run(places, scene, helpers::taken(), &()));
    since!(OURS, from);
    count!(OURS_RECORDS, size);
    0
}

/// The title's walk as it was, timed whole.
extern "system" fn titles_walk(scene: usize, b: usize, c: usize, d: usize) -> usize {
    // SAFETY: as `our_walk`.
    let size = records(&unsafe { Process::new() }, scene as u64);
    // SAFETY: the title's walk, set by `install`.
    let title: WalkFn = unsafe { kept(&WALK) };
    WALKS.fetch_add(1, Ordering::Relaxed);
    let from = stamp();
    let (answer, _) = calls::plain_walk(size, || title(scene, b, c, d));
    since!(TITLES, from);
    answer
}

/// Ours or the title's by the frame's turn, each with what it left behind.
extern "system" fn turned(scene: usize, b: usize, c: usize, d: usize) -> usize {
    let places = places(scene);
    // SAFETY: the walk's thread, at the walk's place.
    let m = unsafe { Process::new() };
    let s = scene as u64;
    let size = records(&m, s);
    let before = wrote::counts(&m, places, s);
    WALKS.fetch_add(1, Ordering::Relaxed);
    let turn = turns::begin(m.u32(places.frame as u64));
    let (answer, nanos, who) = if turn.title {
        // SAFETY: the title's walk, set by `install`.
        let title: WalkFn = unsafe { kept(&WALK) };
        let (answer, nanos) = calls::plain_walk(size, || title(scene, b, c, d));
        nth::ended();
        (answer, nanos, wrote::Who::Title)
    } else {
        let times = blocks::Times::default();
        let ((), nanos) = nth::walk(|| calls::ours(size, || run(places, scene, turn.help, &times)));
        if size > BLOCK {
            times.done(turn.help);
        }
        (0, nanos, wrote::Who::Ours)
    };
    wrote::wrote(who, calls::size_of(size), s, before, &m, places);
    turns::end(s, turn, nanos, size);
    answer
}

/// The fades worked out beside the title's answers on its own thread, one
/// in sixteen of each thread: compared, with other bits, without an answer.
static FADES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(super) fn beside_fade(asked: &Asked, entity: u64, answer: [f32; 4]) {
    if !CHECKING.load(Ordering::Relaxed) {
        return;
    }
    thread_local!(static NEXT: Cell<u32> = const { Cell::new(0) });
    if NEXT.replace(NEXT.get().wrapping_add(1)) % 16 != 0 {
        return;
    }
    let Some(kind) = asked.0.thread_kind() else { return };
    let which = match asked.fade_of(entity, kind) {
        None => 2,
        Some(ours) if ours.map(f32::to_bits) == answer.map(f32::to_bits) => 0,
        Some(_) => 1,
    };
    FADES[which].fetch_add(1, Ordering::Relaxed);
}

fn fade_lines(out: &mut String) {
    for (what, n) in ["the-same-bits", "other-bits", "another-getter"].iter().zip(&FADES) {
        let _ = writeln!(out, "strands-fade-beside-the-titles\t{what}\t{}", n.load(Ordering::Relaxed));
    }
}

thread_local! {
    /// The look of this thread's walks, kept between them.
    static LOOKS: RefCell<Looks> = RefCell::new(Looks::default());
    /// The check of the walk the title is in on this thread; 0: none.
    static CHECK: Cell<usize> = const { Cell::new(0) };
    /// This thread has run a walk.
    static SEEN: Cell<bool> = const { Cell::new(false) };
}

/// The sums of every walk's check, for the file.
static SUMS: Mutex<Option<Tally>> = Mutex::new(None);
/// Walks checked.
static WALKS: AtomicUsize = AtomicUsize::new(0);

fn add(tally: Tally) {
    count!(SAME, u64::from(tally.same_geometry + tally.same_instance + tally.same_spot + tally.same_strand + tally.same_body[0] + tally.same_body[1] + tally.same_scene + tally.same_given.iter().sum::<u32>() + tally.same_part + tally.same_near[0] + tally.same_near[1] + tally.same_tail));
    count!(DIFFERENT, u64::from(tally.total_different));
    WALKS.fetch_add(1, Ordering::Relaxed);
    let Ok(mut sums) = SUMS.lock() else { return };
    let sum = sums.get_or_insert_with(Tally::default);
    sum.nothing += tally.nothing;
    sum.general += tally.general;
    sum.same_geometry += tally.same_geometry;
    sum.same_instance += tally.same_instance;
    sum.same_spot += tally.same_spot;
    sum.same_strand += tally.same_strand;
    sum.near_strands += tally.near_strands;
    sum.near_asked += tally.near_asked;
    sum.near_taken += tally.near_taken;
    for i in 0..sum.tagged.len() {
        sum.tagged[i] += tally.tagged[i];
    }
    sum.same_tail += tally.same_tail;
    for i in 0..2 {
        sum.same_near[i] += tally.same_near[i];
    }
    sum.parts_given += tally.parts_given;
    for i in 0..2 {
        sum.same_body[i] += tally.same_body[i];
    }
    sum.rounds_without_geometry += tally.rounds_without_geometry;
    sum.same_turned += tally.same_turned;
    sum.same_scene += tally.same_scene;
    sum.unchecked_v530 += tally.unchecked_v530;
    sum.cut += tally.cut;
    sum.listed_again += tally.listed_again;
    sum.total_different += tally.total_different;
    for i in 0..ARMS.len() {
        sum.given[i] += tally.given[i];
        sum.same_given[i] += tally.same_given[i];
    }
    sum.simple_passed += tally.simple_passed;
    sum.same_part += tally.same_part;
    for i in 0..sum.different.len() {
        sum.different[i] += tally.different[i];
    }
    let room = KEPT.saturating_sub(sum.first.len());
    sum.first.extend(tally.first.into_iter().take(room));
}

/// The title's walk of the scene at `scene`, with our look before it and
/// the check around it.
extern "system" fn beside(scene: usize, b: usize, c: usize, d: usize) -> usize {
    // SAFETY: set by `install` before the call was redirected.
    let title: WalkFn = unsafe { kept(&WALK) };
    let Some(places) = PLACES.get() else { return title(scene, b, c, d) };
    // SAFETY: the look reads what the title's walk is about to read, on the
    // thread that is about to run it.
    let m = unsafe { Process::new() };
    SEEN.with(|seen| {
        if !seen.replace(true) {
            THREADS.fetch_add(1, Ordering::Relaxed);
        }
    });
    let n = calls::begin_walk();
    if calls::is_plain(n) {
        return calls::plain_walk(records(&m, scene as u64), || title(scene, b, c, d)).0;
    }
    let twice = calls::looked_twice(n);
    LOOKS.with_borrow_mut(|looks| {
        let from = stamp();
        let world = places.world(&m);
        calls::look(records(&m, scene as u64), || {
            look_all(&m, &Asked(places), &world, scene as u64, BLOCK, looks, |_, _, _| {});
        });
        since!(LOOK, from);
        count!(LOOK_RECORDS, looks.entities.len());
        if twice {
            again::look(again::When::BeforeTheWalk, &m, places, scene as u64, &world, looks);
        }
        let mut check = Check::new(looks, scene as u64, &world);
        let before = CHECK.replace(&raw mut check as usize);
        let answer = title(scene, b, c, d);
        CHECK.set(before);
        add(check.finish(&m));
        if twice {
            again::look(again::When::AfterTheWalk, &m, places, scene as u64, &world, looks);
        }
        answer
    })
}

/// The check of the walk this thread is in.
fn with_check(f: impl FnOnce(&mut Check<'_>, &Process)) {
    let at = CHECK.get();
    if at != 0 {
        // SAFETY: the address of the check on `beside`'s frame, which is
        // below this call on this thread's stack; the title's walk does not
        // re-enter, so no other reference to it is live.
        let check = unsafe { &mut *(at as *mut Check<'_>) };
        // SAFETY: as in `beside`.
        f(check, &unsafe { Process::new() });
    }
}

/// The title asks for a geometry (the closure's call).
#[allow(clippy::too_many_arguments)]
extern "system" fn geometry(
    scene: usize, entity: usize, piece: usize, level: usize, a5: usize, v528: usize, v530: usize, flags: usize, a9: usize,
    which: usize, v318: usize, v5a8: usize, a13: usize, a14: usize, a15: usize, attached: usize, counted: usize, a18: usize,
    bit56: usize, a20: usize, a21: usize,
) -> usize {
    with_check(|check, m| {
        let args = Geometry {
            level: level as u32,
            v528: v528 as u64,
            v530: v530 as u64,
            flags: flags as u32,
            a9: a9 as u32,
            which: which as u32,
            v318: v318 as u32,
            v5a8: v5a8 as u32,
            attached: attached as u64,
            counted: counted as u32,
            a18: a18 as u8,
            bit56: bit56 as u8,
            a20: a20 as u8,
            a21: a21 as u32,
        };
        check.geometry(m, &SeenGeometry { entity: entity as u64, piece: piece as u64, args });
    });
    // SAFETY: set by `install` before the call was redirected.
    let title: GeometryFn = unsafe { kept(&GEOMETRY) };
    let answer = calls::GEOMETRY_IN.sampled(|| {
        title(scene, entity, piece, level, a5, v528, v530, flags, a9, which, v318, v5a8, a13, a14, a15, attached, counted, a18, bit56, a20, a21)
    });
    with_check(|check, m| check.geometry_answer(m, answer as u64));
    answer
}

/// The title adds an instance (the closure's call).
#[allow(clippy::too_many_arguments)]
extern "system" fn instance(
    scene: usize, record: usize, geometry: usize, rows: usize, a5: usize, a6: usize, mask: usize, a8: usize, a9: usize,
    a10: usize, a11: usize, a12: usize, a13: usize,
) -> usize {
    with_check(|check, m| check.instance(m, &seen_instance(m, record, geometry, rows, a6, mask, a8, a9, [a10, a11, a12, a13])));
    calls::INSTANCE_IN.sampled(|| title_instance()(scene, record, geometry, rows, a5, a6, mask, a8, a9, a10, a11, a12, a13))
}

/// The title adds the instance of one place of a kind 9 entity.
#[allow(clippy::too_many_arguments)]
extern "system" fn spot(
    scene: usize, record: usize, geometry: usize, rows: usize, a5: usize, a6: usize, mask: usize, a8: usize, a9: usize,
    a10: usize, a11: usize, a12: usize, a13: usize,
) -> usize {
    with_check(|check, m| check.spot(m, &seen_instance(m, record, geometry, rows, a6, mask, a8, a9, [a10, a11, a12, a13])));
    calls::INSTANCE_IN.sampled(|| title_instance()(scene, record, geometry, rows, a5, a6, mask, a8, a9, a10, a11, a12, a13))
}

/// The title adds the instance of one strand of an entity with pieces of
/// its own.
#[allow(clippy::too_many_arguments)]
extern "system" fn strand(
    scene: usize, record: usize, geometry: usize, rows: usize, a5: usize, a6: usize, mask: usize, a8: usize, a9: usize,
    a10: usize, a11: usize, a12: usize, a13: usize,
) -> usize {
    with_check(|check, m| check.strand(m, &seen_instance(m, record, geometry, rows, a6, mask, a8, a9, [a10, a11, a12, a13])));
    calls::INSTANCE_IN.sampled(|| title_instance()(scene, record, geometry, rows, a5, a6, mask, a8, a9, a10, a11, a12, a13))
}

/// The title adds the instance of one strand of a merged body.
macro_rules! body {
    ($($name:ident = $within:literal;)*) => {$(
        #[allow(clippy::too_many_arguments)]
        extern "system" fn $name(
            scene: usize, record: usize, geometry: usize, rows: usize, a5: usize, a6: usize, mask: usize, a8: usize, a9: usize,
            a10: usize, a11: usize, a12: usize, a13: usize,
        ) -> usize {
            if let Some(places) = PLACES.get() {
                let title = Asked(places);
                with_check(|check, m| {
                    let theirs = seen_instance(m, record, geometry, rows, a6, mask, a8, a9, [a10, a11, a12, a13]);
                    check.body(m, &title, $within, title.strand_room(), &theirs);
                });
            }
            calls::INSTANCE_IN.sampled(|| title_instance()(scene, record, geometry, rows, a5, a6, mask, a8, a9, a10, a11, a12, a13))
        }
    )*};
}

body! {
    body_within = true;
    body_apart = false;
}

/// The title adds the scene's own instance, after the loop.
#[allow(clippy::too_many_arguments)]
extern "system" fn scene_instance(
    scene: usize, record: usize, geometry: usize, rows: usize, a5: usize, a6: usize, mask: usize, a8: usize, a9: usize, a10: usize,
    a11: usize, a12: usize, a13: usize,
) -> usize {
    with_check(|check, m| check.scene_instance(m, &seen_instance(m, record, geometry, rows, a6, mask, a8, a9, [a10, a11, a12, a13])));
    calls::INSTANCE_IN.sampled(|| title_instance()(scene, record, geometry, rows, a5, a6, mask, a8, a9, a10, a11, a12, a13))
}

/// The title's functions that do a whole record: for each arm the calls
/// made and the time spent inside.
static GIVEN_CALLS: [AtomicU64; ARMS.len()] = [const { AtomicU64::new(0) }; ARMS.len()];
static GIVEN_NANOS: [AtomicU64; ARMS.len()] = [const { AtomicU64::new(0) }; ARMS.len()];

/// The walk calls one of the title's functions for a record: the
/// arguments are checked, the function runs as it is, and its time is
/// kept. None takes more than eight arguments, and none a float.
macro_rules! given {
    ($($name:ident = $which:literal, $arm:expr;)*) => {
        $(
            #[allow(clippy::too_many_arguments)]
            extern "system" fn $name(scene: usize, record: usize, a3: usize, a4: usize, a5: usize, a6: usize, a7: usize, a8: usize) -> usize {
                with_check(|check, m| check.given(m, $arm, &SeenCall { record: record as u64, a3: a3 as u32, a4: a4 as u32, a5: a5 as u32, a6: a6 as u8, a7: a7 as u8, a8: a8 as u8 }));
                // SAFETY: set by `install` before the call was redirected.
                let title: GivenFn = unsafe { kept(&GIVEN[$which]) };
                let from = std::time::Instant::now();
                let answer = title(scene, record, a3, a4, a5, a6, a7, a8);
                GIVEN_NANOS[$which].fetch_add(from.elapsed().as_nanos() as u64, Ordering::Relaxed);
                GIVEN_CALLS[$which].fetch_add(1, Ordering::Relaxed);
                answer
            }
        )*
        /// The arms one of the title's functions does, in the order of
        /// [`ARMS`], with the hook of its call.
        const GIVEN_HOOKS: [(Unported, GivenFn); ARMS.len()] = [$(($arm, $name)),*];
    };
}

given! {
    given_0 = 0, Unported::Kind0Or21;
    given_1 = 1, Unported::Composite;
    given_2 = 2, Unported::Kind25;
    given_3 = 3, Unported::Kind8;
    given_4 = 4, Unported::SimpleModel;
    given_5 = 5, Unported::Kind2;
    given_6 = 6, Unported::Kind23;
}

/// The simple-model function as the walk calls it for one strand of an
/// entity with parts of its own, its calls and the time inside.
static PART_CALLS: AtomicU64 = AtomicU64::new(0);
static PART_NANOS: AtomicU64 = AtomicU64::new(0);

#[allow(clippy::too_many_arguments)]
extern "system" fn part(scene: usize, record: usize, a3: usize, a4: usize, a5: usize, a6: usize, a7: usize, a8: usize) -> usize {
    with_check(|check, m| {
        check.part(m, &SeenCall { record: record as u64, a3: a3 as u32, a4: a4 as u32, a5: a5 as u32, a6: a6 as u8, a7: a7 as u8, a8: a8 as u8 })
    });
    // SAFETY: set by `install` before the call was redirected.
    let title: GivenFn = unsafe { kept(&PART) };
    let from = std::time::Instant::now();
    let answer = title(scene, record, a3, a4, a5, a6, a7, a8);
    PART_NANOS.fetch_add(from.elapsed().as_nanos() as u64, Ordering::Relaxed);
    PART_CALLS.fetch_add(1, Ordering::Relaxed);
    answer
}

/// The lines of the time spent inside the title's functions.
fn inside(out: &mut String) {
    for (which, (_, name)) in ARMS.iter().enumerate() {
        let _ = writeln!(out, "title-function-calls\t{name}\t{}", GIVEN_CALLS[which].load(Ordering::Relaxed));
        let _ = writeln!(out, "title-function-nanoseconds\t{name}\t{}", GIVEN_NANOS[which].load(Ordering::Relaxed));
    }
    let _ = writeln!(out, "title-function-calls\tsimple-model-for-a-strand\t{}", PART_CALLS.load(Ordering::Relaxed));
    let _ = writeln!(out, "title-function-nanoseconds\tsimple-model-for-a-strand\t{}", PART_NANOS.load(Ordering::Relaxed));
    calls::lines(out);
    crew::lines(out);
    wrote::lines(out);
    blocks::lines(out);
    nth::lines(out);
    turns::lines(out);
    again::lines(out);
    fade_lines(out);
    let _ = writeln!(out, "walk-threads\t-\t{}", THREADS.load(Ordering::Relaxed));
}

/// Threads that ran a walk.
static THREADS: AtomicUsize = AtomicUsize::new(0);

fn title_instance() -> InstanceFn {
    // SAFETY: set by `install` before any of its calls was redirected.
    unsafe { kept(&INSTANCE) }
}

/// The arguments of "add an instance" as the check takes them.
#[allow(clippy::too_many_arguments)]
fn seen_instance(m: &Process, record: usize, geometry: usize, rows: usize, a6: usize, mask: usize, a8: usize, a9: usize, last: [usize; 4]) -> SeenInstance {
    let at = rows as u64;
    SeenInstance {
        record: record as u64,
        geometry: geometry as u64,
        rows: [m.bytes(at), m.bytes(at + 0x10), m.bytes(at + 0x20), m.bytes(at + 0x30)],
        a6: a6 as u8,
        mask: mask as u8,
        a8: a8 as u32,
        a9: a9 as u64,
        a10: last[0] as u8,
        a11: last[1] as u8,
        a12: last[2] as u8,
        a13: last[3] as u8,
    }
}

/// The file's text for the sums so far.
fn report(walks: usize, sum: &Tally, inside: &str, out: &mut String) {
    out.clear();
    let _ = writeln!(out, "what\tname\tcount");
    out.push_str(inside);
    let mut line = |what: &str, name: &str, n: u64| {
        let _ = writeln!(out, "{what}\t{name}\t{n}");
    };
    line("walks", "-", walks as u64);
    line("records", "nothing", sum.nothing.into());
    line("records", "general", sum.general.into());
    for (i, (_, name)) in ARMS.iter().enumerate() {
        line("records-given-to-title-function", name, sum.given[i].into());
        line("calls-equal-title-function", name, sum.same_given[i].into());
    }
    line("records-given-to-title-function", "simple-model-passed-over-cell-taken", sum.simple_passed.into());
    line("calls-equal", "geometry", sum.same_geometry.into());
    line("calls-equal", "instance", sum.same_instance.into());
    line("calls-equal", "kind-9-place", sum.same_spot.into());
    line("calls-equal", "strand", sum.same_strand.into());
    line("calls-equal", "scene-own-instance", sum.same_scene.into());
    line("calls-equal", "body-strand-own-geometry", sum.same_body[0].into());
    line("calls-equal", "body-strand-entity-geometry", sum.same_body[1].into());
    line("calls-equal", "of-which-turned-body", sum.same_turned.into());
    line("strands", "taken-by-near", sum.near_strands.into());
    line("records", "near-asked-for-the-entity", sum.near_asked.into());
    line("records", "taken-by-near", sum.near_taken.into());
    line("records", "tagged-row-asked", sum.tagged[0].into());
    line("records", "tagged-row-call-same", sum.tagged[1].into());
    line("records", "tagged-row-refused", sum.tagged[2].into());
    line("calls-equal-title-function", "near-for-an-entity", sum.same_near[0].into());
    line("calls-equal-title-function", "near-for-a-strand", sum.same_near[1].into());
    line("calls-equal-title-function", "after-the-loop", sum.same_tail.into());
    line("strands", "own-parts-given-to-simple-models", sum.parts_given.into());
    line("calls-equal-title-function", "simple-model-for-a-strand", sum.same_part.into());
    line("strands", "body-rounds-without-entity-geometry", sum.rounds_without_geometry.into());
    line("calls-not-checked", "geometry-v530", sum.unchecked_v530.into());
    line("calls-cut", "heights-full", sum.cut.into());
    line("records", "listed-again", sum.listed_again.into());
    line("differences", "all", sum.total_different.into());
    for (kind, n) in sum.different.iter().enumerate().filter(|(_, n)| **n != 0) {
        line("differences-by-kind", &kind.to_string(), u64::from(*n));
    }
    let _ = writeln!(out, "\nwhat\tkind\tentity\tpiece\twhich\tours\ttheirs");
    for d in &sum.first {
        let _ = writeln!(out, "{}\t{}\t{:#x}\t{:#x}\t{}\t{:#x}\t{:#x}", d.what, d.kind, d.entity, d.piece, d.which, d.ours, d.theirs);
    }
}

/// Starts the writer of `path`: every second the sums so far, whole.
pub fn start(path: PathBuf) {
    let spawned = std::thread::Builder::new().name("rt-gather".into()).spawn(move || {
        let (mut out, mut times, mut written) = (String::new(), String::new(), usize::MAX);
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let walks = WALKS.load(Ordering::Relaxed);
            if walks == written {
                continue;
            }
            written = walks;
            if let Ok(sums) = SUMS.lock() {
                times.clear();
                inside(&mut times);
                report(walks, sums.as_ref().unwrap_or(&Tally::default()), &times, &mut out);
            }
            let Ok(mut file) = std::fs::File::create(&path) else { return };
            let _ = file.write_all(out.as_bytes());
        }
    });
    if let Err(error) = spawned {
        enginehook_contract::elog!(perf, warn, "rt-gather file not started: {error}");
    }
}
