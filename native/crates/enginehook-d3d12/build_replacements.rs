//! The shader replacement table's build half, shared by `build.rs` (the
//! product table) and the crate's tests (the fixture): source naming, the one
//! `dxc` invocation, and the table encoding the runtime decodes
//! (`src/pipeline/stage/replace.rs`).
//!
//! A replacement source is: `<key>` is the
//! 64 hex digits of the console program's source identity
//! (`stage_key::source_key`: the container and the pixel form,
//! without the host settings, so one file serves every host; the create
//! finds it from its stage-store key through `source_of`), `<stage>` one of
//! `vs ps gs ms cs`, entry `main`.
//!
//! Immediate samplers: the translator names a program's literal samplers by a
//! slot of the immediate sampler range it books at run time, so a source
//! cannot name the translated stage's slot. A source pins its own slot
//! instead, one line per sampler:
//! `// enginehook-sampler <slot> <n>`: the source reads
//! `SamplerDescriptorHeap[1024 + <slot>]`, booked at the create with the
//! description of the translated stage's immediate sampler `<n>`
//! (`pipeline::stage::replace`). Pins take slots from the top of the range down.
//!
//! Exact view starts: where the host starts each view at its own byte
//! (`pipeline::exact_view_starts`, RADV) the translated stages
//! read no start remainder and do not bind the view words. A source that reads
//! one names [`EXACT_STARTS`]: it is compiled a second time with that macro
//! defined, and such a host takes the second form. Other sources have one form.
//!
//! Determinism: sources are taken in key order, compiled by the pinned
//! `dxc.exe` ([`find_dxc`]) with one fixed flag set (no debug part, no
//! reflection part, no root signature), and packed sorted by key. Equal
//! sources and an equal `dxc` give equal table bytes.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// Table magic and encoding version.
pub const MAGIC: [u8; 4] = *b"EHSR";
pub const VERSION: u32 = 3;

/// The macro of a source's second form, for hosts with exact view starts.
pub const EXACT_STARTS: &str = "EXACT_VIEW_STARTS";

/// Slots of the immediate sampler range a pin may name
/// (`descriptor::immediate::slots::IMMEDIATE_SAMPLER_SLOTS`).
pub const PIN_SLOTS: u32 = 1024;

/// One sampler pin: the replacement's immediate slot and the translated
/// stage's immediate sampler index whose description it takes.
pub type Pin = (u16, u8);

/// The shader model every replacement is compiled for: direct heap indexing
/// (the translator's binding form) needs 6.6.
pub const MODEL: &str = "6_6";

/// The stage byte of a source suffix: the stage store's own encoding
/// (`stages::stage_byte`: gs 4, vs 5, ps 6, ms 7, cs 8).
pub fn stage_code(suffix: &str) -> Option<u8> {
    Some(match suffix {
        "gs" => 4,
        "vs" => 5,
        "ps" => 6,
        "ms" => 7,
        "cs" => 8,
        _ => return None,
    })
}

fn profile(code: u8) -> &'static str {
    match code {
        4 => "gs",
        5 => "vs",
        6 => "ps",
        7 => "ms",
        _ => "cs",
    }
}

/// `<64 hex key>.<stage>.hlsl` to its key and stage byte.
pub fn parse_name(name: &str) -> Result<([u8; 32], u8), String> {
    let bad = || format!("shader-replacement-name: `{name}` is not <64 hex key>.<vs|ps|gs|ms|cs>.hlsl");
    let stem = name.strip_suffix(".hlsl").ok_or_else(bad)?;
    let (hex, stage) = stem.split_once('.').ok_or_else(bad)?;
    let stage = stage_code(stage).ok_or_else(bad)?;
    if hex.len() != 64 {
        return Err(bad());
    }
    let mut key = [0u8; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| bad())?;
    }
    Ok((key, stage))
}

/// The replacement sources in `dir`, sorted by file name (= by key). A
/// missing folder is an empty table; any other file is a build error.
pub fn sources(dir: &Path) -> Result<Vec<(PathBuf, [u8; 32], u8)>, String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".hlsl") {
            // Shared includes (`*.hlsli`) and notes sit beside the sources.
            continue;
        }
        let (key, stage) = parse_name(&name)?;
        out.push((path, key, stage));
    }
    out.sort_by(|a, b| a.0.file_name().cmp(&b.0.file_name()));
    Ok(out)
}

/// The pinned compiler for the tests (the build script knows its folder):
/// `vendor/dxc/pkg` of the repository, or of the workspace above it
/// (`build_vendor.rs`), whose `dxc.exe` loads the `dxcompiler.dll` and the signing `dxil.dll` of its own
/// folder. `None` when it is not there: the caller fails by name, never
/// with another compiler.
pub fn find_dxc() -> Option<PathBuf> {
    let relative = "vendor/dxc/pkg/build/native/bin/x64/dxc.exe";
    let dxc = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().skip(1).map(|root| root.join(relative)).find(|path| path.exists())?;
    let folder = dxc.parent()?;
    (dxc.exists() && folder.join("dxcompiler.dll").exists() && folder.join("dxil.dll").exists()).then_some(dxc)
}

