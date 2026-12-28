//! Compile optional ray companions from the checked-in replacement sources.
//! Keep the shipped files, ordinary build products and custom overrides intact.
#[path = "src/shader_replace/ray_classes/filter.rs"]
mod filter;
#[path = "src/shader_replace/ray_routes/source.rs"]
mod routes;

use std::{fmt::Write, fs, path::Path, process::Command};

struct Program {
    id: &'static str,
    source: &'static str,
    control: &'static str,
    trial: &'static str,
    counts: (usize, usize, usize),
    // (dword, reads positions), in t248.. order, all in root parameter 1.
    views: &'static [(u32, bool)],
}

const PROGRAMS: &[Program] = &[
    Program {
        id: "f22a76fcb967ee59",
        source: "0c4bf35e821eeb5d79274fd2e5386a1f78044dcd4002a61d1e3ef76890666d22",
        control: "0394d251aa003995f12341a365116eb005250d22e4504a878080e9a09e58f088",
        trial: "140cefa40c59c31f5e1f997eae4cca59e1cc8172c07ee4c94ed8ea1faad3c53c",
        counts: (9, 9, 12),
        views: &[(8, false), (24, false), (48, false)],
    },
    Program {
        id: "6d7fe7745ab9c6d8",
        source: "73236b10b37dc12474fd1a1a9e138e555c82127f503ffa09602e48c6057a30c2",
        control: "d105a8a6917b514e8baafae9ea79a768cf60b6512d54a75c6fc15efa9293361c",
        trial: "d29bea2d512d28e10b384f3fa3b7b2764563ca92a2b6afda389d7dc7de4ab00b",
        counts: (15, 15, 18),
        views: &[(8, true), (32, true), (56, false)],
    },
    Program {
        id: "b58eb3ca6ee46427",
        source: "95f82b787f58619fcbdd4b70a95c9f4c645a2469945600333bd12decb1bc4848",
        control: "255b029be3ed1de4fae539d4ff90d8b3509bc00bb7a2a9be77203976e7f567e7",
        trial: "a6f5d5a30114e69cde030f3b10efeb287097bd55b6c481b8bbee5ae9ad569fbb",
        counts: (21, 21, 27),
        views: &[(32, false), (16, false), (48, false)],
    },
    Program {
        id: "36f04a4ed0ad1d9b",
        source: "2430fd8a151d66ad90bd6501cb70a6dc5638bd8fb7d1b92fcf6e4b8d0780eea6",
        control: "d4efdebfd953618ef8266ad99603fb7a3c76a9c9277bed2c467b415458caeec5",
        trial: "4b03b18527fbb31b85354b89c09ac934d24eca5ce6f2ad003dc961e3b4523f6c",
        counts: (9, 9, 15),
        views: &[(8, false), (24, false)],
    },
    Program {
        id: "3592426e3e9142d8",
        source: "b962e76bad4696efa8600d3cda3d39bda9d29be56a79e2570a12d9937b83a03e",
        control: "5c04acc6a71601539ea956921e995e05215dd6d18484499438f959a89a09db29",
        trial: "802e969a6860afd1f180ce50054512e2e0ecc2e1c8dfd921e7de92bc28424d81",
        counts: (21, 21, 27),
        views: &[(32, false), (16, false), (48, false)],
    },
];

fn shader(dxc: &Path, out: &Path, stem: &str, text: &str) -> Option<Vec<u8>> {
    let input = out.join(format!("{stem}.hlsl"));
    let output = out.join(format!("{stem}.dxil"));
    fs::write(&input, text).unwrap();
    let run = Command::new(dxc)
        .args([
            "-nologo",
            "-T",
            "cs_6_6",
            "-E",
            "main",
            "-HV",
            "2021",
            "-O3",
            "-Qstrip_reflect",
        ])
        .arg(input)
        .arg("-Fo")
        .arg(&output)
        .output()
        .expect("set DXC to the Windows SDK shader compiler");
    if !run.status.success() {
        eprintln!("{stem}: {}", String::from_utf8_lossy(&run.stderr));
        return None;
    }
    fs::read(output).ok()
}

fn matches(bytes: &[u8], digest: &str) -> bool {
    blake3::hash(bytes).to_hex().as_str() == digest
}

fn verified(dxc: &Path, out: &Path, program: &Program) -> Option<String> {
    let id = program.id;
    let file = format!("../../shaders/replace/{id}.compute.hlsl");
    println!("cargo:rerun-if-changed={file}");
    let source = fs::read_to_string(&file).ok()?;
    let source = source.replace("\r\n", "\n");
    if !matches(source.as_bytes(), program.source) {
        return None;
    }
    let trial = filter::rewrite(&source, program.counts)?;
    (shader(dxc, out, &format!("ray_{id}_original"), &source)
        .is_some_and(|bytes| matches(&bytes, program.control))
        && shader(dxc, out, &format!("ray_{id}"), &trial)
            .is_some_and(|bytes| matches(&bytes, program.trial)))
    .then_some(source)
}

