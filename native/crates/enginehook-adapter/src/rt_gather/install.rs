//! Site rows and installation of our walk: every row is verified against
//! the loaded image, then the walk's one call is redirected (and, for the
//! check of the measuring build, the calls inside the title's walk).

use std::sync::atomic::Ordering;

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_target};

use enginehook_rt_gather::compare::ARMS;
use enginehook_rt_gather::lanes;

use super::{helpers, Places, GEOMETRY, GIVEN, INSTANCE, NEAR, PART, PLACES, SEAM, TAGGED, TAIL, WALK};

const ROWS: &str = include_str!("../../sites/rt-gather.toml");

const BAD_TABLE: Refusal = Refusal::new("rt-gather-site-table");
const BAD_IMAGE: Refusal = Refusal::new("rt-gather-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("rt-gather-site-row");
const BAD_BYTES: Refusal = Refusal::new("rt-gather-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("rt-gather-patch-failed");
/// A processor without AVX2 and FMA, the least the title itself runs on.
const NO_FORM: Refusal = Refusal::new("rt-gather-processor");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// Who does the walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Ours: the only one outside the measuring build.
    Ours,
    /// The title's, timed.
    #[cfg(feature = "telemetry")]
    Title,
    /// The title's, with our look before it and every call checked.
    #[cfg(feature = "telemetry")]
    Beside,
    /// Ours and the title's by turns, frame by frame.
    #[cfg(feature = "telemetry")]
    Turns,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Walk,
    Geometry,
    Instance,
    /// The instance of one place of a kind 9 entity.
    Spot,
    /// The instance of one strand of an entity with pieces of its own.
    Strand,
    /// The instance of one strand of a merged body: of the body's own
    /// geometry (0) or of the entity's (1).
    Body(usize),
    /// The scene's own instance, after the loop.
    Scene,
    /// The call of the title's function that does a record of one arm;
    /// which of [`ARMS`].
    Given(usize),
    /// The simple-model function's call for one strand of an entity with
    /// parts of its own.
    Part,
    /// The "near" function's call for a whole entity (0) or for one
    /// strand (1).
    Near(usize),
    /// The call of the walk's last function.
    Tail,
    /// The call of the title's row for a kind 12h or 13h entity of a
    /// tagging scene.
    Tagged,
}

const FORMS: [(&str, Form); 12] = [
    ("walk-call", Form::Walk),
    ("geometry-call", Form::Geometry),
    ("instance-call", Form::Instance),
    ("spot-call", Form::Spot),
    ("strand-call", Form::Strand),
    ("body-strand-call", Form::Body(0)),
    ("scene-instance-call", Form::Scene),
    ("given-call", Form::Given(0)),
    ("part-call", Form::Part),
    ("near-call", Form::Near(0)),
    ("tail-call", Form::Tail),
    ("tagged-call", Form::Tagged),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub form: Form,
    pub rva: usize,
    pub bytes: &'a [u8],
    pub target_rva: usize,
    /// What the walk's row names beside its call (RVAs and slots).
    pub places: Option<Places>,
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let bytes = &entry.bytes[..];
    let name = entry.fields.get("form").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
    let (_, mut form) = *FORMS.iter().find(|(form, _)| *form == name).ok_or(BAD_ROW)?;
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW);
    let target_rva = int("target_rva")?;
    if let Form::Given(which) = &mut form {
        let name = entry.fields.get("arm").and_then(|f| f.as_str()).ok_or(BAD_ROW)?;
        *which = ARMS.iter().position(|(_, arm)| *arm == name).ok_or(BAD_ROW)?;
    }
    if let Form::Body(site) | Form::Near(site) = &mut form {
        *site = int("site")?;
        if *site >= 2 {
            return Err(BAD_ROW);
        }
    }
    if call_target(rva, bytes) != Some(target_rva) {
        return Err(BAD_ROW);
    }
    let places = if form == Form::Walk {
        Some(Places {
            tan: int("tan_rva")?,
            handle_flag: int("handle_flag_rva")?,
            level_for: int("level_for_rva")?,
            model_test_a: int("model_test_a_rva")?,
            model_test_b: int("model_test_b_rva")?,
            kind9_pool: int("kind9_pool_rva")?,
            kind9_second: int("kind9_second_rva")?,
            kind9_key_at: int("kind9_key_at")?,
            kind9_flags_at: int("kind9_flags_at")?,
            body_picture: int("body_picture_rva")?,
            body_frame: int("body_frame_rva")?,
            strand_room: int("strand_room_rva")?,
            slot_matrix: int("slot_matrix")?,
            slot_bounds: int("slot_bounds")?,
            slot_centre: int("slot_centre")?,
            slot_shape_switch: int("slot_shape_switch")?,
            slot_shape: int("slot_shape")?,
            slot_shape_other: int("slot_shape_other")?,
            slot_fade: int("slot_fade")?,
            slot_fade_first: int("slot_fade_first")?,
            fade_shared: int("fade_shared_rva")?,
            fade_shared_first: int("fade_shared_first_rva")?,
            fade_own: int("fade_own_rva")?,
            fade_own_first: int("fade_own_first_rva")?,
            fade_copies: int("fade_copies_rva")?,
            fade_step: int("fade_step_rva")?,
            fade_pick: int("fade_pick_rva")?,
            thread_kind_at: int("thread_kind_at")?,
            frame: int("frame_rva")?,
            camera: int("camera_rva")?,
            camera_cell: int("camera_cell_rva")?,
            fade: int("fade_rva")?,
            switches: int("switches_rva")?,
            scales: int("scales_rva")?,
            cell: int("cell_rva")?,
            one: int("one_rva")?,
            cell_weights: int("cell_weights_rva")?,
            cell_back: int("cell_back_rva")?,
            row1: int("row1_rva")?,
            row2: int("row2_rva")?,
            height_step: int("height_step_rva")?,
            piece_switch: int("piece_switch_rva")?,
            heights: int("heights_rva")?,
            heights_count: int("heights_count_rva")?,
            body_axis: int("body_axis_rva")?,
            strand_count: int("strand_count_rva")?,
            marked_count: int("marked_count_rva")?,
            marked_on: int("marked_on_rva")?,
            entity_records: int("entity_records_rva")?,
            scene_geometry: int("scene_geometry_rva")?,
            build_word: int("build_word_rva")?,
            body_geometry: int("body_geometry_rva")?,
            marked_list: int("marked_list_rva")?,
            marked_rows: int("marked_rows_rva")?,
            mark_scale: int("mark_scale_rva")?,
            build_record: int("build_record_rva")?,
            entity_record: int("entity_record_rva")?,
            tag_row: int("tag_row_rva")?,
            touch: int("touch_rva")?,
            touch_second: int("touch_second_rva")?,
            height_place: int("height_place_rva")?,
            kind_record: int("kind_record_rva")?,
            pool_room: int("pool_room_rva")?,
            body_geometry_own_fn: int("body_geometry_own_fn_rva")?,
            body_geometry_fn: int("body_geometry_fn_rva")?,
            curve: int("curve_rva")?,
            mark: int("mark_rva")?,
            grow_marked_rows: int("grow_marked_rows_rva")?,
            part_near: int("part_near_rva")?,
            part_far: int("part_far_rva")?,
            slot_part_drawn: int("slot_part_drawn")?,
            slot_part_type: int("slot_part_type")?,
            head_owner: int("head_owner_rva")?,
            head_words: int("head_words_rva")?,
            head_list: int("head_list_rva")?,
            head_base: int("head_base_rva")?,
            build_records: int("build_records_rva")?,
            cleared_word: int("cleared_word_rva")?,
            kept_heap: int("kept_heap_rva")?,
            kept_heap_begin_at: int("kept_heap_begin_at")?,
            heights_halves: int("heights_halves_rva")?,
            geometry_tables: int("geometry_tables_rva")?,
            geometry_current: int("geometry_current_rva")?,
        })
    } else {
        None
    };
    Ok(Row { form, rva, bytes, target_rva, places })
}

