//! The words of the settings (names, values, help), shared by the F10 menu
//! ([`crate::menu_view`]) and the launcher.

use enginehook_text::t;

use crate::knobs::{KNOBS, LEVELS};
use crate::model::{Applies, Field, Fsr4Model, Settings, Upscaler, own_upscaler};
use crate::words::{shown, switch};

/// The FSR 4 choice in the menu while the user's own upscaler answers its calls.
pub(crate) const OWN_LABEL: enginehook_text::Text = t::F10_UPSCALER_OWN;
pub(crate) const OWN_ABOUT: enginehook_text::Text = t::F10_UPSCALER_OWN_ABOUT;
pub(crate) const OWN_MODEL: enginehook_text::Text = t::F10_UPSCALER_OWN_MODEL;

/// The value text of `field`.
pub fn value_text(settings: &Settings, field: Field) -> &'static str {
    match field {
        Field::FpsCap => settings.fps_cap.label(settings.present),
        Field::Present => settings.present.label(),
        Field::Internal => match settings.wide.size() {
            Some(_) => settings.wide.label(),
            None => settings.internal.label(),
        },
        Field::Upscaler if settings.upscaler == Upscaler::Temporal && own_upscaler() => OWN_LABEL.get(),
        Field::Upscaler => settings.upscaler.label(),
        Field::RenderScale => match settings.render_percent() {
            100 if !settings.upscaler.scales() => t::F10_SCALE_NATIVE.get(),
            _ if settings.upscaler == Upscaler::Rockstar => t::F10_SCALE_GAME.get(),
            100 => t::F10_SCALE_100.get(),
            77 => t::F10_SCALE_77.get(),
            67 => t::F10_SCALE_67.get(),
            59 => t::F10_SCALE_59.get(),
            50 => t::F10_SCALE_50.get(),
            _ => "?",
        },
        Field::Fsr4Model if settings.fsr4_model == Fsr4Model::Auto && own_upscaler() => t::F10_AUTO.get(),
        Field::Fsr4Model => settings.fsr4_model.label(),
        Field::Language => settings.language.label(),
        Field::InterfaceLanguage => crate::model::interface_language_label(settings.interface_language),
        Field::Subtitles => switch(settings.subtitles),
        Field::AntiLag => switch(settings.anti_lag),
        Field::FirstPerson => switch(settings.first_person),
        Field::FirstPersonFov => settings.first_person_fov.label(),
        Field::TextureDetail => settings.texture_detail.label(),
        Field::Effect(effect) => switch(settings.effects.on(effect)),
        Field::PerfOverlay => settings.perf_overlay.label(),
        Field::OverlayCorner => settings.overlay_corner.label(),
        Field::CounterSize => settings.counter_size.label(),
        Field::OverlayScale => match settings.overlay_scale {
            1 => t::F10_SIZE_SMALL.get(),
            2 => t::F10_SIZE_MEDIUM.get(),
            _ => t::F10_SIZE_LARGE.get(),
        },
        Field::Title(index) => match (KNOBS.get(index), settings.title.get(index).copied().flatten()) {
            (Some(_), None) => t::COMMON_DEFAULT.get(),
            (Some(knob), Some(choice)) => knob.kind.label(choice).map_or("?", shown),
            (None, _) => "?",
        },
        Field::Profile => match settings.profile() {
            Some(profile) => profile.label(),
            None if settings.title.iter().all(Option::is_none) => t::COMMON_DEFAULT.get(),
            None => t::COMMON_CUSTOM.get(),
        },
        Field::Preset => match settings.preset() {
            None => t::COMMON_CUSTOM.get(),
            Some(None) => t::COMMON_DEFAULT.get(),
            Some(Some(level)) => LEVELS.get(usize::from(level)).copied().map_or("?", shown),
        },
    }
}

