//! Exports the two data symbols the D3D12 loader reads to pick the Agility
//! SDK's runtime (`src/agility.rs`), embeds the icon and version, and
//! compiles the replacement shaders.
//!
//! The replacement shaders (`shaders/replace/`, its `README.md`) are loaded
//! by the layer from `target/shader-replace/`, compiled. They are compiled
//! here so that no build of the program leaves them out or behind their
//! sources: each `<16 hex>.<stage>.hlsl` into `<16 hex>.<stage>.dxil` when
//! that is missing or older than the source or than any include (`*.hlsli`,
//! `*.h` under `shaders/`); and a `.views` or `.interface` file beside a
//! source is copied beside the output. A file that fails, or is misnamed,
//! fails the build.
//!
//! The compiler is dxc: the one `DXC` names, else on a Windows host the
//! newest of the Windows Kits, else `dxc` on the path. Flags: `-O3` (dxc's
//! default, stated); validation on, which also writes the container's hash
//! (native D3D12 refuses a container without one outside developer mode);
//! `-Qstrip_reflect` drops the reflection part, which no runtime reads.
//!
//! The script runs again when anything under `shaders/` changes, and when
//! the output folder does: a compiled file taken out of it (to see a fault
//! go with a replacement) is put back by the next build. A build that
//! wrote into that folder is therefore followed by one more run of the
//! script, which writes nothing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

#[path = "src/release_version.rs"]
mod release_version;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Report what actually reached rustc, including builds outside the launcher.
    let flags = std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    let profile = if flags.split('\x1f').any(|f| f.starts_with("-Cprofile-use=")) {
        "PGO"
    } else if flags
        .split('\x1f')
        .any(|f| f.starts_with("-Cprofile-generate"))
    {
        "PGO training"
    } else {
        "standard"
    };
    println!("cargo:rustc-env=VINT_CPU_BUILD={profile}");
    println!("cargo:rerun-if-changed=src/release_version.rs");
    println!("cargo:rerun-if-env-changed=VINT_BUILD_VERSION");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKVersion,DATA");
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKPath,DATA");
        // Exports from an executable need no import library: none is
        // written (link.exe's "Creating library" line, a build warning
        // where the tools' messages are not in English).
        println!("cargo:rustc-link-arg-bins=/NOIMPLIB");
        println!("cargo:rustc-link-arg-bins=/NOEXP");
        resources(std::env::var("VINT_BUILD_VERSION").ok().as_deref());
    }
    replacements();
}

/// Embeds the icon in every build and the version in release builds. Only a
/// release build fails without the Windows SDK's resource compiler.
fn resources(version: Option<&str>) {
    let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/vint.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    // Copied beside the script, so that no checkout path reaches rc.exe.
    let bytes = std::fs::read(&icon).unwrap_or_else(|e| panic!("{}: {e}", icon.display()));
    std::fs::write(out.join("vint.ico"), bytes).expect("write VINT icon");
    // The windows load the icon by this number (`WINDOW_ICON` in vint-gpu).
    let mut text = String::from("1 ICON \"vint.ico\"\n");
    if let Some(version) = version {
        text.push_str(&version_resource(version));
    }
    std::fs::write(out.join("vint.rc"), text).expect("write VINT resources");
    let compiler = dxc().with_file_name("rc.exe");
    let run = Command::new(&compiler)
        .args(["/nologo", "/fo", "vint.res", "vint.rc"])
        .current_dir(&out)
        .status();
    match run {
        Ok(status) if status.success() => {
            println!(
                "cargo:rustc-link-arg-bin=vint={}",
                out.join("vint.res").display()
            );
        }
        Err(e) if version.is_none() && e.kind() == std::io::ErrorKind::NotFound => {
            println!(
                "cargo:warning=no icon in vint.exe: {} is missing",
                compiler.display()
            );
        }
        Ok(status) => panic!("{}: {status}", compiler.display()),
        Err(e) => panic!("{}: {e}", compiler.display()),
    }
}

/// A portable install can learn the exact runner version without executing
/// a download or modifying the version of the surrounding package.
fn version_resource(version: &str) -> String {
    let [year, month, day, revision] = release_version::parse(version).expect(
        "VINT_BUILD_VERSION must be a real YYYY.MM.DD.N date in 1980..=2107 with an unpadded revision in 1..=65535",
    );
    let numeric = format!("{year},{month},{day},{revision}");
    format!(
        r#"1 VERSIONINFO
 FILEVERSION {numeric}
 PRODUCTVERSION {numeric}
 FILEOS 0x40004L
 FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904B0"
  BEGIN
   VALUE "FileDescription", "VINT Runner\0"
   VALUE "FileVersion", "{version}\0"
   VALUE "InternalName", "vint.windows-x64.1\0"
   VALUE "OriginalFilename", "vint.exe\0"
   VALUE "ProductName", "VINT\0"
   VALUE "ProductVersion", "{version}\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x0409, 1200
 END
END
"#
    )
}