/// The rows' shape: one of each form, and every
/// instance row calling the same function.
pub fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let one = |form: Form| rows.iter().filter(|row| row.form == form).count() == 1;
    let all = [Form::Walk, Form::Geometry, Form::Instance, Form::Spot, Form::Strand, Form::Body(0), Form::Body(1), Form::Scene, Form::Part, Form::Near(0), Form::Near(1), Form::Tail, Form::Tagged].into_iter().all(one) && (0..ARMS.len()).all(|which| one(Form::Given(which)));
    let instance = rows.iter().find(|row| row.form == Form::Instance).map(|row| row.target_rva);
    let same = rows.iter().filter(|row| matches!(row.form, Form::Spot | Form::Strand | Form::Body(_) | Form::Scene)).all(|row| Some(row.target_rva) == instance);
    let near = |site| rows.iter().find(|row| row.form == Form::Near(site)).map(|row| row.target_rva);
    let same = same && near(0) == near(1);
    if all && same && rows.len() == 13 + ARMS.len() { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the seam on the image loaded at `image_base`, whose measured
/// identity is `observed`; with `ours` off (the settings file's
/// `rt_gather = off`) the image is not looked at and the title's walk
/// stands as it was.
pub fn install(image_base: usize, observed: &ImageIdentity, ours: bool) -> Result<(), Refusal> {
    if !ours {
        tracing::info!("ray tracing instances: the title gathers them itself (rt_gather = off)");
        return Ok(());
    }
    if !lanes::fits() {
        return Err(NO_FORM);
    }
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    let mode = asked();
    install_table(&table, image_base, observed, mode)?;
    let logical = std::thread::available_parallelism().map_or(1, |n| n.get());
    let frame = enginehook_host::cpus::frame_processors().map_or(logical, |frame| frame.min(logical));
    // The measuring build can hand the helper out or keep it for a flight.
    helpers::take(enginehook_telemetry::ab_on!("rt-gather-helper", frame >= helpers::PROCESSORS));
    #[cfg(feature = "telemetry")]
    {
        helpers::LEVEL.store(enginehook_telemetry::ab_on!("rt-gather-helper-level", false), Ordering::Relaxed);
        super::measure::set(mode);
    }
    match mode {
        Mode::Ours => tracing::info!(form = lanes::form().0, frame, helper = helpers::taken() == helpers::Help::Whole, "ray tracing instances: our walk gathers them (rt_gather = off gives the title's back)"),
        #[cfg(feature = "telemetry")]
        Mode::Title => tracing::info!("ray tracing instances: the title's walk, timed (trial switch rt-gather-ours = off)"),
        #[cfg(feature = "telemetry")]
        Mode::Beside => tracing::info!("ray tracing instances: the title's walk, our look checked against its every call (trial switch rt-gather-beside)"),
        #[cfg(feature = "telemetry")]
        Mode::Turns => tracing::info!("ray tracing instances: our walk and the title's by turns, frame by frame (trial switch rt-gather-turns)"),
    }
    Ok(())
}

/// Ours, or what the measuring build's run asks for.
fn asked() -> Mode {
    #[cfg(feature = "telemetry")]
    {
        if enginehook_telemetry::ab_on!("rt-gather-beside", false) {
            return Mode::Beside;
        }
        if enginehook_telemetry::ab_on!("rt-gather-turns", false) {
            return Mode::Turns;
        }
        if !enginehook_telemetry::ab_on!("rt-gather-ours", true) {
            return Mode::Title;
        }
    }
    Mode::Ours
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(table: &SiteTable, image_base: usize, observed: &ImageIdentity, mode: Mode) -> Result<(), Refusal> {
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, rows.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    // Targets first: a redirected call never finds its original unset.
    for row in &rows {
        let slot = match row.form {
            Form::Walk => &WALK,
            Form::Geometry => &GEOMETRY,
            Form::Instance | Form::Spot | Form::Strand | Form::Body(_) | Form::Scene => &INSTANCE,
            Form::Given(which) => &GIVEN[which],
            Form::Part => &PART,
            Form::Near(_) => &NEAR,
            Form::Tail => &TAIL,
            Form::Tagged => &TAGGED,
        };
        slot.store(image_base + row.target_rva, Ordering::Release);
        if let Some(places) = row.places {
            let _ = PLACES.set(places.at(image_base));
        }
    }
    for row in &rows {
        let Some(hook) = hook(mode, row.form) else { continue };
        let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
        // SAFETY: bytes just compared with the image; the title has not
        // started (the patch writer refuses otherwise).
        unsafe { call_site(image_base + row.rva, old, hook) }.map_err(|_| PATCH_FAILED)?;
    }
    Ok(())
}

/// What a row's call is sent to; `None`: it stays the title's. Ours calls
/// the title's functions itself, so only the walk's own call is written.
pub(super) fn hook(mode: Mode, form: Form) -> Option<usize> {
    match (mode, form) {
        (Mode::Ours, Form::Walk) if !cfg!(feature = "telemetry") => Some(super::ours::walk as *const () as usize),
        #[cfg(feature = "telemetry")]
        (Mode::Beside, _) => Some(super::measure::beside_hook(form)),
        #[cfg(feature = "telemetry")]
        (_, Form::Walk) => Some(super::measure::walk_hook(mode)),
        _ => None,
    }
}

/// Offline audit of the compiled-in rows against `image` (read-only).
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("rt-gather", BAD_TABLE);
    };
    crate::audit::run("rt-gather", &table, image, observed, &[SEAM], REFUSALS, decode, |row| (row.rva, row.bytes.len(), true), shape)
}
