//! Embeds the icon and, in release builds, the version that launchers check
//! before they accept an update.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "src/release_version.rs"]
mod release_version;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/release_version.rs");
    println!("cargo:rerun-if-env-changed=VINT_BUILD_VERSION");
    println!("cargo:rerun-if-env-changed=DXC");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        resources(std::env::var("VINT_BUILD_VERSION").ok().as_deref());
    }
}

/// The Windows SDK's rc.exe: beside the compiler that `DXC` names, else the
/// newest of the Windows Kits.
fn resource_compiler() -> PathBuf {
    if let Some(named) = std::env::var_os("DXC").filter(|d| !d.is_empty()) {
        return Path::new(&named).with_file_name("rc.exe");
    }
    let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    std::fs::read_dir(kits)
        .into_iter()
        .flatten()
        .flatten()
        .map(|version| version.path().join("x64").join("rc.exe"))
        .filter(|exe| exe.is_file())
        .max()
        .unwrap_or_else(|| "rc.exe".into())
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
    let mut text = String::from("1 ICON \"vint.ico\"\n");
    if let Some(version) = version {
        text.push_str(&version_resource(version));
    }
    std::fs::write(out.join("vint.rc"), text).expect("write VINT resources");
    let compiler = resource_compiler();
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
   VALUE "InternalName", "vint.windows-x64.2\0"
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
