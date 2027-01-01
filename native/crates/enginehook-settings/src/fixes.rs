//! The switches of the title fixes: faults of the title itself that other
//! projects corrected, each with its own `fix_*` key (file only, read once at
//! start). The sources are in `NOTICE`.

/// One title fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    MixerLock,
    FastTurns,
    RainFog,
    VehicleBuffers,
    FullPool,
    SlowFrames,
    EarlyStart,
    MenuIdle,
    ReflectionReset,
    EventPool,
    DrawSearch,
    ExposureWait,
    DetailPoints,
    RecordSets,
    BrokenHalves,
    MissingPart,
    ResetPass,
    ScriptEnd,
    LateUnsubscribe,
    SaveWait,
    ProbeGrid,
    ProbeQueues,
    UnderwaterGlass,
    HairSunShadow,
    ShadowEffect,
    EmptyRequest,
    NoModelKey,
    FullReflections,
    StuntJumps,
    LostLines,
    MissionMixups,
    MinigameControls,
    FullPicks,
    StuckMoments,
    SleepScene,
    SoftTriggers,
    HideoutRemark,
    MiddleLift,
    ThirdMood,
    WaterLevel,
    MovedFurniture,
    TvCall,
    WantedLimit,
    HideoutTalks,
    SecondGroup,
    OwnDispute,
    Weather,
    DryRain,
    ScriptTime,
    UnsureTiming,
    TiringPrompt,
    RoadDetail,
}

impl Fix {
    pub const ALL: [Fix; 52] = [
        Fix::MixerLock,
        Fix::FastTurns,
        Fix::RainFog,
        Fix::VehicleBuffers,
        Fix::FullPool,
        Fix::SlowFrames,
        Fix::EarlyStart,
        Fix::MenuIdle,
        Fix::ReflectionReset,
        Fix::EventPool,
        Fix::DrawSearch,
        Fix::ExposureWait,
        Fix::DetailPoints,
        Fix::RecordSets,
        Fix::BrokenHalves,
        Fix::MissingPart,
        Fix::ResetPass,
        Fix::ScriptEnd,
        Fix::LateUnsubscribe,
        Fix::SaveWait,
        Fix::ProbeGrid,
        Fix::ProbeQueues,
        Fix::UnderwaterGlass,
        Fix::HairSunShadow,
        Fix::ShadowEffect,
        Fix::EmptyRequest,
        Fix::NoModelKey,
        Fix::FullReflections,
        Fix::StuntJumps,
        Fix::LostLines,
        Fix::MissionMixups,
        Fix::MinigameControls,
        Fix::FullPicks,
        Fix::StuckMoments,
        Fix::SleepScene,
        Fix::SoftTriggers,
        Fix::HideoutRemark,
        Fix::MiddleLift,
        Fix::ThirdMood,
        Fix::WaterLevel,
        Fix::MovedFurniture,
        Fix::TvCall,
        Fix::WantedLimit,
        Fix::HideoutTalks,
        Fix::SecondGroup,
        Fix::OwnDispute,
        Fix::Weather,
        Fix::DryRain,
        Fix::ScriptTime,
        Fix::UnsureTiming,
        Fix::TiringPrompt,
        Fix::RoadDetail,
    ];

    /// The fixes that are off without a key: not proven to be a mistake of the
    /// title, or not yet complete. Each has a key of its own, whose text says
    /// why, after "Off at first:".
    pub const OFF: &[Fix] = &[
        Fix::SleepScene,
        Fix::SoftTriggers,
        Fix::HideoutRemark,
        Fix::MiddleLift,
        Fix::ThirdMood,
        Fix::WaterLevel,
        Fix::MovedFurniture,
        Fix::TvCall,
        Fix::WantedLimit,
        Fix::HideoutTalks,
        Fix::SecondGroup,
        Fix::OwnDispute,
        Fix::UnsureTiming,
        Fix::TiringPrompt,
    ];

    /// Whether it is on without a key.
    pub fn default_on(self) -> bool {
        !Fix::OFF.contains(&self)
    }

