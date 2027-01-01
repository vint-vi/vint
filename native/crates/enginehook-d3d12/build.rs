//! Compiles the native shader replacements into the
//! table the pipeline create embeds (`OUT_DIR/shader_replacements.bin`,
//! decoded at boot by `src/pipeline/stage/replace.rs`).
//!
//! No source: the table is empty. A bad name, a duplicate key or a compile
//! error fails the build by name; a source is never left out of the table.
//!
//! Before that it gets the libraries of `build_vendor.rs`, the compiler
//! `dxc.exe` among them, when `vendor/` does not have them.

#[path = "build_replacements.rs"]
mod table;

/// The Microsoft and AMD libraries, and their download.
#[path = "build_vendor.rs"]
mod vendor;

/// Where the tests find the files kept outside the repository.
#[path = "../enginehook-cache/build_workspace.rs"]
mod workspace;

/// The source text without comments and layout, and its hash.
#[path = "../enginehook-cache/build_strip.rs"]
mod strip;

use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let dir = manifest.join("replacements");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_replacements.rs");
    // One that is not there would run this at every build.
    if dir.exists() {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    println!("cargo:rerun-if-changed=../enginehook-cache/build_workspace.rs");
    println!("cargo:rerun-if-changed=build_vendor.rs");
    // VINT, 2026-12-30. Recheck library availability when the network policy changes.
    println!("cargo:rerun-if-env-changed=CARGO_NET_OFFLINE");
    if let Err(error) = libraries() {
        println!("cargo::error={}", error.replace(['\r', '\n'], " "));
        return;
    }
    source_hashes(&manifest);
    workspace::directstorage();
    // These two fail their tests by name when absent (never ignored).
    workspace::export("AGILITY_TEST_DIR", "vendor/agility-sdk/pkg/build/native/bin/x64", &["D3D12Core.dll"]);
    // The AGS runtime the tests' AMD devices are made with (the product
    // loads it from its own directory, where the app's build script copies it).
    if std::env::var_os("CARGO_FEATURE_AMD").is_some() {
        workspace::ags();
    }
    workspace::export("TITLE_TEST_DIR", "game/title", &["game_scarlett_master.exe", "XboxBvhBuilder.dll"]);
    // The capture build edits finished DXIL as text (`src/measure/capture/dxc.rs`).
    if std::env::var_os("CARGO_FEATURE_SHADER_CAPTURE").is_some() {
        workspace::export("DXC_DIR", "vendor/dxc/pkg/build/native/bin/x64", &["dxcompiler.dll"]);
    }
    let dxc = workspace::dxc();
    println!("cargo:rustc-env=DXC_TEST_EXE={}", dxc.display());
    let bytes = build(&dxc, &dir, &out_dir).unwrap_or_else(|error| panic!("{error}"));
    std::fs::write(out_dir.join("shader_replacements.bin"), bytes).expect("write the replacement table");
    own_shaders(&dxc, &manifest, &out_dir).unwrap_or_else(|error| panic!("{error}"));
}

/// Has every library this build needs in `vendor/`, and tells the app's build
/// script (`DEP_ENGINEHOOK_VENDOR_BESIDE`, through `links` in Cargo.toml) which
/// files go beside the exe: `<source>|<path beside the exe>`, joined by `;`.
fn libraries() -> Result<(), String> {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return Err("EngineHook is a Windows program: it is built for x86_64-pc-windows-msvc only. \
                    On Linux: cargo xwin build --release --target x86_64-pc-windows-msvc (docs/building.md)"
            .into());
    }
    let folder = workspace::vendor();
    let mut beside = Vec::new();
    for library in vendor::LIBRARIES {
        let wanted = |feature: &str| std::env::var_os(format!("CARGO_FEATURE_{}", feature.to_uppercase().replace('-', "_"))).is_some();
        if !library.feature.is_none_or(wanted) {
            continue;
        }
        vendor::provide(library, &folder)?;
        for file in library.files {
            let source = folder.join(library.folder).join(file.path);
            println!("cargo:rerun-if-changed={}", source.display());
            if file.beside == Some("amd_fidelityfx_loader_dx12.dll") {
                // Tests use the same verified SDK even when it lives outside this checkout.
                let dir = source.parent().expect("the loader has a parent directory");
                println!("cargo:rustc-env=FIDELITYFX_TEST_DIR={}", dir.display());
            }
            beside.extend(file.beside.map(|path| format!("{}|{path}", source.display())));
        }
    }
    println!("cargo::metadata=BESIDE={}", beside.join(";"));
    Ok(())
}

