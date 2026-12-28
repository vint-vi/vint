//! Run the three intact near-query loops on generated triangles. The ID
//! counter counts source accesses only, never driver memory operations.
use super::*;
use anyhow::{Context, Result, ensure};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Original,
    Guarded,
    Missing9,
    Missing11,
    LateCap,
}

fn shader(choice: Choice) -> Result<String> {
    let original = source::control();
    // Require the exact source accepted by the far-route pass.
    let joined = source::merge(&original)?;
    let mut text = if choice == Choice::Original {
        original
    } else {
        ids::classify(&joined)?
    };
    match choice {
        Choice::Missing9 => text = text.replace("== 0x200u &&", "== 0x201u &&"),
        Choice::Missing11 => text = text.replace("== 0x800u &&", "== 0x801u &&"),
        Choice::LateCap => text = text.replace("_cap <= ", "_cap < "),
        _ => {}
    }
    let mut output = include_str!("id_probe.hlsl").to_owned();
    for (slot, begin, end, q, count, valid) in [
        (
            "FIRST",
            "float _1180 =",
            "uint _4350;",
            "_1183",
            "_1218",
            "_1214",
        ),
        (
            "SECOND",
            "float _1491 =",
            "uint _4182;",
            "_1492",
            "_1526",
            "_1523",
        ),
        (
            "THIRD",
            "bool _1637 =",
            "_count23 = _1640;",
            "_1618",
            "_1640",
            "_1637",
        ),
    ] {
        let a = text.find(begin).context("near ray start")?;
        let b = text.find(end).context("near ray end")?;
        ensure!(a < b);
        let mut code = text[a..b].to_owned();
        let increment = format!("{count} += 1u;");
        let id = format!("{q}.CandidateInstanceID()");
        ensure!(code.matches(&increment).count() == 1 && code.matches(&id).count() == 1);
        let line = code
            .lines()
            .find(|l| l.contains(&id))
            .context("ID load")?
            .to_owned();
        code=code.replacen(&line,&format!("reads++; {line}"),1)
            .replacen(&increment,&format!(r#"
               if (events < 8u)
                   result.Store4(row + 64u + events * 16u, uint4({q}.CandidatePrimitiveIndex(),
                       asuint({q}.CandidateTriangleRayT()), uint({q}.CandidateTriangleFrontFace()), {q}.CandidateGeometryIndex()));
               events++;
               {increment}"#),1);
        code.push_str(&format!(
            r#"
            if ({valid}) {{
                status = {q}.CommittedStatus();
                if (status == 1u) distance = asuint({q}.CommittedRayT());
            }}"#
        ));
        output = output.replace(&format!("/* {slot} */"), &code);
    }
    Ok(output)
}

fn data() -> Vec<Input> {
    let mut result = rows();
    let nearest = [
        10000f32.to_bits(),
        1f32.to_bits(),
        6f32.to_bits(),
        0,
        0x80000000,
        0x7fc0_1234,
        0x7f80_0001,
        3f32.to_bits(),
    ];
    for (i, row) in result.iter_mut().enumerate() {
        let wave = i / 32;
        let lane = i % 32;
        row[0] = 1 + ((lane + wave) % 3) as u32;
        row[1] = [0, 1, 2, 3, 4, 6, 7, 65535, 65535, 65535, 65535][(lane + wave / 3) % 11];
        row[2] = if i % 47 == 0 { 0 } else { 10000f32.to_bits() };
        let flags = [
            0, 512, 2048, 4096, 16384, 131072, 0x3da00, 512, 2048, 0, 2048, 512,
        ];
        row[3] = if wave < 128 {
            let mut mask = 0;
            for (n, b) in [9, 11, 12, 14, 15, 16, 17].into_iter().enumerate() {
                mask |= (((wave >> n) & 1) as u32) << b;
            }
            mask
        } else {
            flags[(lane + wave / 4) % flags.len()]
                | (0xfffc25ffu32 & (i as u32).wrapping_mul(49037))
        };
        if i % 13 == 0 && wave >> 8 != 2 {
            row[6] = if row[10] == 1f32.to_bits() {
                1f32.to_bits()
            } else {
                6f32.to_bits()
            };
        }
        row[12] = nearest[(lane + wave / 7) % 8];
        row[13] = 0x1234;
        row[14] = nearest[(lane / 3 + wave) % 8];
        row[15] = 0x8765_4300;
    }
    result
}

#[test]
fn ray_instance_body_preserves_all_three_queries() -> Result<()> {
    for choice in [
        Choice::Original,
        Choice::Guarded,
        Choice::Missing9,
        Choice::Missing11,
        Choice::LateCap,
    ] {
        let text = shader(choice)?;
        ensure!(text.matches(".TraceRayInline(").count() == 3);
        ensure!(text.matches(".CandidateInstanceID(").count() == 3);
        ensure!(text.matches(".CommitNonOpaqueTriangleHit(").count() == 3);
        ensure!(text.matches(".Abort(").count() == 3);
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows SDK, DXR 1.1 and fresh private VINT_RAY_ROUTES_DIR"]
fn synthetic_ray_instance_ids() -> Result<()> {
    let dir = directory()?;
    let host = host().context("D3D12 host")?;
    let scene = Scene::new(host)?;
    let root = root(host)?;
    let input = data();
    let run = |choice| {
        let code = compile(&dir, &format!("id_{choice:?}"), &shader(choice)?)?;
        dispatch(host, &scene, &root, &code, &input)
    };
    let a = run(Choice::Original)?;
    let b = run(Choice::Guarded)?;
    let mut before = [0u32; 3];
    let mut after = [0u32; 3];
    let mut hits = [0u32; 3];
    let mut caps = [0u32; 3];
    for (i, ((lane, x), y)) in input.iter().zip(&a).zip(&b).enumerate() {
        let site = (lane[0] - 1) as usize;
        ensure!(
            x[0] == y[0] && x[2..] == y[2..],
            "near query mismatch row {i}: {x:x?} vs {y:x?}"
        );
        ensure!(y[1] <= x[1] && x[0] <= 6);
        ensure!(x[1] == x[0].min(lane[1].saturating_sub(1)), "cap row {i}");
        before[site] += x[1];
        after[site] += y[1];
        hits[site] += u32::from(x[2] == 1);
        caps[site] += u32::from(x[1] < x[0]);
    }
    println!("source reads {before:?} -> {after:?}, committed {hits:?}, capped {caps:?}");
    for s in 0..3 {
        ensure!(after[s] > 0 && after[s] < before[s] && hits[s] > 0 && caps[s] > 0);
    }
    for (choice, expected) in [
        (Choice::Missing9, [true, true, false]),
        (Choice::Missing11, [false, true, true]),
        (Choice::LateCap, [true, true, true]),
    ] {
        let wrong = run(choice)?;
        let mut diffs = [0usize; 3];
        for ((lane, x), y) in input.iter().zip(&a).zip(&wrong) {
            if x[0] != y[0] || x[2..] != y[2..] {
                diffs[(lane[0] - 1) as usize] += 1;
            }
        }
        println!("{choice:?}: {diffs:?} different rows");
        ensure!(diffs.map(|n| n > 0) == expected);
    }
    Ok(())
}