/// The label of `field`.
pub fn label_text(field: Field) -> &'static str {
    match field {
        Field::FpsCap => t::F10_FPS_CAP.get(),
        Field::Present => t::F10_PRESENT.get(),
        Field::Internal => t::F10_OUTPUT.get(),
        Field::Upscaler => t::F10_UPSCALER.get(),
        Field::RenderScale => t::F10_RENDER_SCALE.get(),
        Field::Fsr4Model => t::F10_FSR4_MODEL.get(),
        Field::Language => t::F10_LANGUAGE.get(),
        Field::InterfaceLanguage => t::F10_INTERFACE_LANGUAGE.get(),
        Field::Subtitles => t::F10_SUBTITLES.get(),
        // A product's name.
        Field::AntiLag => "AMD Anti-Lag 2",
        Field::FirstPerson => t::F10_FIRST_PERSON.get(),
        Field::FirstPersonFov => t::F10_FIRST_PERSON_FOV.get(),
        Field::TextureDetail => t::F10_TEXTURE_DETAIL.get(),
        Field::PerfOverlay => t::F10_PERF_OVERLAY.get(),
        Field::OverlayCorner => t::F10_COUNTER_CORNER.get(),
        Field::CounterSize => t::F10_COUNTER_SIZE.get(),
        Field::OverlayScale => t::F10_TEXT_SIZE.get(),
        Field::Title(index) => KNOBS.get(index).map_or("?", |k| k.label.get()),
        Field::Preset => t::F10_PRESET.get(),
        Field::Profile => t::F10_PROFILE.get(),
        Field::Effect(effect) => effect.label(),
    }
}

/// The one-line description of `field` shown under the focused row.
pub fn about_text(settings: &Settings, field: Field) -> &'static str {
    match field {
        Field::Title(index) => KNOBS.get(index).map_or("", |k| k.about.get()),
        Field::Upscaler if settings.upscaler == Upscaler::Temporal && own_upscaler() => OWN_ABOUT.get(),
        Field::Fsr4Model if own_upscaler() => OWN_MODEL.get(),
        Field::Upscaler => settings.upscaler.about(),
        Field::Preset => t::F10_PRESET_ABOUT.get(),
        Field::Profile => t::F10_PROFILE_ABOUT.get(),
        Field::FpsCap => t::F10_FPS_CAP_ABOUT.get(),
        Field::Present => t::F10_PRESENT_ABOUT.get(),
        Field::Internal => t::F10_OUTPUT_ABOUT.get(),
        Field::RenderScale => t::F10_RENDER_SCALE_ABOUT.get(),
        Field::Fsr4Model => t::F10_FSR4_MODEL_ABOUT.get(),
        Field::PerfOverlay => t::F10_PERF_OVERLAY_ABOUT.get(),
        Field::OverlayCorner => t::F10_COUNTER_CORNER_ABOUT.get(),
        Field::CounterSize => t::F10_COUNTER_SIZE_ABOUT.get(),
        Field::OverlayScale => t::F10_TEXT_SIZE_ABOUT.get(),
        Field::Language => t::F10_LANGUAGE_ABOUT.get(),
        Field::InterfaceLanguage => t::F10_INTERFACE_LANGUAGE_ABOUT.get(),
        Field::Subtitles => t::F10_SUBTITLES_ABOUT.get(),
        Field::AntiLag => t::F10_ANTI_LAG_ABOUT.get(),
        Field::FirstPerson => t::F10_FIRST_PERSON_ABOUT.get(),
        Field::FirstPersonFov => t::F10_FIRST_PERSON_FOV_ABOUT.get(),
        Field::TextureDetail => t::F10_TEXTURE_DETAIL_ABOUT.get(),
        Field::Effect(effect) => effect.about(),
    }
}

/// When a change shows, in a word or two for a row.
pub fn applies_mark(applies: Applies) -> &'static str {
    let text = match applies {
        Applies::Now => t::F10_MARK_NOW,
        Applies::TitleReset => t::F10_MARK_PAUSE,
        Applies::NextLaunch => t::F10_MARK_NEXT_START,
        Applies::NotWired => t::F10_MARK_NOT_USED,
    };
    text.get()
}

/// When a change of `field` shows, as a sentence.
pub fn applies_text(field: Field) -> &'static str {
    let text = match (field, field.applies()) {
        (_, Applies::Now) => t::F10_APPLIES_NOW,
        (Field::Preset | Field::Profile, Applies::TitleReset) => t::F10_APPLIES_PART_PAUSE,
        (Field::Preset | Field::Profile, Applies::NextLaunch) => t::F10_APPLIES_PART_NEXT_START,
        (_, Applies::TitleReset) => t::F10_APPLIES_PAUSE,
        (_, Applies::NextLaunch) => t::F10_APPLIES_NEXT_START,
        (_, Applies::NotWired) => t::F10_APPLIES_NOT_USED,
    };
    text.get()
}
