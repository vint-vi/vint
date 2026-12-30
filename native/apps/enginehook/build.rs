// VINT, 2026-12-30. Bind the optional VISE integration to the reviewed site tables.
mod build_runtime;
mod build_vise;

fn main() {
    build_vise::generate();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_runtime.rs");
    println!("cargo:rustc-env=ENGINEHOOK_COMMIT={}", commit());
    println!("cargo:rustc-env=ENGINEHOOK_OPTIONS={}", options());
    match build_name() {
        Ok(name) => println!("cargo:rustc-env=ENGINEHOOK_BUILD={name}"),
        Err(error) => {
            println!("cargo::error={error}");
            return;
        }
    }
    build_runtime::place();
    resources();
    println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKVersion,DATA");
    println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKPath,DATA");
    println!("cargo:rustc-link-arg-bins=/DELAYLOAD:d3d12.dll");
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
}

/// How this program is built, for its log: `release` is the product, `dev`
/// the everyday build, `test` the one `cargo test` makes. `+cpu` and `+pgo`:
/// with flags of its own (docs/building.md, "Special builds").
///
/// The processor is set in `.cargo/config.toml`. A `RUSTFLAGS` of the user
/// replaces that file's flags without a word, so it is checked here.
fn build_name() -> Result<String, String> {
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    if !["avx2", "bmi2", "fma"].iter().all(|wanted| features.split(',').any(|f| f == *wanted)) {
        return Err("this would not be the same program: the flag `-C target-cpu=x86-64-v3` of .cargo/config.toml is missing. \
                    The environment variable RUSTFLAGS replaces it: unset it, or add the flag to it. \
                    Without RUSTFLAGS: run cargo in the folder of the source code"
            .into());
    }
    let folder = build_runtime::exe_dir().file_name().expect("a profile folder").to_string_lossy().into_owned();
    let mut name = match (folder.as_str(), std::env::var("OPT_LEVEL").as_deref()) {
        ("debug", Ok("0")) => "test".to_owned(),
        ("debug", _) => "dev".to_owned(),
        _ => folder,
    };
    let flags = std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    if flags.split('\x1f').filter_map(|f| f.split_once("target-cpu=")).any(|(_, cpu)| cpu != "x86-64-v3") {
        name += "+cpu";
    }
    if flags.contains("profile-use") || flags.contains("profile-generate") {
        name += "+pgo";
    }
    Ok(name)
}

/// The commit this build was made from; `unknown` outside a repository.
/// Uncommitted edits are not told. Without a `git` that answers (not in the
/// path, or it refuses a folder of another user) the repository's own files are read.
fn commit() -> String {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned()).filter(|s| !s.is_empty())
    };
    // HEAD changes on a checkout, its log on every commit.
    for file in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&["rev-parse", "--git-path", file]).filter(|p| std::path::Path::new(p).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    git(&["rev-parse", "--short=12", "HEAD"]).or_else(commit_from_files).unwrap_or_else(|| "unknown".to_owned())
}

/// `HEAD` of a plain clone: a commit, or a branch in its own file or in `packed-refs`.
fn commit_from_files() -> Option<String> {
    let git = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").ok()?).join("../../.git");
    let read = |file: &str| {
        let path = git.join(file);
        let text = std::fs::read_to_string(&path).ok()?;
        println!("cargo:rerun-if-changed={}", path.display());
        Some(text)
    };
    let head = read("HEAD")?;
    let commit = match head.trim().strip_prefix("ref: ") {
        None => head.trim().to_owned(),
        Some(branch) => match read(branch) {
            Some(text) => text.trim().to_owned(),
            None => read("packed-refs")?.lines().find_map(|line| line.strip_suffix(branch)?.strip_suffix(' ').map(str::to_owned))?,
        },
    };
    let whole = commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit());
    whole.then(|| commit[..12].to_owned())
}

/// The options of this build that change what it measures or checks, for its log: `none` is the product.
fn options() -> String {
    let on = |option: &&str| std::env::var_os(format!("CARGO_FEATURE_{}", option.to_uppercase().replace('-', "_"))).is_some();
    let options: Vec<&str> = OPTIONS.iter().copied().filter(on).collect();
    if options.is_empty() { "none".to_owned() } else { options.join("+") }
}

