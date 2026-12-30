//! Every text of the English file is used by the code, so that no translator
//! works on a text nobody reads.

use std::path::Path;

fn sources(dir: &Path, out: &mut String) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "target" && name != "enginehook-text" && !name.starts_with('.') {
                sources(&path, out);
            }
        } else if name.ends_with(".rs") {
            out.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
        }
    }
}

#[test]
fn no_text_is_unused() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut code = String::new();
    sources(&root.join("crates"), &mut code);
    sources(&root.join("apps"), &mut code);
    let word = |at: usize, len: usize| code[at + len..].chars().next().is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_');
    let used = |ident: &str| code.match_indices(ident).any(|(at, found)| word(at, found.len()));
    let unused: Vec<&str> = enginehook_text::NAMES
        .iter()
        .copied()
        .filter(|name| {
            let ident = name.replace('-', "_");
            !used(&format!("t::{}", ident.to_ascii_uppercase())) && !used(&format!("m::{ident}"))
        })
        .collect();
    assert!(unused.is_empty(), "texts of lang/en.ftl that no code uses: {unused:?}");
}
