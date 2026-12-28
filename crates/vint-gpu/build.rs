//! Compiles D3D12 Memory Allocator and the layer's two C functions over it (`d3d12ma/`), for
//! `src/texheap.rs`. Only a Windows target has D3D12.

mod compact_build;
mod dxc;
mod ray_build;

// Compile the plane shaders together. The HDR library needs DXC, and
// embedding the results keeps live changes independent of compiler DLLs.
fn planes() {
    println!("cargo:rerun-if-changed=src/hdr");
    println!("cargo:rerun-if-changed=src/native_pass/depth_tile.hlsl");
    println!("cargo:rerun-if-changed=src/native_pass/probes.hlsl");
    println!("cargo:rerun-if-changed=src/native_pass/gather");
    println!("cargo:rerun-if-changed=dxc.rs");
    println!("cargo:rerun-if-env-changed=DXC");
    println!("cargo:rerun-if-changed=compact_build.rs");
    let compiler = dxc::dxc();
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    compact_build::compile(&compiler, &out);
    ray_build::compile(&compiler, &out);
    for (file, entry, profile, name) in [
        ("src/hdr/planes.hlsl", "corner", "vs_6_0", "corner"),
        ("src/hdr/planes.hlsl", "texel", "ps_6_0", "texel"),
        ("src/hdr/planes.hlsl", "mapped", "ps_6_0", "mapped"),
        ("src/native_pass/depth_tile.hlsl", "main", "cs_6_6", "depth_tile"),
        ("src/native_pass/gather/temporal.hlsl", "main", "cs_6_6", "temporal"),
        ("src/native_pass/gather/masks.hlsl", "main", "cs_6_6", "masks"),
        ("src/native_pass/gather/temporal.hlsl", "main", "cs_6_6", "hustler_temporal"),
        ("src/native_pass/gather/masks.hlsl", "main", "cs_6_6", "hustler_masks"),
        ("src/native_pass/gather/luminance.hlsl", "main", "cs_6_6", "luminance"),
        ("src/native_pass/gather/material_vs.hlsl", "main", "vs_6_6", "material_vs"),
        ("src/native_pass/gather/light_records.hlsl", "main", "cs_6_6", "light_records"),
        ("src/native_pass/gather/light_records.hlsl", "reference", "cs_6_6", "light_records_reference"),
        ("src/native_pass/gather/disocclusion.hlsl", "main", "cs_6_6", "disocclusion"),
        ("src/native_pass/gather/bent_ao.hlsl", "main", "cs_6_6", "bent_ao"),
        ("src/native_pass/gather/reconstruction.hlsl", "main", "cs_6_6", "reconstruction"),
        ("src/native_pass/gather/radiance.hlsl", "main", "cs_6_6", "radiance"),
        ("src/native_pass/gather/blur.hlsl", "horizontal", "cs_6_6", "blur_x"),
        ("src/native_pass/gather/blur.hlsl", "vertical", "cs_6_6", "blur_y"),
        ("src/native_pass/gather/blur.hlsl", "horizontal", "cs_6_6", "blur_wave_x"),
        ("src/native_pass/gather/blur.hlsl", "vertical", "cs_6_6", "blur_wave_y"),
        ("src/native_pass/gather/opaque.hlsl", "main", "cs_6_6", "gather0"),
        ("src/native_pass/gather/translucent.hlsl", "main", "cs_6_6", "gather1"),
        ("src/native_pass/gather/opaque.hlsl", "main", "cs_6_6", "shared_gather0"),
        ("src/native_pass/gather/translucent.hlsl", "main", "cs_6_6", "shared_gather1"),
        ("src/native_pass/gather/opaque.hlsl", "main", "cs_6_6", "prefetch_gather0"),
        ("src/native_pass/gather/translucent.hlsl", "main", "cs_6_6", "prefetch_gather1"),
        ("src/native_pass/probes.hlsl", "main", "cs_6_6", "probes"),
    ] {
        let mut command = std::process::Command::new(&compiler);
        if name.starts_with("hustler_") {
            command.arg("-DVINT_HUSTLER_STABILITY=1");
        }
        if name.starts_with("light_records") {
            command.arg("-Gis");
        }
        if name.starts_with("blur_") {
            // The pinned translations already require native half operations.
            command.arg("-enable-16bit-types");
        }
        if name.starts_with("blur_wave_") {
            command.arg("-DVINT_BLUR_WAVE=1");
        }
        if name.starts_with("shared_gather") {
            command.args(["-DVINT_GATHER_PREFETCH=1", "-DVINT_SHARE_DEPTH=1"]);
        }
        if name.starts_with("prefetch_gather") {
            command.arg("-DVINT_GATHER_PREFETCH=1");
        }
        let result = command
            .args(["-HV", "2021", "-O3", "-E", entry, "-T", profile, "-Fo"])
            .arg(out.join(format!("{name}.dxil")))
            .arg(file)
            .output()
            .expect("set DXC to the Windows SDK shader compiler");
        assert!(
            result.status.success(),
            "{entry}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

fn main() {
    println!("cargo:rerun-if-changed=d3d12ma");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    planes();
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .include("d3d12ma")
        .file("d3d12ma/D3D12MemAlloc.cpp")
        .file("d3d12ma/shim.cpp")
        .warnings(false)
        .compile("vint_d3d12ma");
    cc::Build::new()
        .file("d3d12ma/seh_guard.c")
        .warnings(false)
        .compile("vint_seh_guard");
}
