//! Specialise literal table accesses in the same HLSL compiled for the
//! ordinary native PSOs. No copied kernels or second binding manifest.
#[path = "src/native_pass/compact/constants.rs"]
mod constants;
#[path = "src/native_pass/compact/layout.rs"]
mod layout;

use layout::Layout;
use std::path::Path;

fn packed(i: usize) -> String {
    format!("direct_words[{}][{}]", i / 4, i % 4)
}

fn address(table: u8, index: u8) -> String {
    let field = ["x", "y"][table as usize];
    format!("ud[1].{field}, {index}u")
}

// Direct SRVs have no descriptor bounds. The shared manifest is also
// the complete allowlist of literal uint4 rows for this alternate code.
fn direct_constants(name: &str, text: &mut String, layout: &Layout) {
    use std::fmt::Write;
    let views = match name {
        "temporal" => constants::TEMPORAL,
        "masks" => constants::MASKS,
        _ => unreachable!(),
    };
    assert!(layout.words() + 2 * views.len() <= 64);
    let mut prefix = String::new();
    for (i, view) in views.iter().enumerate() {
        let var = view.name;
        let source = address(view.table, view.entry);
        let def = format!("const uint {var} = entry({source});");
        assert_eq!(text.matches(&def).count(), 1, "{name}: {def}");
        if var == "cb5504" {
            // This single helper receives exactly the same literal entry.
            let tokens: String = text.split_whitespace().collect();
            assert_eq!(tokens.matches("eval_rt_stochastic(").count(), 2);
            assert!(tokens.contains("eval_rt_stochastic(uintcb5504,"));
            assert!(tokens.contains("eval_rt_stochastic(cb5504,"));
        }
        let register = constants::FIRST_SRV + i as u32;
        writeln!(
            prefix,
            "ByteAddressBuffer direct{i} : register(t{register}, space{});",
            constants::SPACE
        )
        .unwrap();
        assert!(view.rows.is_sorted());
        for &row in view.rows {
            let call = format!("constants({var}, {row}u)");
            let offset = u32::from(row) * 16;
            assert!(offset + 16 <= view.end());
            assert!(text.contains(&call), "{name}: missing {call}");
            *text = text.replacen(&call, &format!("direct{i}.Load4({offset}u)"), 1);
        }
    }
    assert!(
        !text.contains("constants("),
        "{name}: unproved constant load"
    );
    text.insert_str(0, &prefix);
}

fn source(name: &str, layout: &Layout, roots: bool) -> String {
    let dir = Path::new("src/native_pass/gather");
    let mut text = std::fs::read_to_string(dir.join(format!("{name}.hlsl"))).unwrap();
    assert!(layout.words() <= 64);
    if roots {
        direct_constants(name, &mut text, layout);
    }
    // Check the association of every named offset with its literal entry
    // before replacing the entries. A new lookup must extend the layout.
    let mut cursor = layout.slots().count();
    for &(var, table, index) in layout.biases {
        let slot = address(table, index);
        assert!(text.contains(&format!("uint {var} = entry({slot});")));
        let call = format!("bias({var})");
        assert!(text.contains(&call), "{name}: missing {call}");
        text = text.replace(&call, &packed(cursor));
        cursor += 1;
    }
    for (i, (table, index)) in layout.slots().enumerate() {
        let slot = address(table, index);
        let raw = format!("entry({slot})");
        let clamped = format!("slot({slot})");
        assert!(
            text.contains(&raw) || text.contains(&clamped),
            "{name}: missing {slot}"
        );
        let value = packed(i);
        text = text.replace(&raw, &value);
        text = text.replace(&clamped, &format!("min({value}, NULL_VIEW_SLOT)"));
    }
    for line in text.lines() {
        let code = line.split("//").next().unwrap_or_default();
        for token in ["entry(", "slot(", "bias(", "tableSlots", "shifts"] {
            assert!(!code.contains(token), "{name}: unexpected {token}");
        }
    }
    let common = std::fs::read_to_string(dir.join("common.hlsl")).unwrap();
    let rows = (layout.words() - layout::USER) / 4;
    let common = common.replacen(
        "uint4 ud[2];",
        &format!("uint4 ud[2]; uint4 direct_words[{rows}];"),
        1,
    );
    text.replace("#include \"common.hlsl\"", &common)
}

