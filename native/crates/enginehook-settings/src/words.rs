//! The values of the title's settings in the language in use. Their English
//! labels are also what the settings file holds ([`crate::knobs::Kind`]), so
//! they stay as they are in the tables and are put into words here, when shown.

use enginehook_text::{Lang, Text, m, t};

/// The word of a choice's label, by its English.
fn word(english: &str) -> Option<Text> {
    Some(match english {
        "Low" => t::F10_LEVEL_LOW,
        "Medium" => t::F10_LEVEL_MEDIUM,
        "High" => t::F10_LEVEL_HIGH,
        "Ultra" => t::F10_LEVEL_ULTRA,
        "Custom" => t::COMMON_CUSTOM,
        "Default" => t::COMMON_DEFAULT,
        "Off" => t::COMMON_OFF,
        "On" => t::COMMON_ON,
        "Reduced" => t::F10_VALUE_REDUCED,
        "Full" => t::F10_VALUE_FULL,
        "Half" => t::F10_VALUE_HALF,
        "Quarter" => t::F10_VALUE_QUARTER,
        "Eighth" => t::F10_VALUE_EIGHTH,
        "Normal" => t::F10_VALUE_NORMAL,
        "Double" => t::F10_VALUE_DOUBLE,
        _ => return None,
    })
}

/// The remark after a value, by its English.
fn note(english: &str) -> Option<Text> {
    Some(match english {
        "default" => t::F10_NOTE_DEFAULT,
        "beyond" => t::F10_NOTE_BEYOND,
        "none" => t::F10_NOTE_NONE,
        _ => return None,
    })
}

/// Whether every part of the English `label` is a number or has its word: what
/// [`shown`] needs to leave no English in another language.
pub fn known(label: &str) -> bool {
    let (value, remark) = label.split_once(" (").map_or((label, None), |(value, rest)| (value, rest.strip_suffix(')')));
    let number = value.chars().all(|c| c.is_ascii_digit() || "+-./".contains(c));
    (number || word(value).is_some()) && remark.is_none_or(|remark| note(remark).is_some())
}

/// The English label of a choice (`High`, `1 (default)`) in the language in
/// use. A number stays as it is.
pub fn shown(label: &'static str) -> &'static str {
    if enginehook_text::language() == Lang::En {
        return label;
    }
    let Some((value, remark)) = label.split_once(" (").and_then(|(value, rest)| Some((value, rest.strip_suffix(')')?))) else {
        return word(label).map_or(label, Text::get);
    };
    let value = word(value).map_or(value, Text::get);
    let remark = note(remark).map_or(remark, Text::get);
    enginehook_text::kept(m::f10_value_with_note(value, remark))
}

/// Off or on.
pub fn switch(on: bool) -> &'static str {
    if on { t::COMMON_ON.get() } else { t::COMMON_OFF.get() }
}
