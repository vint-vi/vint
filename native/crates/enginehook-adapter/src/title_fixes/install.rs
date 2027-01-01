// VINT, 2026-12-30. Give the selected weather schedule sole ownership of the update.
//! Site rows and installation of the title fixes. Only the rows a switched-on
//! fix names are used: all of them are decoded and compared with the image,
//! and every address resolved from them, before the first write.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::install::{self, Names};
use enginehook_seam::sitetable::{ImageIdentity, SiteEntry, SiteTable};
use enginehook_seam::{call_site, call_stub, detour, jump_stub, patch};
use enginehook_settings::fixes::{Fix, Fixes};

use crate::cpu_heaps::far_jump;

use super::buffers::{self, TitleLock};
use super::{
    SEAM, WEATHER_UPDATE, broken_halves, detail, draw_search, empty_request, exposure, file_type, fog, frame_pool,
    full_reflections, missing_part, model_key, rain, record_sets, reflections, reset_pass, road_detail, save_wait, script_end, unsubscribe,
    weather,
};

const ROWS: &str = include_str!("../../sites/title-fixes.toml");

const BAD_TABLE: Refusal = Refusal::new("title-fixes-site-table");
const BAD_IMAGE: Refusal = Refusal::new("title-fixes-image-mismatch");
const BAD_ROW: Refusal = Refusal::new("title-fixes-site-row");
const BAD_BYTES: Refusal = Refusal::new("title-fixes-site-bytes");
const PATCH_FAILED: Refusal = Refusal::new("title-fixes-patch-failed");
const REFUSALS: Names = Names { image: BAD_IMAGE, row: BAD_ROW, bytes: BAD_BYTES };

/// What a row is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Form {
    /// `to` is written over the bytes.
    Patch { to: Vec<u8> },
    /// A function whose entry goes to our hook.
    Detour,
    /// A direct call to `target` that goes to our hook.
    Call { target: usize },
    /// Instructions replaced by a jump to a stub of ours that does their work.
    Stub,
    /// Compared only: an instruction whose operand is `target`.
    Reaches { target: usize },
    /// Compared only: the first bytes of a function we call.
    Entry,
}

impl Form {
    pub fn writes(&self) -> bool {
        matches!(self, Form::Patch { .. } | Form::Detour | Form::Call { .. } | Form::Stub)
    }
}

#[derive(Debug)]
pub struct Row<'a> {
    pub name: &'a str,
    pub fixes: Vec<Fix>,
    pub rva: usize,
    pub bytes: &'a [u8],
    pub form: Form,
}

/// The address the 32-bit operand at `operand` of the instruction names,
/// `tail` bytes of it following the operand.
fn reached(rva: usize, bytes: &[u8], operand: usize, tail: usize) -> Option<usize> {
    let end = operand.checked_add(4)?;
    let displacement = i32::from_le_bytes(bytes.get(operand..end)?.try_into().ok()?);
    let next = rva.checked_add(bytes.len())?;
    (end.checked_add(tail)? == bytes.len()).then(|| next.checked_add_signed(displacement as isize))?
}

pub fn decode(entry: &SiteEntry) -> Result<Row<'_>, Refusal> {
    entry.verify().map_err(|_| BAD_ROW)?;
    let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
    let text = |key: &str| entry.fields.get(key).and_then(|f| f.as_str()).ok_or(BAD_ROW);
    let number = |key: &str| {
        entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
    };
    let target = || {
        let target = number("target_rva")?;
        let named = reached(rva, &entry.bytes, number("operand")?, number("tail")?);
        if named == Some(target) { Ok(target) } else { Err(BAD_ROW) }
    };
    let form = match text("form")? {
        "patch" => {
            let to = install::hex_pairs(text("to")?).filter(|to| to.len() == entry.bytes.len() && *to != entry.bytes).ok_or(BAD_ROW)?;
            Form::Patch { to }
        }
        "detour" => Form::Detour,
        "call" if entry.bytes.len() == 5 && entry.bytes[0] == 0xE8 => Form::Call { target: target()? },
        "reaches" => Form::Reaches { target: target()? },
        "stub" => Form::Stub,
        "entry" => Form::Entry,
        _ => return Err(BAD_ROW),
    };
    let fixes = text("fix")?
        .split(',')
        .map(|key| Fix::ALL.into_iter().find(|fix| fix.key() == key).ok_or(BAD_ROW))
        .collect::<Result<_, _>>()?;
    Ok(Row { name: &entry.name, fixes, rva, bytes: &entry.bytes, form })
}

