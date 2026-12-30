// VINT, 2026-12-30. Lock the reviewed site set even in offline package builds.
use std::{env, fs, path::PathBuf};

pub fn generate() {
    let root = PathBuf::from("../../crates/enginehook-adapter/sites");
    println!("cargo:rerun-if-changed={}", root.display());
    println!("cargo:rerun-if-changed=build_vise.rs");
    let mut files: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .collect();
    files.sort();
    let mut fingerprint = blake3::Hasher::new();
    let mut sites = Vec::new();
    for path in files {
        let name = path.file_name().unwrap().to_str().unwrap();
        let text = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        fingerprint
            .update(name.as_bytes())
            .update(&[0])
            .update(text.as_bytes())
            .update(&[0]);
        let table: toml::Table = toml::from_str(&text).unwrap();
        if let Some(rows) = table.get("site") {
            for row in rows.as_array().unwrap() {
                let rva = row["rva"].as_integer().unwrap() as usize;
                let len = row["bytes"].as_str().unwrap().len() / 2;
                sites.push((rva, len, name == "title-graphics-tab.toml"));
            }
        }
    }
    sites.sort_unstable();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("vise_sites.rs");
    fs::write(
        out,
        format!(
            "const SITE_HASH: &str = \"{}\";\nconst SITES: &[(usize,usize,bool)] = &{:?};\n",
            fingerprint.finalize(),
            sites
        ),
    )
    .unwrap();
}