const OPTIONS: [&str; 9] = [
    "telemetry",
    "telemetry-full",
    "telemetry-memory",
    "diagnostics",
    "chunk-probe",
    "chunk-probe-continue",
    "chunk-probe-all",
    "shader-capture",
    "eager-variants",
];

fn entry(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for n in [0xFFFF, kind, 0xFFFF, id] {
        out.extend(n.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    out.extend(0x1030u16.to_le_bytes());
    out.extend(0x0409u16.to_le_bytes());
    out.extend([0u8; 8]);
    out.extend(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn resources() {
    let mut res = Vec::new();
    entry(&mut res, 0, 0, &[]);
    if let Some(icons) = icon() {
        res.extend(icons);
    }
    entry(&mut res, 16, 1, &version("EngineHook", "EngineHook: native PC host for console titles"));
    let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("enginehook.res");
    std::fs::write(&out, res).expect("the .res is written into OUT_DIR");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

fn icon() -> Option<Vec<u8>> {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let file = std::path::Path::new(&dir).join("enginehook.ico");
    println!("cargo:rerun-if-changed={}", file.display());
    let ico = std::fs::read(&file).ok()?;
    let word = |at: usize| u16::from_le_bytes([ico[at], ico[at + 1]]) as usize;
    let long = |at: usize| u32::from_le_bytes([ico[at], ico[at + 1], ico[at + 2], ico[at + 3]]) as usize;
    if ico.len() < 6 || word(0) != 0 || word(2) != 1 || ico.len() < 6 + 16 * word(4) {
        println!("cargo:warning=enginehook.ico is not an icon file: no icon");
        return None;
    }
    let mut res = Vec::new();
    let count = word(4);
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let at = 6 + 16 * i;
        let (size, offset) = (long(at + 8), long(at + 12));
        let Some(picture) = ico.get(offset..offset + size) else {
            println!("cargo:warning=enginehook.ico is cut short: no icon");
            return None;
        };
        entry(&mut res, 3, i as u16 + 1, picture);
        group.extend(&ico[at..at + 12]);
        group.extend((i as u16 + 1).to_le_bytes());
    }
    entry(&mut res, 14, 1, &group);
    Some(res)
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn align(buf: &mut Vec<u8>) {
    while !buf.len().is_multiple_of(4) {
        buf.push(0);
    }
}

fn node(key: &str, value: &[u8], value_len: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0u8; 6];
    b[2..4].copy_from_slice(&value_len.to_le_bytes());
    b[4..6].copy_from_slice(&u16::from(text).to_le_bytes());
    b.extend(wide(key));
    align(&mut b);
    b.extend_from_slice(value);
    for child in children {
        align(&mut b);
        b.extend_from_slice(child);
    }
    let len = b.len() as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    b
}

fn version(product: &str, description: &str) -> Vec<u8> {
    let parts: Vec<u16> = env!("CARGO_PKG_VERSION").split('.').map(|p| p.parse().unwrap_or(0)).chain([0, 0, 0]).take(4).collect();
    let ms = u32::from(parts[0]) << 16 | u32::from(parts[1]);
    let ls = u32::from(parts[2]) << 16 | u32::from(parts[3]);
    let mut fixed = Vec::new();
    for v in [0xFEEF04BDu32, 0x0001_0000, ms, ls, ms, ls, 0x3F, 0, 0x0004_0004, 1, 0, 0, 0] {
        fixed.extend(v.to_le_bytes());
    }
    let number = parts.iter().map(u16::to_string).collect::<Vec<_>>().join(".");
    let strings: Vec<Vec<u8>> = [("FileDescription", description), ("ProductName", product), ("InternalName", product), ("FileVersion", number.as_str()), ("ProductVersion", number.as_str())]
        .iter()
        .map(|(k, v)| node(k, &wide(v), (v.encode_utf16().count() + 1) as u16, true, &[]))
        .collect();
    let table = node("040904B0", &[], 0, true, &strings);
    let string_info = node("StringFileInfo", &[], 0, true, &[table]);
    let translation: Vec<u8> = [0x0409u16, 0x04B0].iter().flat_map(|v| v.to_le_bytes()).collect();
    let var = node("Translation", &translation, 4, false, &[]);
    let var_info = node("VarFileInfo", &[], 0, true, &[var]);
    node("VS_VERSION_INFO", &fixed, 52, false, &[string_info, var_info])
}