/// A replacement's stage names and dxc's target profiles.
const STAGES: [(&str, &str); 4] = [
    ("compute", "cs_6_6"),
    ("pixel", "ps_6_6"),
    ("vertex", "vs_6_6"),
    ("mesh", "ms_6_6"),
];

/// The target profile of a file named `<16 hex>.<stage>` (without its
/// extension); `None` for any other name.
fn profile(name: &str) -> Option<&'static str> {
    let (hash, stage) = name.split_once('.')?;
    if hash.len() != 16
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    STAGES.iter().find(|(s, _)| *s == stage).map(|(_, p)| *p)
}

fn modified(path: &Path) -> Option<SystemTime> {
    match std::fs::metadata(path).and_then(|m| m.modified()) {
        Ok(time) => Some(time),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

fn entries(dir: &Path) -> impl Iterator<Item = PathBuf> {
    std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| {
            entry
                .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
                .path()
        })
}

/// The newest include under `dir`, by modification time.
fn newest_include(dir: &Path, newest: &mut Option<SystemTime>) {
    for path in entries(dir) {
        if path.is_dir() {
            newest_include(&path, newest);
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("hlsli" | "h")
        ) {
            *newest = (*newest).max(modified(&path));
        }
    }
}

#[path = "../../crates/vint-gpu/dxc.rs"]
mod dxc;
use dxc::dxc;

/// One file compiled; written beside the output and renamed, so a reader
/// never sees half a file, and on failure the old output stays.
fn compile(dxc: &Path, from: &Path, to: &Path, profile: &str) -> Result<(), String> {
    let part = to.with_extension("dxil.part");
    let run = Command::new(dxc)
        .args([
            "-nologo",
            "-T",
            profile,
            "-E",
            "main",
            "-HV",
            "2021",
            "-O3",
            "-Qstrip_reflect",
        ])
        .arg(from)
        .arg("-Fo")
        .arg(&part)
        .output()
        .map_err(|e| {
            format!(
                "dxc ({}) did not start: {e}; name the compiler in DXC",
                dxc.display()
            )
        })?;
    if !run.status.success() {
        return Err(format!(
            "{}:\n{}",
            from.display(),
            String::from_utf8_lossy(&run.stderr)
        ));
    }
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
}

fn replacements() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let shaders = repo.join("shaders");
    let sources = shaders.join("replace");
    let out = repo.join("target").join("shader-replace");
    println!("cargo:rerun-if-changed=../../crates/vint-gpu/dxc.rs");
    println!("cargo:rerun-if-changed={}", shaders.display());
    println!("cargo:rerun-if-env-changed=DXC");
    let mut include = None;
    newest_include(&shaders, &mut include);
    let compiler = dxc();
    replacements_in(&sources, &out, include, &compiler);
    // The launcher's VINT_VIGNETTE=on variant substitutes the title's final vignette pass.
    replacements_in(
        &sources.join("vignette"),
        &out.join("vignette"),
        include,
        &compiler,
    );
}

fn replacements_in(sources: &Path, out: &Path, include: Option<SystemTime>, compiler: &Path) {
    println!("cargo:rerun-if-changed={}", out.display());
    let mut files: Vec<_> = entries(sources).collect();
    files.sort();
    std::fs::create_dir_all(out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    let mut failed: Vec<String> = Vec::new();
    for path in &files {
        let (Some(name), Some(kind)) = (
            path.file_stem().and_then(|s| s.to_str()),
            path.extension().and_then(|e| e.to_str()),
        ) else {
            continue;
        };
        if !matches!(kind, "hlsl" | "views" | "interface") {
            continue;
        }
        let Some(profile) = profile(name) else {
            failed.push(format!(
                "{}: not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}",
                path.display()
            ));
            continue;
        };
        let from =
            modified(path).unwrap_or_else(|| panic!("missing shader source {}", path.display()));
        if kind != "hlsl" {
            let to = out.join(format!("{name}.{kind}"));
            if modified(&to) < Some(from)
                && let Err(e) = std::fs::copy(path, &to)
            {
                failed.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        let to = out.join(format!("{name}.dxil"));
        if modified(&to).is_some_and(|made| made >= from && Some(made) >= include) {
            continue;
        }
        if let Err(e) = compile(compiler, path, &to, profile) {
            failed.push(e);
        }
    }
    assert!(
        failed.is_empty(),
        "replacement shaders:\n{}",
        failed.join("\n")
    );
}