// Keep the ordinary compact sources byte-identical. Only these direct
// kernels have exact grids and disjoint logical tiles (see direct.rs).
fn tiled(name: &str, text: &str) -> String {
    let (original, replacement) = match name {
        // 8x4 groups. Exchange group x[2:1] with y[1:0], leaving
        // the intra-group coordinates, x[2:0] and y[1:0], untouched.
        "temporal" => (
            "const uint2 pix = dtid.xy;",
            r#"const uint2 group = dtid.xy >> uint2(3u, 2u);
    const uint delta = ((group.x >> 1u) ^ group.y) & 3u;
    const uint2 pix = dtid.xy ^ uint2(delta << 4u, delta << 2u);"#,
        ),
        // 8x8 groups. Only one y bit is available on the 270-row grid.
        // The Morton lane assignment is entirely inside each group.
        "masks" => (
            "const uint2 pix = (gid.xy << 3u) + uint2(localX, localY);",
            r#"const uint delta = ((gid.x >> 1u) ^ gid.y) & 1u;
    const uint2 group = gid.xy ^ uint2(delta << 1u, delta);
    const uint2 pix = (group << 3u) + uint2(localX, localY);"#,
        ),
        _ => unreachable!(),
    };
    assert_eq!(text.matches(original).count(), 1);
    text.replace(original, replacement)
}

pub fn compile(compiler: &Path, out: &Path) {
    println!("cargo:rerun-if-changed=src/native_pass/compact/layout.rs");
    println!("cargo:rerun-if-changed=src/native_pass/compact/constants.rs");
    for (name, layout, prefix) in [
        ("temporal", &layout::TEMPORAL, "compact"),
        ("masks", &layout::MASKS, "compact"),
        ("temporal", &layout::TEMPORAL, "compact_tile"),
        ("masks", &layout::MASKS, "compact_tile"),
        ("temporal", &layout::TEMPORAL, "compact_roots"),
        ("masks", &layout::MASKS, "compact_roots"),
        ("temporal", &layout::TEMPORAL, "compact_roots_tile"),
        ("masks", &layout::MASKS, "compact_roots_tile"),
        ("opaque", &layout::OPAQUE, "compact"),
        ("translucent", &layout::TRANSLUCENT, "compact"),
        ("opaque", &layout::OPAQUE, "compact_prefetch"),
        ("translucent", &layout::TRANSLUCENT, "compact_prefetch"),
    ] {
        let file = out.join(format!("{prefix}_{name}.hlsl"));
        let mut text = source(name, layout, prefix.starts_with("compact_roots"));
        if prefix.ends_with("_tile") {
            text = tiled(name, &text);
        }
        std::fs::write(&file, text).unwrap();
        for variant in ["", "hustler_"] {
            let mut command = std::process::Command::new(compiler);
            command.args(["-I", "src/native_pass/gather"]);
            if !variant.is_empty() {
                if !matches!(name, "temporal" | "masks") {
                    continue;
                }
                command.arg("-DVINT_HUSTLER_STABILITY=1");
            }
            if prefix == "compact_prefetch" {
                command.arg("-DVINT_GATHER_PREFETCH=1");
            }
            let result = command
                .args(["-HV", "2021", "-O3", "-E", "main", "-T", "cs_6_6", "-Fo"])
                .arg(out.join(format!("{variant}{prefix}_{name}.dxil")))
                .arg(&file)
                .output()
                .expect("set DXC to the Windows SDK shader compiler");
            assert!(
                result.status.success(),
                "{variant}{name}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }
}
