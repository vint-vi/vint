//! Where the files that live outside the repository are, for the tests that
//! need the real ones: the vendored libraries (`vendor/`, listed in
//! `enginehook-d3d12/build_vendor.rs`) and the title's folder. Shared by the
//! build scripts (`#[path]`), which hand the answer to the tests as a
//! compile-time variable; product code never reads it (the product loads its
//! DLLs from its own directory, where the app's build script puts them).
//!
//! The workspace is the directory that holds the repository. It is looked
//! for, in order:
//!
//! 1. `ENGINEHOOK_WORKSPACE` (an absolute directory), when set;
//! 2. above the crate (`CARGO_MANIFEST_DIR`'s ancestors): the usual checkout;
//! 3. above the build output (`OUT_DIR`'s ancestors): a copy of the sources
//!    built elsewhere with the target directory left in the checkout.
//!
//! Each file set is probed on its own, so a partial copy of `vendor` beside a
//! scratch checkout does not hide the complete one.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// The variable that names the workspace explicitly.
pub const WORKSPACE_VAR: &str = "ENGINEHOOK_WORKSPACE";
const DXC: &str = "dxc/pkg/build/native/bin/x64/dxc.exe";

/// The directory `relative` of the first workspace candidate that holds every
/// file of `probe` in it.
pub fn find(relative: &str, probe: &[&str]) -> Option<PathBuf> {
    println!("cargo:rerun-if-env-changed={WORKSPACE_VAR}");
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(named) = std::env::var_os(WORKSPACE_VAR) {
        roots.push(PathBuf::from(named));
    }
    for var in ["CARGO_MANIFEST_DIR", "OUT_DIR"] {
        if let Some(start) = std::env::var_os(var) {
            roots.extend(Path::new(&start).ancestors().skip(1).map(Path::to_path_buf));
        }
    }
    roots.into_iter().map(|root| root.join(relative)).find(|dir| probe.iter().all(|file| dir.join(file).is_file()))
}

/// The folder of the vendored libraries: `vendor` of the checkout, or of a
/// folder above it that already holds them (checkouts side by side).
pub fn vendor() -> PathBuf {
    find("vendor", &[DXC]).unwrap_or_else(|| checkout().join("vendor"))
}

/// The same compiler for the embedded shaders and the standalone decompiler tests.
pub fn dxc() -> PathBuf {
    vendor().join(DXC)
}

fn checkout() -> PathBuf {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    manifest.ancestors().nth(2).expect("a crate is two folders deep").to_path_buf()
}

/// Hands the tests the directory `relative` as the compile-time variable
/// `var`. Not on this machine: the path in the checkout, so a test that needs
/// the files fails naming it. The libraries come with the first build of
/// `enginehook-d3d12` (`build_vendor.rs`).
pub fn export(var: &str, relative: &str, probe: &[&str]) {
    let found = find(relative, probe);
    for file in found.iter().flat_map(|dir| probe.iter().map(move |file| dir.join(file))) {
        println!("cargo:rerun-if-changed={}", file.display());
    }
    println!("cargo:rustc-env={var}={}", found.unwrap_or_else(|| checkout().join(relative)).display());
}

/// The PC DirectStorage runtime: `DSTORAGE_TEST_DIR`.
pub fn directstorage() {
    export("DSTORAGE_TEST_DIR", "vendor/directstorage/pkg/native/bin/x64", &["dstorage.dll", "dstoragecore.dll"]);
}

/// The AMD GPU Services runtime of the tests that make an AGS device:
/// `AGS_TEST_DIR`.
pub fn ags() {
    export("AGS_TEST_DIR", "vendor/ags-sdk-6.3.1", &["amd_ags_x64.dll"]);
}
