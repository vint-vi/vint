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
        source: "ef62bb281711facf0d58397bf18157da7ab31a07943bbc98d05ddb127dd93c24",
        control: "38b5d74318c4ba53eb3f2388c342f5283e5a099cf9be60345f31e208124d2bea",
        trial: "2d1fe1156f50a017003c96c26d927ebefc9367984a8a8d593d2ed0cb3201608d",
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
        source: "d5c3786adfb6ce2f07c7fae375152d48ba5f955dfc5eaf276fb6a7f57864ace0",
        control: "81f38fd8c59e047f78a60444db14d85c48244c9dc27ee561306e72ac3e9759f9",
        trial: "c70bf9b0e2bfcc298fcf2bae98c458d02d5b75a2fa8bc2413d7fccbff0a7fcd2",
        counts: (21, 21, 27),
        views: &[(32, false), (16, false), (48, false)],
    },
    Program {
        id: "36f04a4ed0ad1d9b",
        source: "edc887d7294abe853ad7760029975b8682ccca7bf96f01a504f36ce0bafb0e6c",
        control: "b753595261f7efe194fbd3aaec479c51565eb3ae8163329763bdd7b7fda56bef",
        trial: "f05c21c9efe75836e6de7c868022a42ae9c601403e3fcb984e405dfc563d4468",
        counts: (9, 9, 15),
        views: &[(8, false), (24, false)],
    },
    Program {
        id: "3592426e3e9142d8",
        source: "8dff0151afebe1da28e84f540904416a896e77e884c58ad242c0a0bcaf7564dc",
        control: "9a8d9f63a6546f3dd446a6760d06297826ef9d9267efe00b0f0e59b46eab069f",
        trial: "bc1808bd45f9b0b85e9c81b2d2555d5f3dc46c660f26728d1c45847a1a37b748",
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
            "964eb36ac550997f48a6d5bee2adbbd1d2a1e15e99f47a9ea05fc76811916b54",
        ),
        (
            "ray_joined_classes",
            combined,
            "52c0d8eb58b47ba88ada5842a1f5c0a2ff9383244dff654c665dcea84db81f03",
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
