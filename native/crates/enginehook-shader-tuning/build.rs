//! Digests the code of each row (`ROW_<file>`), and of what runs them
//! (`ROW_rows`): the host keeps a program's stage under those of its rows
//! (`rows::code`). Comments and layout are no code. What runs them includes the
//! crate's manifest and the features it is built with.
//!
//! What a row is made of has to be in its own file for that, so one that names
//! another file of this crate fails the build, and so does code in a list.

#[path = "../enginehook-cache/build_strip.rs"]
#[allow(dead_code, reason = "shared; the marks of the flavours are the host's")]
mod strip;

use std::path::Path;

/// The files with the lists.
const LISTS: [&str; 2] = ["src/lib.rs", "src/corrections/mod.rs"];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../enginehook-cache/build_strip.rs");
    println!("cargo:rerun-if-changed=src");
    for list in LISTS {
        assert!(!words(&read(Path::new(list))).any(|word| word == "fn"), "row-list-code: {list} holds the lists of rows and no function");
    }
    for folder in ["src", "src/corrections"] {
        for entry in std::fs::read_dir(folder).expect("the folder of the rows").flatten() {
            let path = entry.path();
            let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
            if path.is_dir() || stem.ends_with("tests") || matches!(stem.as_str(), "lib" | "mod" | "containers") {
                continue;
            }
            let text = read(&path);
            // Who may see a function is no use of another file.
            let used = text.replace("pub(super)", "").replace("pub(crate)", "");
            let alone = stem == "rows" || !words(&used).any(|word| matches!(word, "crate" | "super" | "include"));
            assert!(alone, "row-file-shares: {} uses another file of this crate, so its digest would not say what it is", path.display());
            let mut state = strip::FNV_START;
            strip::add_source(&mut state, &stem, &text);
            if stem == "rows" {
                strip::add_source(&mut state, "manifest", &manifest());
                strip::add_source(&mut state, "features", &features());
            }
            println!("cargo:rustc-env=ROW_{stem}={:016x}{:016x}", state[0], state[1]);
        }
    }
}

fn manifest() -> String {
    println!("cargo:rerun-if-changed=Cargo.toml");
    std::fs::read_to_string("Cargo.toml").unwrap_or_else(|e| panic!("row-digest: Cargo.toml: {e}")).replace("\r\n", "\n")
}

fn features() -> String {
    let mut on: Vec<_> = std::env::vars().map(|(name, _)| name).filter(|name| name.starts_with("CARGO_FEATURE_")).collect();
    on.sort();
    on.join(" ")
}

fn read(path: &Path) -> String {
    strip::strip(&std::fs::read_to_string(path).unwrap_or_else(|e| panic!("row-digest: {}: {e}", path.display())))
}

/// The words of `text`; those in its string literals too, which is stricter.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
}
