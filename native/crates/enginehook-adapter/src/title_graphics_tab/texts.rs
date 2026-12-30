//! The texts the title does not have: the tab, its sections, three level names
//! and the name and description of each row. Names and descriptions come from
//! the settings table; there is no second list.

use std::collections::HashMap;
use std::ffi::CString;

use enginehook_settings::knobs::{KNOBS, Kind, Knob, Section, joaat};
use enginehook_settings::model::Applies;

use super::decode::{Tab, members};

/// The key of setting `index`'s name.
pub fn name_key(index: usize) -> u32 {
    joaat(&format!("enginehook.{}", KNOBS[index].key))
}

/// The key of its description while `choice` is in use; `None`: a value that is
/// not one of its choices.
pub fn about_key(index: usize, choice: Option<u8>) -> u32 {
    let choice = choice.filter(|_| says_value(&KNOBS[index]));
    joaat(&choice.map_or_else(
        || format!("enginehook.{}.about", KNOBS[index].key),
        |choice| format!("enginehook.{}.about.{choice}", KNOBS[index].key),
    ))
}

/// Whether the description names the value: the row itself shows a plain number
/// or the title's word for one of ours.
fn says_value(knob: &Knob) -> bool {
    knob.state.adjustable() && matches!(knob.kind, Kind::Choices(_))
}

fn about(knob: &Knob, choice: Option<u8>) -> String {
    let mut text = format!("{}.", knob.about);
    let mut say = |more: &str| {
        text.push(' ');
        text.push_str(more);
        text.push('.');
    };
    if let Some(why) = knob.state.why() {
        say(why);
        return text;
    }
    if let Some(label) = choice.and_then(|choice| knob.kind.label(choice)) {
        say(&format!("Now: {label}"));
    }
    if let Some(risk) = knob.advanced {
        say(&format!("Advanced: {risk}"));
    }
    if knob.applies == Applies::NextLaunch {
        say("Takes effect at the next start of the game");
    }
    text
}

/// Every text by its key.
pub fn all(tab: &Tab) -> HashMap<u32, CString> {
    // The title draws these with its own font, which has the English letters only.
    enginehook_text::in_language(enginehook_text::Lang::En, || all_english(tab))
}

fn all_english(tab: &Tab) -> HashMap<u32, CString> {
    let mut texts = HashMap::new();
    let mut put = |key: u32, text: &str| {
        // The table's texts hold no zero byte (a test reads them all).
        let text = CString::new(text).unwrap_or_default();
        debug_assert!(!texts.contains_key(&key), "two texts with one key");
        texts.insert(key, text);
    };
    put(tab.name, Section::Graphics.label());
    put(tab.title, Section::Graphics.label());
    put(tab.advanced_section, Section::AdvancedGraphics.label());
    put(tab.video_section, Section::Video.label());
    put(tab.ultra, "Ultra");
    put(tab.custom, "Custom");
    put(tab.special, "Special");
    for index in members() {
        let knob = &KNOBS[index];
        put(name_key(index), knob.label.english());
        put(about_key(index, None), &about(knob, None));
        if says_value(knob) {
            for choice in 0..knob.kind.count() as u8 {
                put(about_key(index, Some(choice)), &about(knob, Some(choice)));
            }
        }
    }
    texts
}
