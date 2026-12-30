//! The build scripts' source strip (`build_strip.rs`).

use super::build_strip::{FNV_START, add_source, amd_ags_form, strip};

fn hash(source: &str) -> [u64; 2] {
    let mut state = FNV_START;
    add_source(&mut state, "a.rs", source);
    state
}

#[test]
fn comments_and_layout_do_not_change_the_hash() {
    let plain = "fn f(a: u32) -> u32 { a / 2 }";
    let dressed = "//! Module.\n\n/// Doc.\r\nfn f(a: u32)  -> u32 {\n\t// half /* not nested\n    a / /* one /* two */ still */ 2\n}\n// end";
    assert_eq!(strip(dressed), plain);
    assert_eq!(hash(dressed), hash(plain));
    assert_ne!(hash("fn f(a: u32) -> u32 { a / 3 }"), hash(plain));
}

#[test]
fn a_comment_still_separates_two_words() {
    assert_eq!(strip("let/**/x=1;"), "let x=1;");
}

#[test]
fn literals_are_kept_verbatim() {
    for kept in [
        r#"f("a  // b /* c", 1)"#,
        r#"f("quote \"  // in", b"x \\", 2)"#,
        "f(r\"back\\\", 1)",
        "f(r#\"a \"  // b\"#, br##\"x \"#  /* y\"##, cr\"  \")",
        r#"f('"', '\'', '/', b'\\', ' ', 'é', '\u{1F600}')"#,
        "\"two\n   lines\"",
    ] {
        let source = format!("{kept} // tail\n");
        assert_eq!(strip(&source), kept);
    }
    assert_ne!(hash("\"a b\""), hash("\"a  b\""), "whitespace in a literal is code");
}

#[test]
fn lifetimes_labels_and_raw_names_open_no_literal() {
    assert_eq!(strip("fn f<'a, 'b>(x: &'a str) {} // it's"), "fn f<'a, 'b>(x: &'a str) {}");
    assert_eq!(strip("'outer: loop { break 'outer; } // \" x"), "'outer: loop { break 'outer; }");
    assert_eq!(strip("r#type  = 1; // \" x"), "r#type = 1;");
    assert_eq!(strip("m!(bar\"x  y\") // z"), "m!(bar\"x  y\")");
}

/// The `amd` flavour's identity: code only the standard flavour compiles
/// leaves it as it was, whatever its shape or the comments on it.
#[test]
fn standard_only_code_is_not_in_the_ags_identity() {
    let plain = "fn f(x: u32) -> u32 { let y = x; match y { 0 => a(), _ => b(y), } } mod z;";
    let marked = r#"fn f(x: u32) -> u32 {
        // Why.
        #[cfg(not(feature = "amd"))]
        let x = if x > 1 { g(x, 2); 3 } else { ";".len() };
        let y = x;
        match y {
            #[cfg(feature = "amd")]
            0 => a(),
            #[cfg(not(feature = "amd"))] // the arm
            1 => { h(1, 2) },
            _ => b(y),
        }
    }
    #[cfg(not(feature = "amd"))]
    #[cfg(test)]
    mod only;
    mod z;"#;
    assert_eq!(strip(&amd_ags_form(marked)), strip(plain));
    assert_ne!(strip(marked), strip(plain));
    // A mark in a literal or a comment is text; another condition stays.
    for kept in [
        r##"f(r#"#[cfg(not(feature = "amd"))] x;"#)"##,
        r#"#[cfg(not(feature = "other"))] f();"#,
        r#"#[cfg(all(test, feature = "amd"))] f();"#,
    ] {
        assert_eq!(amd_ags_form(kept), kept);
    }
    assert_eq!(strip(&amd_ags_form("a // #[cfg(not(feature = \"amd\"))]\n; b;")), "a ; b;");
}

/// A mark whose end is not certain stops the build: nothing after it may
/// leave the identity.
#[test]
fn a_standard_only_mark_of_another_shape_is_refused() {
    for code in ["fn f() { a(); } fn g() { b(); }", "fn f() { a(); }", "1 => { a() } _ => b(),", "x }", "x"] {
        let source = format!("#[cfg(not(feature = \"amd\"))] {code}");
        let refused = std::panic::catch_unwind(|| amd_ags_form(&source));
        assert!(refused.is_err(), "{code}");
    }
}

/// Every source the identities are made of: a second strip changes nothing, and
/// the scan ends outside any literal, so none swallowed the code after it.
#[test]
fn every_hashed_source_strips_to_a_fixed_point() {
    fn walk(dir: &std::path::Path, seen: &mut usize) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, seen);
            } else if path.extension().is_some_and(|x| x == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                let once = strip(&source);
                assert_eq!(strip(&once), once, "{}", path.display());
                // The scan ends the file outside any literal or comment.
                let commented = format!("// \" ' /*\n{source}\n/* \" ' */");
                assert_eq!(strip(&commented), once, "{}", path.display());
                *seen += 1;
            }
        }
    }
    for folder in ["enginehook-decompiler/src", "enginehook-d3d12/src/pipeline", "enginehook-shader-tuning/src"] {
        let mut seen = 0;
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(folder), &mut seen);
        assert!(seen > 10, "{folder}");
    }
}