/// The rows by name, with the image they are resolved in.
struct Sites<'r, 'a> {
    rows: &'r [Row<'a>],
    base: usize,
}

impl Sites<'_, '_> {
    fn row(&self, name: &str) -> Result<&Row<'_>, Refusal> {
        self.rows.iter().find(|row| row.name == name).ok_or(BAD_ROW)
    }

    /// The draw search's stub, with the two places it goes on to.
    fn draw_search(&self) -> Result<Vec<u8>, Refusal> {
        Ok(draw_search::stub(self.at("draw_search_round")?, self.at("draw_search_leave")?))
    }

    /// The address a row stands for: its target, or itself for a function.
    fn at(&self, name: &str) -> Result<usize, Refusal> {
        let row = self.row(name)?;
        match row.form {
            Form::Call { target } | Form::Reaches { target } => Ok(self.base + target),
            Form::Entry => Ok(self.base + row.rva),
            Form::Patch { .. } | Form::Detour | Form::Stub => Err(BAD_ROW),
        }
    }

    fn vehicle_lock(&self) -> Result<TitleLock, Refusal> {
        Ok(TitleLock { object: self.at("range_lock")?, take: self.at("range_lock_take")?, give: self.at("unlock")? })
    }

    fn weather(&self) -> Result<weather::At, Refusal> {
        Ok(weather::At {
            on_mission: self.at("on_mission")?,
            preset_manager: self.at("preset_manager")?,
            override_type: self.at("override_type")?,
            forced_type: self.at("forced_type")?,
            frozen: self.at("frozen")?,
            transition_from: self.at("transition_from")?,
            over_type: self.at("over_type")?,
            release_pending: self.at("release_pending")?,
            hold_until: self.at("hold_until")?,
            active_set: self.at("active_set")?,
            active_cycle: self.at("active_cycle")?,
            sets: self.at("sets")?,
            set_count: self.at("set_count")?,
            day_patterns: self.at("day_patterns")?,
            day_pattern_count: self.at("day_pattern_count")?,
            clock: self.at("clock")?,
            hold_expired: self.at("hold_expired")?,
            release_weather: self.at("release_weather")?,
            set_season: self.at("set_season")?,
            flag_set: self.at("flag_set")?,
            lock: TitleLock {
                object: self.at("weather_lock")?,
                take: self.at("weather_lock_take")?,
                give: self.at("unlock")?,
            },
        })
    }

    fn reflections(&self) -> Result<reflections::At, Refusal> {
        Ok(reflections::At {
            buffers: [self.at("reflections_first_buffers")?, self.at("reflections_second_buffers")?],
            views: [self.at("reflections_first_views")?, self.at("reflections_second_views")?],
        })
    }

    fn full_reflections(&self) -> Result<full_reflections::At, Refusal> {
        let groups = self.at("reflection_filter_groups")?;
        if self.at("reflection_water_groups")? != groups {
            return Err(BAD_ROW);
        }
        Ok(full_reflections::At {
            halved: self.at("reflections_halved")?,
            half: [self.at("reflection_half_first")?, self.at("reflection_half_second")?],
            full: [self.at("reflection_full_first")?, self.at("reflection_full_second")?],
            groups,
        })
    }

    fn exposure(&self) -> Result<exposure::At, Refusal> {
        let dispatch = self.at("histogram_count")?;
        if self.at("histogram_average")? != dispatch {
            return Err(BAD_ROW);
        }
        Ok(exposure::At {
            dispatch,
            request: self.at("state_request")?,
            views: [self.at("histogram_view")?, self.at("histogram_depth_view")?],
            followed: self.at("followed_resources")?,
        })
    }

    fn record_sets(&self) -> Result<record_sets::At, Refusal> {
        Ok(record_sets::At {
            add: self.at("record_set_add")?,
            drop: self.at("record_drop")?,
            close: self.at("record_set_close")?,
        })
    }

    fn missing_part(&self) -> Result<missing_part::At, Refusal> {
        Ok(missing_part::At {
            part: self.at("part_lookup")?,
            request: self.at("part_request")?,
            maker: self.at("part_maker")?,
        })
    }

    fn reset_pass(&self) -> Result<[usize; 2], Refusal> {
        Ok([self.at("reset_pass_target")?, self.at("reset_pass_effect")?])
    }

    /// The stub of one of the two unsubscribes: it goes on behind the bytes
    /// it replaces, or to the function's end.
    fn unsubscribe(&self, name: &str) -> Result<Vec<u8>, Refusal> {
        let row = self.row(name)?;
        let count = *row.bytes.get(3).ok_or(BAD_ROW)?;
        let walk = self.base + row.rva + row.bytes.len();
        Ok(unsubscribe::stub(count, walk, self.at(&format!("{name}_end"))?))
    }

    /// The frame counter both reads of the save wait name.
    fn save_wait(&self) -> Result<usize, Refusal> {
        let counter = |name: &str| {
            let row = self.row(name)?;
            reached(row.rva, row.bytes, 2, 0).ok_or(BAD_ROW)
        };
        let named = counter("save_wait_begin")?;
        if counter("save_wait_over")? == named { Ok(self.base + named) } else { Err(BAD_ROW) }
    }

    /// The stub of the empty request: it goes on behind the bytes it replaces,
    /// or to the loop's look at the request.
    fn empty_request(&self) -> Result<Vec<u8>, Refusal> {
        let row = self.row("empty_request")?;
        Ok(empty_request::stub(self.base + row.rva + row.bytes.len(), self.at("empty_request_again")?))
    }

    /// The 32-bit operand of our own first instruction of `patch`, `len` bytes
    /// long, names what the row `named` does.
    fn patch_names(&self, patch: &str, len: usize, operand: usize, named: &str) -> Result<(), Refusal> {
        let row = self.row(patch)?;
        let Form::Patch { to } = &row.form else { return Err(BAD_ROW) };
        let ours = reached(row.rva, to.get(..len).ok_or(BAD_ROW)?, operand, 0).ok_or(BAD_ROW)?;
        if self.base + ours == self.at(named)? { Ok(()) } else { Err(BAD_ROW) }
    }

    // VINT, 2027-01-01. The rule reads the title's motion state by its "driving" byte.
    fn road_detail(&self) -> Result<usize, Refusal> {
        self.at("road_motion")?.checked_sub(road_detail::DRIVING).ok_or(BAD_ROW)
    }

    fn rain(&self) -> Result<rain::At, Refusal> {
        Ok(rain::At {
            on_mission: self.at("on_mission")?,
            preset_manager: self.at("preset_manager")?,
            override_type: self.at("override_type")?,
            forced_type: self.at("forced_type")?,
            type_count: self.at("type_count")?,
            types: self.at("types")?,
            prev_type: self.at("prev_type")?,
            next_type: self.at("next_type")?,
            interp: self.at("interp")?,
            rain_level: self.at("rain_level")?,
        })
    }
}