/// `dxc.exe` is a Windows program: on Linux Wine runs it.
pub fn dxc_command(dxc: &Path) -> std::process::Command {
    if cfg!(windows) {
        return std::process::Command::new(dxc);
    }
    let mut wine = std::process::Command::new("wine");
    wine.arg(dxc);
    wine
}

pub fn cannot_run(dxc: &Path, error: &std::io::Error) -> String {
    let help = if cfg!(windows) { "" } else { ". It is a Windows program: install Wine, so that the command `wine` runs it" };
    format!("shader compiler: cannot run {}: {error}{help}", dxc.display())
}

/// Compiles one source to signed DXIL at `out`, with the fixed flag set.
pub fn compile(dxc: &Path, source: &Path, stage: u8, out: &Path) -> Result<Vec<u8>, String> {
    compile_form(dxc, source, stage, out, None)
}

/// [`compile`] with the macro `define` set.
pub fn compile_form(dxc: &Path, source: &Path, stage: u8, out: &Path, define: Option<&str>) -> Result<Vec<u8>, String> {
    let target = format!("{}_{MODEL}", profile(stage));
    let run = dxc_command(dxc)
        .args(["-T", &target, "-E", "main", "-HV", "2021", "-O3", "-Qstrip_debug", "-Qstrip_reflect"])
        .args(define.map(|name| format!("-D{name}=1")))
        .args(["-Qstrip_rootsignature", "-Fo"])
        .arg(out)
        .arg(source)
        .output()
        .map_err(|e| cannot_run(dxc, &e))?;
    if !run.status.success() {
        return Err(format!(
            "shader-replacement-compile: {} failed:\n{}{}",
            source.display(),
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        ));
    }
    std::fs::read(out).map_err(|e| format!("shader-replacement-compile: {}: {e}", out.display()))
}

/// The sampler pins a source declares (`// enginehook-sampler <slot> <n>`),
/// in source order. A malformed line, a slot outside the range or a slot
/// pinned twice fails the build by name.
pub fn pins(text: &str) -> Result<Vec<Pin>, String> {
    let mut out: Vec<Pin> = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("// enginehook-sampler") else { continue };
        let bad = || format!("shader-replacement-sampler-pin: `{}` is not `// enginehook-sampler <slot> <n>`", line.trim());
        let mut words = rest.split_whitespace();
        let slot: u32 = words.next().and_then(|w| w.parse().ok()).ok_or_else(bad)?;
        let n: u8 = words.next().and_then(|w| w.parse().ok()).ok_or_else(bad)?;
        if words.next().is_some() || slot >= PIN_SLOTS || out.iter().any(|p| u32::from(p.0) == slot) {
            return Err(bad());
        }
        out.push((slot as u16, n));
    }
    Ok(out)
}

/// One source of the table: its key, stage byte, pins, DXIL, and the DXIL of its
/// second form ([`EXACT_STARTS`]).
pub type Source = ([u8; 32], u8, Vec<Pin>, Vec<u8>, Option<Vec<u8>>);

/// [`pack_pinned`] for entries without sampler pins.
pub fn pack(entries: Vec<([u8; 32], u8, Vec<u8>)>) -> Result<Vec<u8>, String> {
    pack_pinned(entries.into_iter().map(|(key, stage, dxil)| (key, stage, Vec::new(), dxil)).collect())
}

/// [`pack_forms`] for entries with one form.
pub fn pack_pinned(entries: Vec<([u8; 32], u8, Vec<Pin>, Vec<u8>)>) -> Result<Vec<u8>, String> {
    pack_forms(entries.into_iter().map(|(key, stage, pins, dxil)| (key, stage, pins, dxil, None)).collect())
}

/// `[magic][version u32][count u32]` then per entry, sorted by key:
/// `[key 32][stage u8][pins u8][pins x (slot u16, n u8)][len u32][DXIL]` and
/// `[len u32][DXIL]` of the second form, length 0 where there is none.
/// A key listed twice is an error.
pub fn pack_forms(mut entries: Vec<Source>) -> Result<Vec<u8>, String> {
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(pair) = entries.windows(2).find(|pair| pair[0].0 == pair[1].0) {
        let hex: String = pair[0].0.iter().map(|b| format!("{b:02x}")).collect();
        return Err(format!("shader-replacement-duplicate-key: {hex} has two sources"));
    }
    let mut out = Vec::new();
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (key, stage, pins, dxil, exact) in entries {
        out.extend_from_slice(&key);
        out.push(stage);
        out.push(u8::try_from(pins.len()).map_err(|_| "shader-replacement-sampler-pin: too many pins".to_string())?);
        for (slot, n) in pins {
            out.extend_from_slice(&slot.to_le_bytes());
            out.push(n);
        }
        for form in [dxil, exact.unwrap_or_default()] {
            out.extend_from_slice(&(form.len() as u32).to_le_bytes());
            out.extend_from_slice(&form);
        }
    }
    Ok(out)
}
