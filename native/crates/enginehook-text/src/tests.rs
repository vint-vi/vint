use crate::ftl::{self, Part};
use crate::{Arg, Lang, NAMES, Text, built_in, check, check_file, made_in, book};

fn parts(source: &str) -> Vec<Part> {
    let (messages, problems) = ftl::parse(source);
    assert!(problems.is_empty(), "{problems:?}");
    messages.into_iter().next().expect("one text").parts
}

fn said(source: &str, lang: Lang, args: &[(&str, Arg<'_>)]) -> String {
    let mut out = String::new();
    crate::write(&parts(source), args, lang, &mut out);
    out
}

fn fault(source: &str) -> String {
    let (_, problems) = ftl::parse(source);
    problems.first().map(ToString::to_string).unwrap_or_default()
}

#[test]
fn a_file_is_names_texts_and_notes() {
    let (messages, problems) = ftl::parse("### file\n## part\n# about it\n# room: 9\na-b = Close me\n\n# lost\n\nc-d =\n    two\n    lines\n");
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(messages[0].notes, ["about it", "room: 9"]);
    assert_eq!((messages[0].room(), messages[0].line), (Some(9), 5));
    assert_eq!(messages[1].parts, [Part::Text("two\nlines".to_owned())]);
    assert!(messages[1].notes.is_empty(), "a blank line parts a note from the next text");
}

#[test]
fn values_and_quoted_text() {
    assert_eq!(said("a-b = Now: { $value }", Lang::En, &[("value", "High".into())]), "Now: High");
    assert_eq!(said("a-b = { \"{\" }x{ \"\\u00E9\\\"\" }", Lang::En, &[]), "{xé\"");
    let (messages, _) = ftl::parse("a-b = { $one } and {$two}, { $one }");
    assert_eq!(messages[0].values(), ["one", "two"]);
}

#[test]
fn a_count_takes_the_form_of_its_language() {
    let files = "a-b =\n    { $n ->\n        [0] none\n        [one] { $n } file\n        [few] { $n } pliki\n        [many] { $n } plików\n       *[other] { $n } files\n    }";
    let say = |lang, n: u64| said(files, lang, &[("n", n.into())]);
    assert_eq!([say(Lang::En, 0), say(Lang::En, 1), say(Lang::En, 2)], ["none", "1 file", "2 files"]);
    assert_eq!([say(Lang::Pl, 1), say(Lang::Pl, 3), say(Lang::Pl, 5), say(Lang::Pl, 12), say(Lang::Pl, 22)], ["1 file", "3 pliki", "5 plików", "12 plików", "22 pliki"]);
    assert_eq!([say(Lang::Ru, 21), say(Lang::Ru, 11), say(Lang::Ru, 104)], ["21 file", "11 plików", "104 pliki"]);
    assert_eq!(say(Lang::Ja, 1), "1 files");
    // French and Brazilian Portuguese say one of nothing.
    assert_eq!((Lang::Fr.form(0), Lang::PtBr.form(1), Lang::It.form(0), Lang::Es.form(2_000_000)), ("one", "one", "other", "many"));
    for lang in Lang::ALL {
        for n in [0, 1, 2, 5, 11, 21, 100, 1_000_000] {
            assert!(lang.forms().contains(&lang.form(n)), "{lang:?} {n}");
        }
        assert_eq!(lang.forms().last(), Some(&"other"));
    }
}

#[test]
fn a_choice_by_a_word() {
    let source = "a-b = { $pad ->\n    [ps] Cross\n   *[xbox] A\n}";
    assert_eq!(said(source, Lang::En, &[("pad", "ps".into())]), "Cross");
    assert_eq!(said(source, Lang::En, &[("pad", "other".into())]), "A");
}

#[test]
fn numbers_as_the_language_writes_them() {
    let whole = |lang: Lang, n| {
        let mut out = String::new();
        lang.whole(n, &mut out);
        out
    };
    assert_eq!([whole(Lang::En, 3840), whole(Lang::En, 12345), whole(Lang::It, 1234567), whole(Lang::De, -10000)], ["3840", "12,345", "1.234.567", "-10.000"]);
    assert_eq!(whole(Lang::Fr, 12345), "12\u{202F}345");
    assert_eq!(said("a-b = { $gb } GB", Lang::It, &[("gb", Arg::Decimal(7.25, 1))]), "7,3 GB");
    assert_eq!(said("a-b = { $gb } GB", Lang::En, &[("gb", Arg::Decimal(-0.04, 1))]), "0.0 GB");
    assert_eq!(said("a-b = { $gb }", Lang::Ja, &[("gb", Arg::Decimal(12.0, 0))]), "12");
}

#[test]
fn what_is_not_taken_is_refused_by_name() {
    assert!(fault("a-b = { -brand }").contains("only { $value }"));
    assert!(fault("-brand = X").contains("terms"));
    assert!(fault("a-b = x\n    .title = y").contains("attributes"));
    assert!(fault("a-b = { NUMBER($n) }").contains("only { $value }"));
    assert!(fault("a-b = { $n ->\n    [one] x\n}").contains("starred"));
    assert!(fault("a-b = x }").contains("'}' without"));
    assert!(fault("a-b = { $n").contains("'}' expected"));
    assert!(fault("a-b = x\na-b = y").contains("twice"));
    assert!(fault("a-b =").contains("empty"));
    assert!(fault("\tx = y").contains("tab"));
    assert!(fault("a-b x").contains("'=' expected"));
    // The fault of one text leaves the others standing.
    let (messages, problems) = ftl::parse("a-b = { bad }\nc-d = good");
    assert_eq!((messages.len(), problems.len(), problems[0].line), (1, 1, 1));
}

#[test]
fn a_translation_is_checked_against_the_english_text() {
    let (english, _) = ftl::parse("# room: 6\na-b = Close\nc-d = { $n } of { $all }\ne-f = { $n ->\n    [one] One\n   *[other] { $n } many\n}\ng-h = Kept");
    let wrong = |source: &str, lang| {
        let (messages, _) = ftl::parse(source);
        let report = check::translation(&english, &messages, lang);
        (report.wrong.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "), report.missing)
    };
    let (faults, missing) = wrong("a-b = Chiudi\nc-d = { $n } di { $all }\ne-f = { $n ->\n    [one] Uno\n   *[other] { $n } tanti\n}", Lang::It);
    assert_eq!((faults.as_str(), missing), ("", vec!["g-h".to_owned()]));
    assert!(wrong("a-b = Schließen", Lang::De).0.contains("9 columns wide, its place has room for 6"));
    assert!(wrong("a-b = 关闭窗口", Lang::ZhCn).0.contains("8 columns wide"), "a wide character counts two");
    assert!(wrong("c-d = { $n } di { $tutti }", Lang::It).0.contains("$tutti is not a value"));
    assert!(wrong("c-d = { $n } di tutti", Lang::It).0.contains("$all of the English text is not in the translation"));
    assert!(wrong("e-f = { $n ->\n    [few] x { $n }\n   *[other] y\n}", Lang::It).0.contains("[few] of $n is never chosen"));
    assert!(wrong("e-f = { $n ->\n    [few] x { $n }\n   *[other] y\n}", Lang::Pl).0.is_empty());
    assert!(wrong("x-y = Gone", Lang::It).0.contains("no English text has this name"));
    assert!(wrong("a-b = Chiudi ", Lang::It).0.is_empty(), "a file's line ends are not part of a text");
    assert!(wrong("a-b = { \" \" }Chi", Lang::It).0.contains("a space at an end"));
}

#[test]
fn the_english_file_names_every_text_and_keeps_to_its_room() {
    let (messages, problems) = ftl::parse(built_in(Lang::En));
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(check::english(&messages).iter().map(ToString::to_string).collect::<Vec<_>>(), Vec::<String>::new());
    assert_eq!(messages.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), NAMES);
    let (bad, _) = ftl::parse("Bad_Name = x\n# room: 2\na-b = long");
    assert_eq!(check::english(&bad).len(), 2);
}

/// How much of each language is written. A language file with a fault does not
/// build, so here only the count is looked at: run with `--nocapture` to read
/// it.
#[test]
fn every_language_builds_and_falls_back_to_english() {
    for lang in Lang::ALL.into_iter().skip(1) {
        let (problems, missing) = check_file(built_in(lang), lang);
        assert!(problems.is_empty(), "{}: {problems:?}", lang.code());
        println!("{:<6} {:>4} of {} texts, {} still English", lang.code(), NAMES.len() - missing.len(), NAMES.len(), missing.len());
        for at in 0..NAMES.len() {
            let text = Text(at as u16);
            let entry = &book(lang).texts[at];
            assert!(!entry.parts.is_empty(), "{} {}: a hole", lang.code(), text.name());
            if missing.iter().any(|name| name == text.name()) {
                assert_eq!(text.of(lang), text.english(), "a missing text shows the English one");
            }
        }
    }
}

#[test]
fn turkish_has_a_complete_menu_and_its_own_number_format() {
    let lang = Lang::from_code("TR").unwrap();
    assert_eq!((lang, lang.name()), (Lang::Tr, "Türkçe"));
    let (problems, missing) = check_file(built_in(lang), lang);
    assert!(problems.is_empty() && missing.is_empty(), "{problems:?} {missing:?}");
    crate::in_language(lang, || {
        assert_eq!(crate::t::F10_CLOSE.get(), "Kapat");
        assert_eq!(crate::m::f10_now_is("Açık"), "Şimdi: Açık");
    });
    let mut value = String::new();
    lang.decimals(12345.5, 1, &mut value);
    assert_eq!(value, "12.345,5");
}

#[test]
fn a_text_with_values_is_made_in_the_language_asked() {
    use crate::{m, t};
    assert_eq!(t::F10_CLOSE.english(), "Close");
    assert_eq!(t::F10_CLOSE.name(), "f10-close");
    assert_eq!(m::f10_now_is("High"), "Now: High");
    let english = made_in(book(Lang::En), Text(NAMES.iter().position(|n| *n == "f10-unsupported-count").unwrap() as u16), &[("count", 3.into())]);
    assert_eq!(english, "Not supported by the game (3)");
    assert_eq!(crate::kept("abc".to_owned()).as_ptr(), crate::kept("abc".to_owned()).as_ptr());
}

#[test]
fn the_language_changes_only_when_asked() {
    // The only test that changes the language in use.
    assert_eq!(crate::language(), Lang::En, "English until a language is chosen");
    let before = crate::revision();
    let here = crate::in_language(Lang::It, || (crate::language(), std::thread::spawn(crate::language).join().unwrap()));
    assert_eq!(here, (Lang::It, Lang::En), "a language of one thread is not the others'");
    assert_eq!((crate::language(), crate::revision()), (Lang::En, before));
    crate::set_language(Lang::It);
    assert_eq!((crate::language(), crate::revision()), (Lang::It, before + 1));
    crate::set_language(Lang::It);
    assert_eq!(crate::revision(), before + 1, "the same language again changes nothing");
    crate::set_language(Lang::En);
    assert_eq!((crate::language(), crate::revision()), (Lang::En, before + 2));
}
