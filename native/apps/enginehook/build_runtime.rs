//! Makes the folder of `enginehook.exe` complete, for every kind of build: the
//! runtime DLLs it loads (from its own folder only), their licence texts, ours,
//! and the example settings file.

use std::path::{Path, PathBuf};

/// Our own files: in the checkout, beside the exe.
const OWN: &[(&str, &str)] = &[
    ("LICENSE", "licenses/EngineHook/LICENSE"),
    ("NOTICE", "licenses/EngineHook/NOTICE"),
    ("THIRD-PARTY-NOTICES.txt", "licenses/EngineHook/THIRD-PARTY-NOTICES.txt"),
    ("enginehook.example.toml", "enginehook.example.toml"),
];

pub fn place() {
    let exe_dir = exe_dir();
    // From the build script of `enginehook-d3d12`, which has the libraries.
    let libraries = std::env::var("DEP_ENGINEHOOK_VENDOR_BESIDE").expect("the list of enginehook-d3d12's build script");
    for entry in libraries.split(';') {
        let (source, beside) = entry.split_once('|').expect("a source and its place");
        copy(Path::new(source), &exe_dir.join(beside));
    }
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (source, beside) in OWN {
        copy(&checkout.join(source), &exe_dir.join(beside));
    }
    // Left by a build of the other flavour.
    if std::env::var_os("CARGO_FEATURE_AMD").is_none() {
        let _ = std::fs::remove_file(exe_dir.join("amd_ags_x64.dll"));
        let _ = std::fs::remove_dir_all(exe_dir.join("licenses/AGS"));
    }
}

/// Copies what is absent or different.
fn copy(source: &Path, target: &Path) {
    // The target too: a deleted copy comes back at the next build.
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed={}", target.display());
    let same = |a: &Path, b: &Path| std::fs::read(a).ok().is_some_and(|a| std::fs::read(b).is_ok_and(|b| a == b));
    if same(source, target) {
        return;
    }
    let copied = || -> std::io::Result<()> {
        std::fs::create_dir_all(target.parent().expect("a file in the exe's folder"))?;
        std::fs::copy(source, target)?;
        // A copy newer than this run would make cargo run it again.
        let date = std::fs::metadata(source)?.modified()?;
        std::fs::File::options().write(true).open(target)?.set_modified(date)
    };
    copied().unwrap_or_else(|e| panic!("{} -> {}: {e}", source.display(), target.display()));
}

/// The directory cargo puts the exe in: the parent of the `build` directory
/// that holds `OUT_DIR` (`<target>[/<triple>]/<profile>/build/..`).
pub fn exe_dir() -> PathBuf {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    out.ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .unwrap_or_else(|| panic!("no `build` directory above OUT_DIR {}", out.display()))
        .to_path_buf()
}
