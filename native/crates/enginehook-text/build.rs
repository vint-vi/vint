//! Reads the language files when the crate is built: a fault in one stops the
//! build with the file and the line, and the English file becomes the names
//! the code uses (`t::F10_CLOSE`, `m::f10_now(value)`), so that a text that
//! does not exist, or a value it does not take, does not compile.

// Only a part of each shared module is used here.
#![allow(dead_code)]

#[path = "src/check.rs"]
mod check;
#[path = "src/ftl.rs"]
mod ftl;
#[path = "src/lang.rs"]
mod lang;

use std::fmt::Write as _;
use std::path::Path;

fn main() {
    let dir = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo")).join("lang");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut faults = Vec::new();
    let mut read = |code: &str| {
        let text = std::fs::read_to_string(dir.join(format!("{code}.ftl"))).unwrap_or_else(|error| panic!("lang/{code}.ftl: {error}"));
        let (messages, problems) = ftl::parse(&text);
        faults.extend(problems.iter().map(|p| format!("lang/{code}.ftl: {p}")));
        messages
    };
    let english = read("en");
    let mut wrong: Vec<String> = check::english(&english).iter().map(|p| format!("lang/en.ftl: {p}")).collect();
    for lang in lang::Lang::ALL.into_iter().skip(1) {
        let report = check::translation(&english, &read(lang.code()), lang);
        wrong.extend(report.wrong.iter().map(|p| format!("lang/{}.ftl: {p}", lang.code())));
    }
    for entry in std::fs::read_dir(&dir).expect("the lang folder").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.strip_suffix(".ftl").is_none_or(|code| lang::Lang::from_code(code).is_none()) {
            wrong.push(format!("lang/{name}: not the file of a language of src/lang.rs"));
        }
    }
    faults.extend(wrong);
    if !faults.is_empty() {
        panic!("language files:\n{}", faults.join("\n"));
    }

    let mut out = String::new();
    let _ = writeln!(out, "/// The names of the texts, in the order of the English file.");
    let _ = writeln!(out, "pub static NAMES: [&str; {}] = [", english.len());
    for message in &english {
        let _ = writeln!(out, "    {:?},", message.name);
    }
    let _ = writeln!(out, "];\n");
    let (mut plain, mut made) = (String::new(), String::new());
    for (index, message) in english.iter().enumerate() {
        let values = message.values();
        let doc = match message.parts.as_slice() {
            [ftl::Part::Text(text)] => text.replace('\n', " "),
            _ => "A text that changes with its values.".to_owned(),
        };
        let ident = message.name.replace('-', "_");
        if values.is_empty() {
            let _ = writeln!(plain, "    /// `{doc}`\n    pub const {}: Text = Text({index});", ident.to_ascii_uppercase());
        } else {
            let takes: Vec<String> = values.iter().map(|v| format!("{}: impl Into<Arg<'a>>", v.replace('-', "_"))).collect();
            let gives: Vec<String> = values.iter().map(|v| format!("({v:?}, {}.into())", v.replace('-', "_"))).collect();
            let _ = writeln!(made, "    /// `{}`\n    pub fn {ident}<'a>({}) -> String {{\n        made(Text({index}), &[{}])\n    }}", message.name, takes.join(", "), gives.join(", "));
        }
    }
    let _ = writeln!(out, "/// The texts without values, by name.\npub mod t {{\n    use super::Text;\n{plain}}}\n");
    let _ = writeln!(out, "/// The texts with values, by name.\npub mod m {{\n    use super::{{Arg, Text, made}};\n{made}}}");
    let target = Path::new(&std::env::var("OUT_DIR").expect("set by cargo")).join("texts.rs");
    std::fs::write(target, out).expect("the generated names");
}
