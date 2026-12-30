//! VINT, 2026-12-30. Keep the offline launcher in sync with F10.
//! From native, run cargo run -p enginehook-settings --example launcher_graphics
//! and review the generated catalog. The launcher needs no native binary to browse it.

use enginehook_settings::{knobs::{self, KNOBS}, profiles::Profile};
use std::fmt::Write;
use std::path::Path;

const FILE: &str = "../../../launcher/NativeGraphics.g.cs";

fn catalog() -> String {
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
    out.push_str("        };\n    }\n}\n");
    out
}

fn main() -> std::io::Result<()> {
    std::fs::write(Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE), catalog())
}

#[test]
fn launcher_graphics_match_f10() {
    assert_eq!(Profile::ALL.map(Profile::key), ["series-s", "series-x", "ps5", "ps5-pro"]);
    let saved = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE)).unwrap();
    assert_eq!(saved.replace("\r\n", "\n"), catalog(), "Regenerate the launcher_graphics example");
}
