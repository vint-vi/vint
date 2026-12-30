//! The menu's language: the setting, and the words of values and lines that
//! are built from parts.

use crate::file::{self, FileError};
use crate::knobs::{self, KNOBS};
use crate::layout;
use crate::model::{Applies, Field, Settings, Upscaler};

#[test]
fn the_menu_language_is_english_until_chosen_and_survives_the_file() {
    use enginehook_text::Lang;
    assert_eq!(Settings::default().interface_language, Lang::En, "never taken from Windows");
    assert!(file::parse("fps_cap = 60").unwrap().interface_language == Lang::En, "an older file stays English");
    for lang in Lang::ALL {
        let settings = Settings { interface_language: lang, ..Settings::default() };
        assert_eq!(file::parse(&file::render(&settings)).unwrap().interface_language, lang);
        assert_eq!(layout::value_text(&settings, Field::InterfaceLanguage), lang.name(), "a language's own name in every language");
    }
    assert!(matches!(file::parse("interface_language = klingon"), Err(FileError::BadValue { .. })));
    assert_eq!(Settings::default().choices(Field::InterfaceLanguage).len(), Lang::ALL.len());
    assert_eq!(Field::InterfaceLanguage.applies(), Applies::Now);
}

#[test]
fn every_value_of_the_games_settings_has_its_words_in_another_language() {
    use enginehook_text::{Lang, in_language};
    for knob in KNOBS {
        for index in 0..knob.kind.count() as u8 {
            let label = knob.kind.label(index).unwrap();
            assert!(crate::words::known(label), "{}: no word for {label} in crate::words", knob.key);
        }
    }
    let shown = |label| in_language(Lang::It, || crate::words::shown(label));
    assert_eq!([shown("High"), shown("1 (default)"), shown("Quarter (default)"), shown("0.75")], ["Alto", "1 (predefinito)", "Un quarto (predefinito)", "0.75"]);
    assert_eq!(crate::words::shown("1 (default)"), "1 (default)", "English is the label itself");
    // The file keeps the English values whatever the language.
    let ultra = Settings { interface_language: Lang::It, title: { let mut title = [None; knobs::KNOB_COUNT]; title[0] = Some(3); title }, ..Settings::default() };
    in_language(Lang::It, || {
        assert!(file::render(&ultra).contains("ambient_lighting = ultra"));
        assert_eq!(layout::value_text(&ultra, Field::Title(0)), "Ultra");
        assert_eq!(layout::label_text(Field::Title(0)), "Illuminazione ambientale");
        assert_eq!(KNOBS[0].label.english(), "Ambient lighting");
    });
}

#[test]
fn the_scaling_line_is_the_logs_line_in_english_and_translated_for_the_menu() {
    use enginehook_text::{Lang, in_language};
    for upscaler in [Upscaler::Native, Upscaler::Rockstar] {
        let settings = Settings { upscaler, ..Settings::default() };
        assert_eq!(in_language(Lang::En, || settings.scaling_shown()), settings.scaling_summary());
        let italian = in_language(Lang::It, || settings.scaling_shown());
        assert!(italian.starts_with("Rendering ") && italian.contains(" -> Uscita "), "{italian}");
        assert!(settings.scaling_summary().starts_with("Render "), "the log's line stays English");
    }
}
