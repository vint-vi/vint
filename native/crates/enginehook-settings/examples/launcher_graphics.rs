//! VINT, 2026-12-30. Keep the offline launcher in sync with F10.
//! From native, run cargo run -p enginehook-settings --example launcher_graphics
//! and review the generated catalog. The launcher needs no native binary to browse it.

use enginehook_settings::{
    effects::Effect,
    knobs::{self, KNOBS},
    model::{Applies, Field},
    profiles::Profile,
};
use std::fmt::Write;
use std::path::Path;

const FILE: &str = "../../../launcher/NativeGraphics.g.cs";

// Keep the native field names here. Only the launcher knows its aliases.
// FullQuality is a virtual preset, so it has no INI key.
fn write_timings(out: &mut String, title: &[(String, Field)]) {
    use Field::{
        AntiLag, CounterSize, FirstPerson, FirstPersonFov, FpsCap, Fsr4Model, InterfaceLanguage, Internal, Language,
        OverlayCorner, OverlayScale, PerfOverlay, Present, Preset, Profile, RenderScale, Subtitles, TextureDetail, Upscaler,
    };
    let settings = [
        ("fps_cap", FpsCap),
        ("present", Present),
        ("internal_resolution", Internal),
        ("upscaler", Upscaler),
        ("render_scale", RenderScale),
        ("fsr4_model", Fsr4Model),
        ("perf_overlay", PerfOverlay),
        ("overlay_corner", OverlayCorner),
        ("counter_size", CounterSize),
        ("overlay_scale", OverlayScale),
        ("FullQuality", Preset),
        ("vint_profile", Profile),
        ("language", Language),
        ("interface_language", InterfaceLanguage),
        ("subtitles", Subtitles),
        ("anti_lag", AntiLag),
        ("first_person", FirstPerson),
        ("first_person_fov", FirstPersonFov),
        ("texture_detail", TextureDetail),
    ];
    let effects = Effect::ALL.map(|effect| (effect.key(), Field::Effect(effect)));
    let titles = title.iter().map(|(name, field)| (name.as_str(), *field));
    out.push_str("\n        internal static string Timing(string field) => field switch {\n");
    for (name, field) in settings.into_iter().chain(effects).chain(titles) {
        let label = match field.applies() {
            Applies::Now => "",
            Applies::TitleReset => "After a short pause",
            Applies::NextLaunch => "Next launch",
            Applies::NotWired => panic!("Do not offer unwired setting {name} in the launcher"),
        };
        writeln!(out, "            {name:?} => {label:?},").unwrap();
    }
    out.push_str("            _ => null\n        };\n");
}

fn catalog() -> String {
    let mut title = Vec::new();
    let profiles = Profile::ALL.map(|p| p.choices());
    let mut out = String::from(
        "// Generated from enginehook-settings by the launcher_graphics example.\n\
         namespace Vint.Launcher\n{\n    internal static partial class NativeGraphics\n    {\n",
    );
    out.push_str("        static Row[] Catalog() => new Row[] {\n");
    for (i, knob) in KNOBS.iter().enumerate() {
        if !knob.state.adjustable() {
            continue;
        }
        // Keep risk-bearing settings in F10, with their warning. Include
        // metadata for rows the launcher already maps to a shared control.
        if knob.advanced.is_some() && !matches!(knob.key, "rt_sun" | "rt_moving_things" | "hair_memory" | "motion_blur" | "draw_distance") {
            continue;
        }
        title.push((format!("title.{}", knob.key), Field::Title(i)));
        let choices = (0..knob.kind.count()).map(|n| knob.kind.file_value(n as u8).unwrap()).collect::<Vec<_>>().join("|");
        let values = profiles.each_ref().map(|profile| {
            profile.iter().find(|(index, _)| *index == i).and_then(|(_, c)| *c)
                .and_then(|c| knob.kind.file_value(c)).unwrap_or_else(|| "title".into())
        });
        let preset = if knobs::preset_members().any(|index| index == i) {
            (0..=knobs::MAX_LEVEL)
                .map(|level| knob.kind.file_value(knobs::preset_choice(i, level)).unwrap())
                .collect::<Vec<_>>()
                .join("|")
        } else {
            String::new()
        };
        let label = knob.label.english();
        let help = knob.about.english();
        let group = knob.group.label();
        let risk = knob.advanced.map(|why| why.english()).unwrap_or_default();
        writeln!(out, "            new Row(\"title.{}\", {group:?}, {label:?}, {help:?}, {choices:?}, {:?}, {risk:?}, {preset:?}),", knob.key, values.join("|")).unwrap();
    }
    out.push_str("        };\n");
    write_timings(&mut out, &title);
    out.push_str("    }\n}\n");
    out
}

fn main() -> std::io::Result<()> {
    std::fs::write(Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE), catalog())
}

#[test]
fn launcher_graphics_match_f10() {
    assert_eq!(Profile::ALL.map(Profile::key), ["series-s", "series-x", "ps5", "ps5-pro"]);
    let saved = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE)).unwrap();
    let generated = catalog();
    assert_eq!(saved.replace("\r\n", "\n"), generated, "Regenerate the launcher_graphics example");

    // Every displayed title field needs exactly one timing, even if immediate.
    for line in generated.lines().filter_map(|line| line.trim_start().strip_prefix("new Row(\"")) {
        let name = line.split_once('"').unwrap().0;
        assert_eq!(generated.matches(&format!("{name:?} => ")).count(), 1, "{name}");
    }
    for (name, label) in [
        ("title.lighting", ""),
        ("title.ambient_lighting", "After a short pause"),
        ("title.rt_structure", "Next launch"),
        ("interface_language", ""),
        ("language", "Next launch"),
        ("render_scale", "After a short pause"),
        ("effect_vignette", "Next launch"),
    ] {
        assert!(generated.contains(&format!("{name:?} => {label:?},")), "{name}");
    }
}