/// The code identities the caches are kept under (`src/pipeline/prepare/disk.rs`,
/// `src/pipeline/prepare/precreate/derive.rs`): one environment variable per group of
/// sources, the hash of their stripped text. Hashed here, not embedded with
/// `include_bytes!`: a comment edit then clears nothing, and no source text
/// is in the product binary.
fn source_hashes(manifest: &Path) {
    println!("cargo:rerun-if-changed=../enginehook-cache/build_strip.rs");
    let groups: [(&str, &[&str]); 3] = [
        ("ENGINEHOOK_STAGES_SOURCE_HASH", &["stage/stage_store.rs"]),
        (
            "ENGINEHOOK_ROOT_SOURCE_HASH",
            &["make/derived_root.rs", "make/root_layout.rs", "make/table_cbv_param.rs", "variant/mask_param.rs", "variant/mesh_limit_param.rs"],
        ),
        (
            "ENGINEHOOK_DERIVE_SOURCE_HASH",
            &["prepare/precreate/derive.rs", "prepare/precompile/derive.rs", "variant/masked.rs", "variant/limited.rs"],
        ),
    ];
    for (variable, files) in groups {
        let mut state = strip::FNV_START;
        for file in files {
            let path = manifest.join("src/pipeline").join(file);
            println!("cargo:rerun-if-changed={}", path.display());
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("source-hash: {}: {e}", path.display()));
            // The `amd` flavour hashes the code it compiles; the other's
            // identities differ through the translator's (its build script).
            let text = if std::env::var_os("CARGO_FEATURE_AMD").is_some() { strip::amd_ags_form(&text) } else { text };
            strip::add_source(&mut state, file, &text);
        }
        println!("cargo:rustc-env={variable}={:016x}{:016x}", state[0], state[1]);
    }
    // The translator. What `enginehook-shader-tuning` does to single programs is
    // that crate's own to digest (`src/pipeline/stage/own_rows.rs`).
    let crates = manifest.parent().expect("the folder of the crates");
    let translator = crates.join("enginehook-decompiler");
    let mut files = vec![manifest.join("src/pipeline/stage/translator.rs"), translator.join("Cargo.toml")];
    library_sources(&translator.join("src"), &mut files);
    println!("cargo:rerun-if-changed={}", translator.join("src").display());
    files.sort();
    let mut state = strip::FNV_START;
    for path in files {
        println!("cargo:rerun-if-changed={}", path.display());
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("source-hash: {}: {e}", path.display()));
        // Never the whole path: the same sources are the same translator in every checkout.
        let name = path.strip_prefix(crates).expect("a source of the crates").to_string_lossy().replace('\\', "/");
        strip::add_source(&mut state, &name, &text);
    }
    println!("cargo:rustc-env=ENGINEHOOK_TRANSLATOR_SOURCE_HASH={:016x}{:016x}", state[0], state[1]);
}

