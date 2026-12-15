// Exercise the build-time parser without shipping it in the runtime library.
include!("../build.rs");

#[test]
fn catalog_strings_keep_literal_utf8_escapes_and_surrogate_pairs() {
    let json = concat!(
        "\u{feff}",
        r#"{"name":"Français 设置","tag":"fr","aliases":["fr-CA"],"#,
        r#""messages":{"a.b":"\u00e9\ud83d\ude80 \"\\\/\b\f\n\r\t"}}"#
    );
    let locale = Parser::new(json).parse_locale().unwrap();
    assert_eq!(locale.name, "Français 设置");
    assert_eq!(locale.aliases, ["fr-CA"]);
    assert_eq!(locale.messages["a.b"], "é🚀 \"\\/\u{8}\u{c}\n\r\t");
}

#[test]
fn duplicate_fields_and_message_keys_do_not_silently_replace_translations() {
    for duplicate in [
        r#""name":"two""#,
        r#""tag":"fr""#,
        r#""aliases":[]"#,
        r#""messages":{}"#,
    ] {
        let json =
            format!(r#"{{"tag":"en","name":"one","aliases":[],"messages":{{}},{duplicate}}}"#);
        assert!(Parser::new(&json).parse_locale().is_err(), "{duplicate}");
    }
    let duplicate = r#"{"tag":"en","name":"one","messages":{"a.b":"1","a.b":"2"}}"#;
    assert!(Parser::new(duplicate).parse_locale().is_err());
}

#[test]
fn malformed_strings_and_trailing_commas_are_rejected() {
    for invalid in [
        r#""\ud800""#,
        r#""\ud800\u0041""#,
        r#""\udc00""#,
        r#""\u000g""#,
        r#""\q""#,
        "\"\n\"",
        "\"unterminated",
    ] {
        assert!(Parser::new(invalid).parse_string().is_err(), "{invalid}");
    }
    for tail in [
        r#""messages":{},}"#,
        r#""messages":{"a.b":"1",}}"#,
        r#""messages":{},"aliases":["x",]}"#,
        r#""messages":{}}!"#,
    ] {
        let json = format!(r#"{{"tag":"en","name":"one",{tail}"#);
        assert!(Parser::new(&json).parse_locale().is_err(), "{json}");
    }
}