/// Every fix finds all its rows.
fn shape(rows: &[Row<'_>]) -> Result<(), Refusal> {
    let sites = Sites { rows, base: 0 };
    sites.vehicle_lock()?;
    sites.weather()?;
    sites.rain()?;
    sites.reflections()?;
    sites.at("pool_words")?;
    sites.draw_search()?;
    sites.exposure()?;
    sites.unsubscribe("unsubscribe_first")?;
    sites.unsubscribe("unsubscribe_second")?;
    sites.at("script_collect")?;
    sites.reset_pass()?;
    sites.missing_part()?;
    sites.at("broken_half_bone")?;
    sites.record_sets()?;
    sites.at("detail_cameras")?;
    sites.save_wait()?;
    sites.patch_names("hair_box_flag", 7, 3, "sun_shadows")?;
    sites.at("sun_is_traced")?;
    sites.patch_names("shadow_effect", 7, 3, "shadow_effect_now")?;
    sites.empty_request()?;
    sites.at("no_model_key")?;
    sites.full_reflections()?;
    sites.road_detail()?;
    let writes = |fix: Fix| rows.iter().filter(|row| row.form.writes() && row.fixes.contains(&fix)).count();
    let expected = Fix::ALL.map(|fix| match fix {
        Fix::RainFog | Fix::FullReflections => 3,
        Fix::VehicleBuffers | Fix::ExposureWait | Fix::MissingPart | Fix::LateUnsubscribe | Fix::SaveWait => 2,
        Fix::EarlyStart => 6,
        // Rows of the script fixes (sites/script-fix-rows.toml).
        Fix::StuntJumps
        | Fix::LostLines
        | Fix::MissionMixups
        | Fix::MinigameControls
        | Fix::FullPicks
        | Fix::StuckMoments => 0,
        Fix::SleepScene
        | Fix::SoftTriggers
        | Fix::HideoutRemark
        | Fix::MiddleLift
        | Fix::ThirdMood
        | Fix::WaterLevel
        | Fix::MovedFurniture
        | Fix::TvCall
        | Fix::WantedLimit
        | Fix::HideoutTalks
        | Fix::SecondGroup
        | Fix::OwnDispute => 0,
        // The same (sites/script-time-rows.toml).
        Fix::ScriptTime | Fix::UnsureTiming | Fix::TiringPrompt => 0,
        _ => 1,
    });
    let whole = Fix::ALL.map(writes) == expected
        && ["fog_prepare", "slot_ensure", "reflections_destroy", "weather_update"]
            .iter()
            .all(|name| sites.row(name).is_ok_and(|row| row.form == Form::Detour));
    if whole { Ok(()) } else { Err(BAD_ROW) }
}

/// Installs the fixes of `fixes` that are on in the image loaded at
/// `image_base`, whose measured identity is `observed`.
pub fn install(image_base: usize, observed: &ImageIdentity, fixes: Fixes) -> Result<(), Refusal> {
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_table(&table, image_base, observed, fixes)
}

/// [`install`] over a given table: every check before the first write.
pub fn install_table(
    table: &SiteTable,
    image_base: usize,
    observed: &ImageIdentity,
    fixes: Fixes,
) -> Result<(), Refusal> {
    install_selected(table, image_base, observed, fixes, false)
}

fn writes_here(row: &Row<'_>, seasonal: bool) -> bool {
    row.form.writes() && !(seasonal && row.name == "weather_update")
}

/// Rain can use the seasonal schedule's existing thread callback. Retain
/// all of the original checks and bindings, but never hook the update twice.
fn install_selected(
    table: &SiteTable,
    image_base: usize,
    observed: &ImageIdentity,
    fixes: Fixes,
    seasonal: bool,
) -> Result<(), Refusal> {
    if fixes == Fixes::NONE {
        return Ok(());
    }
    let rows: Vec<Row<'_>> = install::rows(table, observed, &[SEAM], REFUSALS, decode)?;
    shape(&rows)?;
    let used: Vec<&Row<'_>> = rows.iter().filter(|row| row.fixes.iter().any(|fix| fixes.on(*fix))).collect();
    // SAFETY: a caller-supplied loaded image; the span is the row's bytes.
    unsafe { install::live(image_base, used.iter().map(|row| (row.rva, row.bytes)), REFUSALS) }?;
    let sites = Sites { rows: &rows, base: image_base };
    if fixes.on(Fix::RainFog) {
        fog::GETTER.store(sites.at("fog_top_read")?, std::sync::atomic::Ordering::Release);
    }
    if fixes.on(Fix::VehicleBuffers) {
        buffers::LOCK.set(sites.vehicle_lock()?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::EarlyStart) {
        frame_pool::WORDS.set(sites.at("pool_words")?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::MenuIdle) {
        file_type::SEARCH.store(sites.at("file_type_search")?, std::sync::atomic::Ordering::Release);
    }
    if fixes.on(Fix::ReflectionReset) {
        reflections::AT.set(sites.reflections()?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::ExposureWait) {
        exposure::AT.set(sites.exposure()?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::DetailPoints) {
        detail::CAMERAS.set(sites.at("detail_cameras")?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::RecordSets) {
        record_sets::AT.set(sites.record_sets()?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::BrokenHalves) {
        broken_halves::BONE.store(sites.at("broken_half_bone")?, std::sync::atomic::Ordering::Release);
    }
    if fixes.on(Fix::MissingPart) {
        missing_part::AT.set(sites.missing_part()?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::ResetPass) {
        reset_pass::AT.set(sites.reset_pass()?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::ScriptEnd) {
        script_end::COLLECT.store(sites.at("script_collect")?, std::sync::atomic::Ordering::Release);
    }
    if fixes.on(Fix::SaveWait) {
        save_wait::COUNTER.store(sites.save_wait()?, std::sync::atomic::Ordering::Release);
    }
    if fixes.on(Fix::NoModelKey) {
        model_key::KNOWN.store(sites.at("no_model_key")?, std::sync::atomic::Ordering::Release);
    }
    if fixes.on(Fix::FullReflections) {
        full_reflections::AT.set(sites.full_reflections()?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::RoadDetail) {
        road_detail::MOTION.store(sites.road_detail()?, std::sync::atomic::Ordering::Release);
    }
    if fixes.on(Fix::Weather) {
        weather::AT.set(sites.weather()?).map_err(|_| PATCH_FAILED)?;
    }
    if fixes.on(Fix::DryRain) {
        rain::AT.set(sites.rain()?).map_err(|_| PATCH_FAILED)?;
    }
    let writes: Vec<&Row<'_>> = used.into_iter().filter(|row| writes_here(row, seasonal)).collect();
    for (index, row) in writes.iter().enumerate() {
        // SAFETY: bytes just compared with the image; the title has not
        // started (the writers refuse otherwise).
        if let Err(refusal) = unsafe { write(&sites, row) } {
            for done in writes[..index].iter().rev() {
                // SAFETY: a row this function wrote, put back.
                unsafe { restore(image_base + done.rva, done.bytes) };
            }
            return Err(refusal);
        }
    }
    let on: Vec<&str> = Fix::ALL
        .into_iter()
        .filter(|fix| fixes.on(*fix) && rows.iter().any(|row| row.fixes.contains(fix)))
        .map(Fix::key)
        .collect();
    tracing::info!(on = on.join(" "), "title-fixes: installed");
    Ok(())
}

/// Writes one row.
///
/// # Safety
/// The row's bytes are in the image mapped at the base of `sites`, whose code
/// does not run yet.
unsafe fn write(sites: &Sites<'_, '_>, row: &Row<'_>) -> Result<(), Refusal> {
    let at = sites.base + row.rva;
    // SAFETY: by this function's contract. The detoured windows are whole
    // instructions without a relative operand, the hooks have the functions'
    // signatures.
    let written = unsafe {
        match (&row.form, row.name) {
            (Form::Patch { to }, _) => patch(at, row.bytes, to),
            (Form::Call { .. }, name) => {
                let hook = match name {
                    "fog_top_read" | "fog_bottom_read" => fog::range_owner as *const () as usize,
                    "top_pool_wait" | "bottom_pool_wait" => frame_pool::word as *const () as usize,
                    "file_type_search" => file_type::plain as *const () as usize,
                    "histogram_count" | "histogram_average" => exposure::dispatch as *const () as usize,
                    "script_collect" => script_end::collect as *const () as usize,
                    "broken_half_bone" => broken_halves::bone as *const () as usize,
                    "record_set_add" => record_sets::add as *const () as usize,
                    "no_model_key" => model_key::known as *const () as usize,
                    "reflection_filter_groups" | "reflection_water_groups" => full_reflections::groups as *const () as usize,
                    _ => return Err(BAD_ROW),
                };
                let old: &[u8; 5] = row.bytes.try_into().map_err(|_| BAD_ROW)?;
                call_site(at, old, hook)
            }
            (Form::Detour, "fog_prepare") => {
                detour(at, row.bytes, &[], fog::prepare as *const () as usize, &fog::PREPARE)
            }
            (Form::Detour, "slot_ensure") => {
                detour(at, row.bytes, &[], buffers::ensure as *const () as usize, &buffers::ENSURE)
            }
            (Form::Detour, "reflections_destroy") => {
                detour(at, row.bytes, &[], reflections::destroy as *const () as usize, &reflections::DESTROY)
            }
            (Form::Detour, "weather_update") => {
                detour(at, row.bytes, &[], super::weather_update as *const () as usize, &WEATHER_UPDATE)
            }
            (Form::Detour, "detail_points_reader") => {
                detour(at, row.bytes, &[], detail::update as *const () as usize, &detail::READER)
            }
            (Form::Detour, "deadly_hit") => {
                detour(at, row.bytes, &[], missing_part::hit as *const () as usize, &missing_part::HIT)
            }
            (Form::Detour, "later_hit") => {
                detour(at, row.bytes, &[], missing_part::later as *const () as usize, &missing_part::LATER)
            }
            (Form::Detour, "reset_pass") => {
                detour(at, row.bytes, &[], reset_pass::states as *const () as usize, &reset_pass::STATES)
            }
            (Form::Stub, "unsubscribe_first" | "unsubscribe_second") => {
                jump_stub(at, row.bytes, &sites.unsubscribe(row.name)?).map(|_| ())
            }
            (Form::Stub, "draw_search_next") => jump_stub(at, row.bytes, &sites.draw_search()?).map(|_| ()),
            (Form::Stub, "empty_request") => jump_stub(at, row.bytes, &sites.empty_request()?).map(|_| ()),
            (Form::Stub, "reflection_filter_list") => {
                call_stub(at, row.bytes, &full_reflections::stub(full_reflections::list as *const () as usize))
            }
            // The whole function: nothing after the jump is reached again.
            (Form::Stub, "road_detail") => {
                jump_stub(at, row.bytes, &far_jump(road_detail::level as *const () as usize)).map(|_| ())
            }
            (Form::Stub, "save_wait_begin" | "save_wait_over") => {
                call_stub(at, row.bytes, &far_jump(save_wait::ticks as *const () as usize))
            }
            _ => return Err(BAD_ROW),
        }
    };
    written.map_err(|_| PATCH_FAILED)
}

/// Puts `old` back over the bytes a failed install already wrote at `at`.
///
/// # Safety
/// `at` is a site this install wrote, `old.len()` bytes of mapped code.
unsafe fn restore(at: usize, old: &[u8]) {
    // SAFETY: by this function's contract.
    let written = unsafe { std::slice::from_raw_parts(at as *const u8, old.len()) }.to_vec();
    // SAFETY: the bytes just read, replaced by the row's own.
    let _ = unsafe { patch(at, &written, old) };
}

/// Offline audit of the compiled-in rows against `image` (read-only), every
/// fix's whatever the switches.
pub fn audit(image: &[u8], observed: &ImageIdentity) -> crate::audit::Audit {
    let Ok(table) = SiteTable::parse(ROWS) else {
        return crate::audit::Audit::refused("title-fixes", BAD_TABLE);
    };
    crate::audit::run(
        "title-fixes",
        &table,
        image,
        observed,
        &[SEAM],
        REFUSALS,
        decode,
        |row| (row.rva, row.bytes.len(), row.form.writes()),
        shape,
    )
}

/// Called before title entry. VINT's Seasonal and Varied modes never run
/// alongside the independent EngineHook fix which also changes season saves.
pub fn with_weather(image_base: usize, observed: &ImageIdentity, settings: &enginehook_settings::model::Settings) -> Result<(), Refusal> {
    use enginehook_settings::model::DynamicWeather;
    let mode = settings.dynamic_weather;
    if mode == DynamicWeather::Off {
        return install(image_base, observed, settings.fixes);
    }
    if settings.fixes.on(Fix::Weather) {
        return Err(Refusal::new("dynamic-weather-conflicts-with-fix-weather"));
    }
    if observed.blake3 != "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93" {
        return Err(Refusal::new("dynamic-weather-image"));
    }
    let table = SiteTable::parse(ROWS).map_err(|_| BAD_TABLE)?;
    install_selected(&table, image_base, observed, settings.fixes, mode == DynamicWeather::Seasonal)?;
    // SAFETY: boot owns this exact image for the process lifetime, has not
    // entered it, and each installer compares its sites before writing.
    if mode == DynamicWeather::Seasonal {
        unsafe { vint_weather::seasonal::install(&observed.blake3, image_base, rain::after_update) }
            .map_err(|why| {
                tracing::error!(%why, "Seasonal weather installation stopped");
                Refusal::new("seasonal-weather-install")
            })?;
    } else {
        let variance = vint_weather::Variance::parse(settings.weather_variance.key())
            .ok_or(Refusal::new("varied-weather-variance"))?;
        let config = vint_weather::Settings { variance, ..Default::default() };
        // SAFETY: as above. Varied uses the script tick. Dry rain keeps the original update.
        unsafe { vint_weather::start(image_base, config) }.map_err(|error| {
            tracing::error!(why = %error.0, "Varied weather installation stopped");
            Refusal::new("varied-weather-install")
        })?;
    }
    tracing::info!(mode = mode.key(), rain = settings.fixes.on(Fix::DryRain), "VINT weather active");
    Ok(())
}

#[cfg(test)]
mod vint_weather_tests {
    use super::*;
    use enginehook_settings::model::{DynamicWeather, Settings};

    #[test]
    fn seasonal_takes_over_only_the_shared_weather_update() {
        let table = SiteTable::parse(ROWS).unwrap();
        let rows: Vec<_> = table.sites.iter().map(|entry| decode(entry).unwrap()).collect();
        let taken: Vec<_> = rows.iter().filter(|r| writes_here(r, false) && !writes_here(r, true)).collect();
        assert_eq!(taken.len(), 1);
        assert_eq!(taken[0].name, "weather_update");
        assert!(taken[0].fixes.contains(&Fix::DryRain));
        assert!(taken[0].fixes.contains(&Fix::Weather));
        assert!(rows.iter().filter(|r| r.fixes.contains(&Fix::DryRain)).all(|r| !writes_here(r, true)));
    }

    #[test]
    fn schedules_require_the_reviewed_build_and_exclude_the_stuck_weather_fix() {
        assert!(crate::boot::weather_sites().is_empty());
        let observed = ImageIdentity::unknown();
        for dynamic_weather in [DynamicWeather::Seasonal, DynamicWeather::Varied] {
            let mut settings = Settings { dynamic_weather, fixes: Fixes::NONE, ..Default::default() };
            assert_eq!(with_weather(0, &observed, &settings), Err(Refusal::new("dynamic-weather-image")));
            settings.fixes.set(Fix::Weather, true);
            assert_eq!(with_weather(0, &observed, &settings), Err(Refusal::new("dynamic-weather-conflicts-with-fix-weather")));
            assert!(crate::boot::weather_sites().is_empty());
        }
    }
}