// A different route compiler result must not invalidate either ordinary
// code or the independent class-only variant.
fn routes(dxc: &Path, out: &Path, source: &str, program: &Program) -> Option<&'static str> {
    if program.id != routes::ID {
        return None;
    }
    let plain = routes::merge(source).ok()?;
    let combined = filter::rewrite(&plain, program.counts)?;
    for (stem, text, digest) in [
        (
            "ray_joined",
            plain,
            "5fd48fa736fdc2bfcfd37bdd1207376ff1329050921adb7697adaaa999b25e39",
        ),
        (
            "ray_joined_classes",
            combined,
            "027f9cfed9135de0cb6f56878f5e0e9bfd4c7eb689a99e948240ccbd726d93f9",
        ),
    ] {
        if !matches(&shader(dxc, out, stem, &text)?, digest) {
            return None;
        }
    }
    Some(
        r#"Some(Routes {
        plain: include_bytes!(concat!(env!("OUT_DIR"), "/ray_joined.dxil")),
        classes: include_bytes!(concat!(env!("OUT_DIR"), "/ray_joined_classes.dxil")),
    })"#,
    )
}


// The six VBuffer programs expose optional aggregate position diagnostics.
// As in Hustler AMD (beta-8 CHANGELOG), compile out only those calls. Keep
// the application shader and diagnostics builds byte-for-byte unchanged.
fn compile_counters(dxc: &Path, out: &Path) {
    let mut index = String::from("&[\n");
    for (id, calls) in [
        ("08e50a381bf0a55d", 8),
        ("0fa0a1fcb90a8d21", 8),
        ("381ef16494cc782d", 14),
        ("41d9434155880e8a", 8),
        ("6d7fe7745ab9c6d8", 14),
        ("8e5d070d8d4793ea", 14),
    ] {
        let path = format!("../../shaders/replace/{id}.compute.hlsl");
        println!("cargo:rerun-if-changed={path}");
        let Ok(source) = fs::read_to_string(path) else { continue };
        let source = source.replace("\r\n", "\n");
        // Leave the argument evaluation to DXC. All accesses in this
        // function belong to the unused u252 range, never to the pool.
        let Some(start) = source.find("void rt_count(uint i, bool lanes)\n{") else { continue };
        let Some(end) = source[start..].find("\n}") else { continue };
        let body = &source[start..start+end+2];
        if source.matches("rt_count(").count() != calls+1 || source.matches("rt_counts").count() != 2
            || body != include_str!("src/shader_replace/counter_body.hlsl").trim().replace("\r\n","\n") {
            continue;
        }
        let plain = source.replacen(body, "void rt_count(uint i, bool lanes) {}", 1);
        let Some(original) = shader(dxc, out, &format!("count_{id}"), &source) else { continue };
        if shader(dxc, out, &format!("quiet_{id}"), &plain).is_none() { continue; }
        let digest = blake3::hash(&original);
        writeln!(index,r#"CounterShader {{
            id: "{id}",
            original: "{digest}",
            code: include_bytes!(concat!(env!("OUT_DIR"), "/quiet_{id}.dxil")),
            #[cfg(test)] control: include_bytes!(concat!(env!("OUT_DIR"), "/count_{id}.dxil")),
        }},"#).unwrap();
    }
    index.push_str("]\n");
    fs::write(out.join("quiet_rays.rs"), index).unwrap();
}

pub fn compile(dxc: &Path, out: &Path) {
    println!("cargo:rerun-if-changed=src/shader_replace/counter_body.hlsl");
    compile_counters(dxc, out);
    println!("cargo:rerun-if-changed=ray_build.rs");
    println!("cargo:rerun-if-changed=src/shader_replace/ray_classes");
    println!("cargo:rerun-if-changed=src/shader_replace/ray_routes/source.rs");
    let mut index = String::from("&[\n");
    for program in PROGRAMS {
        // A different source or compiler can still be used by the ordinary
        // loader. Never expose an old variant left in OUT_DIR on a mismatch.
        if let Some(source) = verified(dxc, out, program) {
            let routes = routes(dxc, out, &source, program).unwrap_or("None");
            let id = program.id;
            let digest = program.control;
            let views = program.views;
            writeln!(
                index,
                r#"Kernel {{
                    id: "{id}",
                    control_digest: "{digest}",
                    views: &{views:?},
                    code: include_bytes!(concat!(env!("OUT_DIR"), "/ray_{id}.dxil")),
                    routes: {routes},
                    #[cfg(test)]
                    control: include_bytes!(concat!(env!("OUT_DIR"), "/ray_{id}_original.dxil")),
                }},"#
            )
            .unwrap();
        }
    }
    index.push_str("]\n");
    fs::write(out.join("ray_classes.rs"), index).unwrap();

    let probe = include_str!("src/shader_replace/ray_classes/probe.hlsl");
    let fast = filter::rewrite(probe, (1, 1, 1)).expect("class probe shape");
    shader(dxc, out, "ray_class_control", probe).expect("class probe");
    shader(dxc, out, "ray_class_trial", &fast).expect("optimized class probe");
    shader(
        dxc,
        out,
        "ray_class_negative",
        &format!("#define NEGATIVE_CONTROL\n{probe}"),
    )
    .expect("class probe negative control");
}