    /// The key in the settings file.
    pub const fn key(self) -> &'static str {
        match self {
            Fix::MixerLock => "fix_mixer_lock",
            Fix::FastTurns => "fix_fast_turns",
            Fix::RainFog => "fix_rain_fog",
            Fix::VehicleBuffers => "fix_vehicle_buffers",
            Fix::FullPool => "fix_full_pool",
            Fix::SlowFrames => "fix_slow_frames",
            Fix::EarlyStart => "fix_early_start",
            Fix::MenuIdle => "fix_menu_idle",
            Fix::ReflectionReset => "fix_reflection_reset",
            Fix::EventPool => "fix_event_pool",
            Fix::DrawSearch => "fix_draw_search",
            Fix::ExposureWait => "fix_exposure_wait",
            Fix::DetailPoints => "fix_detail_points",
            Fix::RecordSets => "fix_record_sets",
            Fix::BrokenHalves => "fix_broken_halves",
            Fix::MissingPart => "fix_missing_part",
            Fix::ResetPass => "fix_reset_pass",
            Fix::ScriptEnd => "fix_script_end",
            Fix::LateUnsubscribe => "fix_late_unsubscribe",
            Fix::SaveWait => "fix_save_wait",
            Fix::ProbeGrid => "fix_probe_grid",
            Fix::ProbeQueues => "fix_probe_queues",
            Fix::UnderwaterGlass => "fix_underwater_glass",
            Fix::HairSunShadow => "fix_hair_sun_shadow",
            Fix::ShadowEffect => "fix_shadow_effect",
            Fix::EmptyRequest => "fix_empty_request",
            Fix::NoModelKey => "fix_no_model_key",
            Fix::FullReflections => "fix_full_reflections",
            Fix::StuntJumps => "fix_stunt_jumps",
            Fix::LostLines => "fix_lost_lines",
            Fix::MissionMixups => "fix_mission_mixups",
            Fix::MinigameControls => "fix_minigame_controls",
            Fix::FullPicks => "fix_full_picks",
            Fix::StuckMoments => "fix_stuck_moments",
            Fix::SleepScene => "fix_sleep_scene",
            Fix::SoftTriggers => "fix_soft_triggers",
            Fix::HideoutRemark => "fix_hideout_remark",
            Fix::MiddleLift => "fix_middle_lift",
            Fix::ThirdMood => "fix_third_mood",
            Fix::WaterLevel => "fix_water_level",
            Fix::MovedFurniture => "fix_moved_furniture",
            Fix::TvCall => "fix_tv_call",
            Fix::WantedLimit => "fix_wanted_limit",
            Fix::HideoutTalks => "fix_hideout_talks",
            Fix::SecondGroup => "fix_second_group",
            Fix::OwnDispute => "fix_own_dispute",
            Fix::Weather => "fix_weather",
            Fix::DryRain => "fix_dry_rain",
            Fix::ScriptTime => "fix_script_time",
            Fix::UnsureTiming => "fix_unsure_timing",
            Fix::TiringPrompt => "fix_tiring_prompt",
            Fix::RoadDetail => "fix_road_detail",
        }
    }

    /// Whether an earlier build had it off without a key.
    pub(crate) const fn was_off(self) -> bool {
        matches!(self, Fix::Weather | Fix::DryRain)
    }

    /// The name a window shows: what the fix does when on, never the defect.
    pub const fn label(self) -> &'static str {
        match self {
            Fix::MixerLock => "Prevent sound freezes",
            Fix::FastTurns => "Sharper fast turns",
            Fix::RainFog => "Steady fog in rain",
            Fix::VehicleBuffers => "Prevent vehicle crashes",
            Fix::FullPool => "Prevent pool crashes",
            Fix::SlowFrames => "Keep running when slow",
            Fix::EarlyStart => "Wait at the start",
            Fix::MenuIdle => "Prevent menu crashes",
            Fix::ReflectionReset => "Free reflections once",
            Fix::EventPool => "All events of the job pool",
            Fix::DrawSearch => "End searches for gone parts",
            Fix::ExposureWait => "Measure brightness in order",
            Fix::DetailPoints => "Prevent detail crashes",
            Fix::RecordSets => "Prevent animation crashes",
            Fix::BrokenHalves => "Prevent breakage crashes",
            Fix::MissingPart => "Prevent hit crashes",
            Fix::ResetPass => "Prevent reset crashes",
            Fix::ScriptEnd => "Clean end of a session",
            Fix::LateUnsubscribe => "Prevent listener crashes",
            Fix::SaveWait => "Full time to save",
            Fix::ProbeGrid => "Indirect light as set",
            Fix::ProbeQueues => "Prevent test queue crashes",
            Fix::UnderwaterGlass => "See through glass in water",
            Fix::HairSunShadow => "Hair shadows from the sun",
            Fix::ShadowEffect => "Prevent shadow crashes",
            Fix::EmptyRequest => "Prevent request crashes",
            Fix::NoModelKey => "Prevent model crashes",
            Fix::FullReflections => "Full-size reflections",
            Fix::StuntJumps => "Keep stunt jumps on",
            Fix::LostLines => "Restore lost lines",
            Fix::MissionMixups => "Clear mission mix-ups",
            Fix::MinigameControls => "Full minigame controls",
            Fix::FullPicks => "Full random choice",
            Fix::StuckMoments => "Keep things moving",
            Fix::SleepScene => "Both ways to go to sleep",
            Fix::SoftTriggers => "Easier breathing",
            Fix::HideoutRemark => "One more hideout remark",
            Fix::MiddleLift => "Hold the middle lift",
            Fix::ThirdMood => "Third mood in talks",
            Fix::WaterLevel => "All water levels",
            Fix::MovedFurniture => "Clear the old furniture",
            Fix::TvCall => "Television after a call",
            Fix::WantedLimit => "Five stars after missions",
            Fix::HideoutTalks => "Talks at hideouts",
            Fix::SecondGroup => "Player against both groups",
            Fix::OwnDispute => "Everyone their own dispute",
            Fix::Weather => "Unstick the weather",
            Fix::DryRain => "Add missing raindrops",
            Fix::ScriptTime => "Steady mission timing",
            Fix::UnsureTiming => "Steady timing in more places",
            Fix::TiringPrompt => "Prompts that do not tire",
            Fix::RoadDetail => "Sharp roads at speed",
        }
    }

    /// The comment lines above the key in the file.
    pub const fn about(self) -> &'static [&'static str] {
        match self {
            Fix::MixerLock => &["The sound mixer gives its lock back when it has nothing to play (a possible freeze)"],
            Fix::FastTurns => &["Full motion data on fast camera turns (less smearing with an upscaler)"],
            Fix::RainFog => &["Ground fog no longer jumps for one frame in rain"],
            Fix::VehicleBuffers => &["Two threads can no longer resize one vehicle buffer at once (crash or freeze)"],
            Fix::FullPool => &["A full element pool skips the new element, does not end the game"],
            Fix::SlowFrames => &["Several slow frames in a row do not end the game (cards short of memory)"],
            Fix::EarlyStart => &["Work that starts before its memory is set up waits for it, does not end the game"],
            Fix::MenuIdle => &["A file that is not in the game's tables has no type, does not end the game (seen in the main menu)"],
            Fix::ReflectionReset => &["Changing a setting with ray tracing at Ultra frees its reflection buffers once, not twice"],
            Fix::EventPool => &["The physics jobs can use all 40 of their events, not 32 (possible crash or freeze with much going on)"],
            Fix::DrawSearch => &["Drawing an object that has just gone no longer searches for it without end (a still picture)"],
            Fix::ExposureWait => &["The picture's brightness is measured after the last measure is cleared, not while (possible flicker)"],
            Fix::DetailPoints => &["A list of points of an object is cut to what the game has room to read (possible crash after a pause or at high fps)"],
            Fix::RecordSets => &["An object that is asked for many animations while it is not updated no longer writes outside its memory (possible crash in long sessions)"],
            Fix::BrokenHalves => &["When an object breaks in two, a part fixed to a piece that is gone is left behind, does not end the game"],
            Fix::MissingPart => &["A deadly hit on something the game is just taking away is left out, does not end the game"],
            Fix::ResetPass => &["Changing the picture's size or quality before the map is set up skips the map's part, does not end the game"],
            Fix::ScriptEnd => &["When you load a save or leave, the scripts' last objects are cleared too (possible end of the game at that moment)"],
            Fix::LateUnsubscribe => &["Two threads can no longer clash over a list of listeners that is just being taken down (possible crash, rare)"],
            Fix::SaveWait => &["Saving, photos and screen captures wait three seconds for memory at any frame rate, not 100 frames (a save could fail at high fps)"],
            Fix::ProbeGrid => &["Indirect light set lower after Ultra gets its own coarser probe grid at once; it kept the one of Ultra until a restart (lower fps)"],
            Fix::ProbeQueues => &["A person's queue of shape tests ends when it is empty itself, not when all queues are (possible crash in crowds)"],
            Fix::UnderwaterGlass => &["Glass drawn after the water shows what is behind it, not black"],
            Fix::HairSunShadow => &["Ray-traced sun shadows fall from hair also when the lamps' ray-traced shadows are off"],
            Fix::ShadowEffect => &["After a change of settings the shadows are drawn with their new effect, not with the one just freed (possible crash)"],
            Fix::EmptyRequest => &["A script's request to a person ends when its event has just gone, does not end the game"],
            Fix::NoModelKey => &["An object that has no model is passed over when models are loaded, does not end the game"],
            Fix::FullReflections => &["With global illumination at Ultra, reflections are filtered over the whole picture, not a part of it, and those on water get their last pass (dots on metal and wet ground)"],
            Fix::StuntJumps => &["Stunt jumps no longer stay off after one mission when you leave its car at the wrong moment"],
            Fix::LostLines => &["Spoken lines that never came are heard, and a few no longer repeat without end"],
            Fix::MissionMixups => &["In missions, orders meant for one person, car or lift no longer go to another"],
            Fix::MinigameControls => &["The twin-stick arcade shooter also aims and fires straight up and down"],
            Fix::FullPicks => &["Random picks of a line, a place or a move also give the last one of their list"],
            Fix::StuckMoments => &["Trains run again after one mission, and a partner you call comes"],
            Fix::SleepScene => &[
                "Going to sleep shows its other scene, the one with the alarm, half the time",
                "Off at first: this may be intended by the game",
            ],
            Fix::SoftTriggers => &[
                "Meditation takes both triggers pressed to nine tenths, not only fully",
                "Off at first: this may be intended by the game",
            ],
            Fix::HideoutRemark => &[
                "At one more hideout a general remark is heard half the time",
                "Off at first: the usual reminder can then follow right after the remark",
            ],
            Fix::MiddleLift => &[
                "In one mission the middle lift waits when you leave your companion in it, not the lift beside it",
                "Off at first: the lift may then stay open for good and stop the mission",
            ],
            Fix::ThirdMood => &[
                "In story talks a third mood can come also when the two leads are not on good terms",
                "Off at first: this looks intended by the game, which keeps it for good terms",
            ],
            Fix::WaterLevel => &[
                "A water level chosen at random can also be the normal one, not only low or high",
                "Off at first: this may be intended by the game",
            ],
            Fix::MovedFurniture => &[
                "When the furniture of the safehouse is moved, the old set goes at once, not at the end of that step",
                "Off at first: another set, which the map itself may hold, would then stay",
            ],
            Fix::TvCall => &[
                "The television goes on as soon as a phone call ends",
                "Off at first: the game already does this when the phone closes",
            ],
            Fix::WantedLimit => &[
                "After eight missions the wanted level stops at five stars again, not at six",
                "Off at first: this may be intended by the game",
            ],
            Fix::HideoutTalks => &[
                "At six hideouts the talk starts half the time; as shipped it never does",
                "Off at first: this may be intended by the game",
            ],
            Fix::SecondGroup => &[
                "In one encounter the player is set against a second group too, not twice against the first",
                "Off at first: this may be intended by the game",
            ],
            Fix::OwnDispute => &[
                "In one encounter with cars the second and third person end by their own dispute, not the first one's",
                "Off at first: this may be intended by the game",
            ],
            Fix::Weather => &[
                "Weather stuck by a script is let go and the season follows the story.",
                "WARNING: saves made while this is on keep the new season; switching it off does not undo that.",
                "Keep a copy of your saves first",
            ],
            Fix::DryRain => &["Shows falling drops in rainy weather that has none (changes the look)"],
            Fix::ScriptTime => &["Button prompts, waits and reactions in missions take as long at a high frame rate as at 30 fps"],
            Fix::UnsureTiming => &[
                "Some more waits and steps of scripts last as long at a high frame rate as at 30 fps",
                "Off at first: these places may not run once in every frame, and would then be too slow",
            ],
            Fix::TiringPrompt => &[
                "In one fight challenge each button prompt starts as easy as the first",
                "Off at first: this may be intended by the game",
            ],
            Fix::RoadDetail => &["Large surfaces ahead keep their full texture detail while driving fast, above about 100 km/h"],
        }
    }

    pub(crate) fn by_key(key: &str) -> Option<Fix> {
        Fix::ALL.into_iter().find(|fix| fix.key() == key)
    }
}

/// Which fixes are on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fixes([bool; Fix::ALL.len()]);

/// The fixes without a key: [`Fix::default_on`].
impl Default for Fixes {
    fn default() -> Self {
        Fixes(Fix::ALL.map(Fix::default_on))
    }
}

impl Fixes {
    /// Every fix off.
    pub const NONE: Fixes = Fixes([false; Fix::ALL.len()]);

    pub fn on(&self, fix: Fix) -> bool {
        self.0[fix as usize]
    }

    pub fn set(&mut self, fix: Fix, on: bool) {
        self.0[fix as usize] = on;
    }

    /// These switches with `fix` on.
    pub fn with(mut self, fix: Fix) -> Self {
        self.set(fix, true);
        self
    }
}