/// The Rust files under `dir` that the library is made of: not its tests, not
/// its tool.
fn library_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("source-hash: {}: {e}", dir.display())).flatten() {
        let path = entry.path();
        let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or_default();
        if stem == "tests" || stem.ends_with("_tests") || stem == "bin" {
            continue;
        }
        if path.is_dir() {
            library_sources(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

/// The backend's own shaders (`shaders/*.hlsl`), those of the example
/// `view_starts` and that of the structure tests. A root signature the source
/// names stays in the container (`CreateRootSignature` reads it). The program
/// compiles no HLSL while it runs: Wine's compiler is not Microsoft's.
fn own_shaders(dxc: &Path, manifest: &Path, out_dir: &Path) -> Result<(), String> {
    // VINT, 2026-12-30. Build all reflection variants with the bundled DXC.
    let source = manifest.join("src/ray_regeneration/opaque.hlsl");
    println!("cargo:rerun-if-changed={}", source.display());
    for (variant, defines) in [
        ("opaque", ""),
        ("glass", "-DGLASS"),
        ("water", "-DWATER"),
        ("beer", "-DBEER_RAW"),
        ("beer_full", "-DBEER_RAW -DBEER_FULL"),
        ("beer_rough", "-DBEER_RAW -DBEER_ROUGH"),
        ("beer_full_rough", "-DBEER_RAW -DBEER_FULL -DBEER_ROUGH"),
    ] {
        for pass in ["guide", "resolve"] {
            let mut compiler = table::dxc_command(dxc);
            compiler.args(["-T", "cs_6_0", "-E", "main", "-HV", "2018", "-O3", "-Qstrip_debug", "-Qstrip_reflect"]);
            compiler.args(defines.split_ascii_whitespace());
            if pass == "resolve" {
                compiler.arg("-DRESOLVE");
                if variant.starts_with("beer") {
                    compiler.arg("-DBEER_DETAIL");
                }
            }
            let out = out_dir.join(format!("ray_{variant}_{pass}.dxil"));
            let run = compiler.arg("-Fo").arg(&out).arg(&source).output().map_err(|e| table::cannot_run(dxc, &e))?;
            if !run.status.success() {
                return Err(format!("reflection-shader-compile: {variant} {pass}: {}{}",
                    String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr)));
            }
        }
    }
    // VINT, 2026-12-30. Shared PQ and Neutral transforms.
    for include in ["pq.hlsl", "mapping.hlsl"] {
        println!("cargo:rerun-if-changed={}", manifest.join("../../../shaders/hdr").join(include).display());
    }
    println!("cargo:rerun-if-changed={}", manifest.join("shaders/hdr10.hlsli").display());
    for source in ["shaders/hdr_scene.hlsli", "../../../shaders/renodx", "../../../shaders/replace/9cf35ba02ea589f6.compute.hlsl",
                   "../../../shaders/replace/56a4ccd7485ca6c1.compute.hlsl"] {
        println!("cargo:rerun-if-changed={}", manifest.join(source).display());
    }
    for (source, model, entry, name) in [
        // VINT, 2026-12-30. The two scene LUTs and the matching native output stages.
        ("shaders/hdr_lut.hlsl", "cs_6_6", "main", "hdr_lut"),
        ("shaders/hdr_lut_plain.hlsl", "cs_6_6", "main", "hdr_lut_plain"),
        ("shaders/hdr_output.hlsl", "ps_6_6", "main", "hdr_output"),
        ("shaders/hdr_calibration.hlsl", "ps_6_6", "main", "hdr_calibration"),
        ("shaders/detile.hlsl", "cs_6_0", "main", "detile"),
        // VINT, 2026-12-30. Embed the temporal mask shader and its root signature.
        ("shaders/fsr_masks.hlsl", "cs_6_0", "main", "fsr_masks"),
        ("shaders/fsr_frame_inputs.hlsl", "cs_6_0", "main", "fsr_frame_inputs"),
        ("shaders/accel_decode.hlsl", "cs_6_0", "cs_positions", "accel_decode_positions"),
        ("shaders/accel_decode.hlsl", "cs_6_0", "cs_indices", "accel_decode_indices"),
        ("shaders/card_probe.hlsl", "cs_6_0", "alu", "card_probe_alu"),
        ("shaders/card_probe.hlsl", "cs_6_0", "read_raw", "card_probe_read_raw"),
        ("shaders/card_probe.hlsl", "cs_6_0", "read_constants", "card_probe_read_constants"),
        ("shaders/compose.hlsl", "vs_6_0", "vs_main", "compose_vertex"),
        ("shaders/compose.hlsl", "ps_6_0", "ps_main", "compose_planes"),
        ("shaders/compose.hlsl", "ps_6_0", "ps_base", "compose_base"),
        ("shaders/compose.hlsl", "ps_6_0", "ps_hdr10", "compose_hdr10"),
        ("shaders/compose.hlsl", "ps_6_0", "ps_hdr10_base", "compose_hdr10_base"),
        ("shaders/compose.hlsl", "ps_6_0", "ps_exposed", "compose_exposed"),
        ("shaders/compose.hlsl", "ps_6_0", "ps_hdr10_exposed", "compose_hdr10_exposed"),
        ("shaders/overlay_panel.hlsl", "vs_6_0", "vs_main", "overlay_panel_vertex"),
        ("shaders/overlay_panel.hlsl", "ps_6_0", "ps_main", "overlay_panel_pixel"),
        ("shaders/overlay_panel.hlsl", "ps_6_0", "ps_hdr10", "overlay_panel_hdr10"),
        ("examples/view_starts.hlsl", "cs_6_6", "read", "view_starts_read"),
        ("examples/view_starts.hlsl", "cs_6_6", "change", "view_starts_change"),
        ("src/acceleration/tests/trace.hlsl", "cs_6_5", "main", "structure_trace"),
    ] {
        let source = manifest.join(source);
        println!("cargo:rerun-if-changed={}", source.display());
        let out = out_dir.join(format!("{name}.dxil"));
        let run = table::dxc_command(dxc)
            .args(["-T", model, "-E", entry, "-HV", "2021", "-O3", "-Qstrip_debug", "-Qstrip_reflect", "-Fo"])
            .arg(&out)
            .arg(&source)
            .output()
            .map_err(|e| table::cannot_run(dxc, &e))?;
        if !run.status.success() {
            return Err(format!(
                "backend-shader-compile: {} failed:\n{}{}",
                source.display(),
                String::from_utf8_lossy(&run.stdout),
                String::from_utf8_lossy(&run.stderr)
            ));
        }
    }
    Ok(())
}

fn build(dxc: &Path, dir: &Path, out_dir: &Path) -> Result<Vec<u8>, String> {
    // Every file in the folder, shared includes too: an edited include
    // rebuilds the table.
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            println!("cargo:rerun-if-changed={}", entry.path().display());
        }
    }
    let sources = table::sources(dir)?;
    if sources.is_empty() {
        return table::pack_pinned(Vec::new());
    }
    let mut entries = Vec::with_capacity(sources.len());
    for (path, key, stage) in sources {
        let out = out_dir.join(path.file_name().expect("a source file name")).with_extension("dxil");
        let text = std::fs::read_to_string(&path).map_err(|e| format!("shader-replacement-compile: {}: {e}", path.display()))?;
        let pins = table::pins(&text)?;
        let dxil = table::compile(dxc, &path, stage, &out)?;
        let second = text.contains(table::EXACT_STARTS).then_some(table::EXACT_STARTS);
        let exact = second.map(|name| table::compile_form(dxc, &path, stage, &out, Some(name))).transpose()?;
        entries.push((key, stage, pins, dxil, exact));
    }
    table::pack_forms(entries)
}
