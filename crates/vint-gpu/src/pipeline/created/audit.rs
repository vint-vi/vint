//! Offline, in its own test process. No replacements, disk cache
//! writes or title. A validation pass is not a rendering test.
use super::{SHADERS_FILE, visit_shaders};
use crate::pipeline::BindingDigest;
use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use vint_shader::emit::{self, validator::Validator};

#[test]
#[ignore = "private indoor history, Windows SDK, isolated test process"]
fn native_lighting_inputs() {
    indoor_host();
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let mut sdk = Validator::load(Validator::default_path().as_deref()).unwrap();
    let read = visit_shaders(&data, |hash, input| {
        let id = hash.to_hex();
        if !matches!(
            &id[..16],
            "39f0e9aeb156a61c" | "2dc364df5d3278b8" | "940c2635dc1312f4"
        ) || !seen.insert(hash.to_hex())
        {
            return;
        }
        let mut shader = emit::translate(input).unwrap();
        let mut code = std::mem::take(&mut shader.dxil);
        let mode = if &id[..16] == "39f0e9aeb156a61c" {
            emit::LightingKernel::Probe
        } else {
            emit::LightingKernel::Gather
        };
        let mut alt = emit::lighting_kernel(input, mode).unwrap();
        let mut native = std::mem::take(&mut alt.dxil);
        eprintln!(
            "source={id} dxil={} bindings={} native={} bindings={}",
            blake3::hash(&code),
            shader.binding_digest(),
            blake3::hash(&native),
            alt.binding_digest()
        );
        let placed = if mode == emit::LightingKernel::Probe {
            let mut placed = emit::lighting_kernel_placed(input, mode).unwrap();
            let mut binary = std::mem::take(&mut placed.dxil);
            eprintln!(
                "placed={} bytes={} baseline_bytes={}",
                blake3::hash(&binary),
                binary.len(),
                native.len()
            );
            assert_eq!(shader, placed);
            assert_ne!(binary, native);
            sdk.validate(&mut binary).unwrap();
            Some(binary)
        } else {
            None
        };
        assert_eq!(shader, alt);
        assert!(shader.user_data.iter().any(|w| {
            w.root == vint_shader::RootType::Other(emit::USER_GROUP_BASE) && w.index == 6
        }));
        crate::native_pass::check_pair(&id, &code, &native, placed.as_deref());
        if let Some(placed) = placed.as_deref()
            && let Some(dir) = std::env::var_os("VINT_NATIVE_PROBE_DIR")
        {
            crate::native_pass::compare_placement(
                &PathBuf::from(dir),
                blake3::hash(&code).to_hex().as_str(),
                &shader.user_data,
                &native,
                placed,
            )
            .unwrap();
        }
        // check_pair distinguishes ordinary inputs from the pre-specialised pair.
        assert_eq!(emit::translate(input).unwrap().dxil, code);
        sdk.validate(&mut native).unwrap();
        sdk.validate(&mut code).unwrap();
    });
    assert_eq!(read, data.len() as u64);
    assert_eq!(seen.len(), 3);
}

#[test]
#[ignore = "private indoor history, Windows SDK, isolated test process"]
fn native_light_record_inputs() {
    indoor_host();
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    vint_core::ensure_outside_repo(&from).unwrap();
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let mut changed = 0;
    let mut sdk = Validator::load(Validator::default_path().as_deref()).unwrap();
    let read = visit_shaders(&data, |hash, input| {
        let hex = hash.to_hex();
        let id = &hex[..16];
        if !matches!(
            id,
            "48e74d16cbfa45e3" | "21e71a8255a23fba" | "e3bcc5316b65b7b0"
        ) || !seen.insert(hex.clone())
        {
            return;
        }
        let mut original = emit::translate(input).unwrap();
        let short = u64::from_str_radix(id, 16).unwrap();
        let Some(alt) = emit::with_light_records(short, || emit::translate(input)) else {
            eprintln!("unmatched material: {id}");
            return;
        };
        let mut alt = alt.unwrap();
        assert_eq!(emit::translate(input).unwrap(), original);
        let mut before = std::mem::take(&mut original.dxil);
        let mut after = std::mem::take(&mut alt.dxil);
        assert_ne!(before, after);
        assert_eq!(original, alt);
        eprintln!(
            "material={id} control={} bytes={} decoded={} bytes={} bindings={}",
            blake3::hash(&before),
            before.len(),
            blake3::hash(&after),
            after.len(),
            alt.binding_digest()
        );
        if let Some(to) = std::env::var_os("VINT_NATIVE_MATERIAL_CANDIDATE_DIR") {
            // Optional, private inputs for the device replay. Keep the on-disk
            // identity identical to the bytecode passed to CreateGraphicsPSO.
            let dir = PathBuf::from(to);
            vint_core::ensure_outside_repo(&dir).unwrap();
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(format!("{id}.ps.dxil"));
            vint_core::ensure_outside_repo(&path).unwrap();
            std::fs::File::create_new(path)
                .unwrap()
                .write_all(&after)
                .unwrap();
        }
        sdk.validate(&mut before).unwrap();
        sdk.validate(&mut after).unwrap();
        changed += 1;
    });
    assert_eq!(read, data.len() as u64);
    assert_eq!((seen.len(), changed), (3, 3));
}

#[test]
#[ignore = "private indoor history, Windows SDK, isolated test process"]
fn native_light_row_inputs() {
    check_light_rows(false);
}

#[test]
#[ignore = "private indoor history, Windows SDK, isolated test process"]
fn native_resolved_light_row_inputs() {
    check_light_rows(true);
}

fn check_light_rows(paired: bool) {
    use crate::native_pass::light_records::SOURCES;
    use vint_shader::{HwStage, RootType};

    indoor_host();
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    vint_core::ensure_outside_repo(&from).unwrap();
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let output = std::env::var_os("VINT_NATIVE_LIGHT_ROWS_CANDIDATE_DIR").map(PathBuf::from);
    if let Some(dir) = &output {
        vint_core::ensure_outside_repo(dir).unwrap();
        std::fs::create_dir_all(dir).unwrap();
    }
    let save = |file: String, bytes: &[u8]| {
        if let Some(dir) = &output {
            let path = dir.join(file);
            vint_core::ensure_outside_repo(&path).unwrap();
            std::fs::File::create_new(path)
                .unwrap()
                .write_all(bytes)
                .unwrap();
        }
    };
    let mut sdk = Validator::load(Validator::default_path().as_deref()).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let read = visit_shaders(&data, |hash, input| {
        let hex = hash.to_hex();
        if !SOURCES.contains(&hex.as_str()) || !seen.insert(hex.clone()) {
            return;
        }
        let id = &hex[..16];
        let short = u64::from_str_radix(id, 16).unwrap();
        let mut control = emit::translate(input).unwrap();
        let mut rows = emit::with_light_rows(short, || emit::translate(input))
            .unwrap_or_else(|| panic!("unmatched A[27] rows in {id}"))
            .unwrap();
        assert_eq!(
            emit::translate(input).unwrap(),
            control,
            "scope leaked in {id}"
        );
        let before = std::mem::take(&mut control.dxil);
        let after = std::mem::take(&mut rows.dxil);
        assert_ne!(before, after, "no coalescing in {id}");
        assert_eq!(rows, control, "changed bindings in {id}");
        assert_eq!(rows.stage, HwStage::Ps);
        assert_eq!(rows.user_data_dwords(), 12);
        for (index, slot) in [(8, 0), (9, 1)] {
            assert!(
                rows.user_data.contains(&emit::UserData {
                    index,
                    slot,
                    root: RootType::Table,
                    dword: 0
                }),
                "unexpected material layout in {id}"
            );
        }
        assert!(rows.root_srvs.contains(&emit::SLOT_TABLES));
        assert!(rows.root_srvs.contains(&emit::SLOT_SHIFTS));
        assert!(rows.root_uavs.is_empty());
        if paired {
            let resolved = |pair| {
                emit::with_resolved(short, &control.user_data, || {
                    if pair {
                        emit::with_light_rows(short, || emit::translate(input))
                    } else {
                        Some(emit::translate(input))
                    }
                })
                .unwrap_or_else(|| panic!("unmatched resolved table in {id}, rows={pair}"))
            };
            let (single, expected) = resolved(false);
            let (both, layout) = resolved(true);
            let mut single = single.unwrap().unwrap();
            let mut both = both.expect("missing light rows").unwrap();
            let code = std::mem::take(&mut both.dxil);
            let simple = std::mem::take(&mut single.dxil);
            let mut clean = emit::translate(input).unwrap();
            assert_eq!(std::mem::take(&mut clean.dxil), before);
            assert_eq!(clean, control);
            assert_eq!(single, control);
            assert_eq!(both, control);
            assert_ne!(code, simple);
            assert_ne!(code, after);
            assert_ne!(code, before);
            assert_eq!(layout, expected, "changed t253 layout in {id}");
            // Use exactly the two nested translation scopes selected in
            // resolved::Pass::prepare. The same packet must serve either
            // PSO without inspecting or decoding the light payload.
            let direct = |pair| {
                emit::with_resolved_origins(short, &control.user_data, || {
                    if pair {
                        emit::with_light_rows(short, || emit::translate(input))
                    } else {
                        Some(emit::translate(input))
                    }
                })
                .unwrap_or_else(|| panic!("missing origin layout in {id}, rows={pair}"))
            };
            let (mut bank, map, extra) =
                emit::with_resolved_cbv(short, &control.user_data, false, || {
                    emit::with_light_rows(short, || emit::translate(input))?.ok()
                })
                .unwrap_or_else(|| panic!("missing grouped constant packet for {id}"));
            let cbv = std::mem::take(&mut bank.dxil);
            assert_eq!(bank.root_cbvs.pop(), Some(emit::RESOLVED_CBV));
            assert_eq!(bank, control);
            assert_eq!(map, layout);
            assert!(extra.is_empty());
            assert_ne!(cbv, code);
            assert_ne!(cbv, before);
            sdk.validate(&mut cbv.clone())
                .unwrap_or_else(|e| panic!("grouped packet {id}: {e}"));
            save(format!("{id}.bank-rows.ps.dxil"), &cbv);
            audit_constant_views(id, "ps", input, &control, &map, true, &mut sdk, &save);
            eprintln!(
                "bank-rows={id} digest={} bytes={}",
                blake3::hash(&cbv),
                cbv.len()
            );
            let (only, plain_map, origins) = direct(false);
            let (together, row_map, extra) = direct(true);
            assert_eq!(layout, plain_map, "changed plain t253 table in {id}");
            assert_eq!(layout, row_map, "changed row t253 table in {id}");
            assert_eq!(extra, origins, "changed constant origin pairs in {id}");
            assert!(
                !origins.is_empty(),
                "no host-decoded constant origins in {id}"
            );
            let mut only = only.unwrap().unwrap();
            let mut together = together.expect("missing grouped origin loads").unwrap();
            let plain_origin = std::mem::take(&mut only.dxil);
            let grouped_origin = std::mem::take(&mut together.dxil);
            assert_eq!(only, control);
            assert_eq!(together, control);
            assert_ne!(plain_origin, grouped_origin);
            for (suffix, bytes) in [("origin", &plain_origin), ("origin-rows", &grouped_origin)] {
                assert!(
                    ![&before, &after, &simple, &code].contains(&bytes),
                    "reused old shader {id} {suffix}"
                );
                sdk.validate(&mut bytes.clone())
                    .unwrap_or_else(|e| panic!("{id} {suffix}: {e}"));
                save(format!("{id}.{suffix}.ps.dxil"), bytes);
            }
            let mut clean = emit::translate(input).unwrap();
            assert_eq!(std::mem::take(&mut clean.dxil), before);
            assert_eq!(clean, control);
            let mut pairs = b"index\tinline_slot\tlimit\n".to_vec();
            for o in &origins {
                assert!(layout.iter().any(|w| w.index == o.index && !w.needs_bias));
                assert_eq!(o.inline_slot, emit::heap_view_slot());
                assert_eq!(o.limit, emit::view_heap_limit());
                writeln!(pairs, "{}\t{}\t{}", o.index, o.inline_slot, o.limit).unwrap();
            }
            save(format!("{id}.origin.ps.tsv"), &pairs);
            eprintln!(
                "origin_light_rows={id} origin={} paired={} pairs={} map={}",
                blake3::hash(&plain_origin),
                blake3::hash(&grouped_origin),
                origins.len(),
                blake3::hash(&pairs)
            );
            assert!(
                layout
                    .iter()
                    .any(|w| w.slot == 0 && w.dword == 27 * 8 && w.needs_bias)
            );
            let mut map = b"index\tslot\tdword\tneeds_bias\tuser\n".to_vec();
            let mut index = 0;
            let mut last = None;
            for word in layout {
                let key = (word.slot, word.dword);
                assert_eq!(word.index, index);
                assert!(last.is_none_or(|prev| prev < key));
                assert!(word.slot <= 1 && word.dword % 8 == 0);
                let bias = u32::from(word.needs_bias);
                let user = 8 + word.slot;
                writeln!(
                    map,
                    "{index}\t{}\t{}\t{bias}\t{user}",
                    word.slot, word.dword
                )
                .unwrap();
                last = Some(key);
                index += 1 + bias;
            }
            assert!((1..=192).contains(&index));
            assert!(index as usize + 2 * origins.len() <= 192);
            sdk.validate(&mut code.clone())
                .unwrap_or_else(|e| panic!("resolved light rows {id}: {e}"));
            save(format!("{id}.resolved.ps.dxil"), &code);
            save(format!("{id}.resolved.ps.tsv"), &map);
            eprintln!(
                "resolved_light_rows={id} control={} rows={} resolved={} paired={} bytes={} map={}",
                blake3::hash(&before),
                blake3::hash(&after),
                blake3::hash(&simple),
                blake3::hash(&code),
                code.len(),
                blake3::hash(&map)
            );
            return;
        }
        for (suffix, code) in [(".control", &before), ("", &after)] {
            // The SDK signs in place. Replay exactly the bytes supplied to
            // D3D12, keeping the validator's signature out of the fixture.
            sdk.validate(&mut code.clone())
                .unwrap_or_else(|e| panic!("light rows {id}{suffix}: {e}"));
            save(format!("{id}{suffix}.ps.dxil"), code);
        }
        eprintln!(
            "light_rows={id} control={} bytes={} rows={} bytes={} bindings={}",
            blake3::hash(&before),
            before.len(),
            blake3::hash(&after),
            after.len(),
            rows.binding_digest()
        );
    });
    assert_eq!(read, data.len() as u64);
    assert_eq!(seen.len(), SOURCES.len());
}

#[test]
#[ignore = "private indoor history, Windows SDK, isolated test process"]
fn native_resolved_inputs() {
    use vint_shader::{HwStage, RootType};

    const PIXEL: [&str; 6] = [
        "48e74d16cbfa45e3",
        "21e71a8255a23fba",
        "e3bcc5316b65b7b0",
        "a944b2f732760372",
        "1702071f810bed34",
        "1cd9bc634417a981",
    ];
    const COMPUTE: [&str; 8] = [
        "87df99711607dd60",
        "915ed81ea580a276",
        "5cf00dc39042edaf",
        "39f0e9aeb156a61c",
        "2dc364df5d3278b8",
        "8cb27ccf2d50c606",
        "f22a76fcb967ee59",
        "660814153af43185",
    ];

    indoor_host();
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    vint_core::ensure_outside_repo(&from).unwrap();
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let output = std::env::var_os("VINT_NATIVE_RESOLVED_CANDIDATE_DIR").map(PathBuf::from);
    if let Some(dir) = &output {
        vint_core::ensure_outside_repo(dir).unwrap();
        std::fs::create_dir_all(dir).unwrap();
    }
    // Export exactly the bytes passed to CreatePipelineState. SDK signing
    // changes the container, so the validator receives a separate copy.
    let save = |name: String, bytes: &[u8]| {
        if let Some(dir) = &output {
            let path = dir.join(name);
            vint_core::ensure_outside_repo(&path).unwrap();
            std::fs::File::create_new(path)
                .unwrap()
                .write_all(bytes)
                .unwrap();
        }
    };
    let mut seen = std::collections::BTreeSet::new();
    let (mut ps, mut cs, mut paired) = (0, 0, 0);
    let mut direct = 0;
    let mut sdk = Validator::load(Validator::default_path().as_deref()).unwrap();
    let read = visit_shaders(&data, |hash, input| {
        let hex = hash.to_hex();
        let id = &hex[..16];
        let pixel = PIXEL.contains(&id);
        if (!pixel && !COMPUTE.contains(&id)) || !seen.insert(hex.clone()) {
            return;
        }
        let stage = if pixel { "ps" } else { "cs" };
        let short = u64::from_str_radix(id, 16).unwrap();
        let mut control = emit::translate(input).unwrap();
        let before = std::mem::take(&mut control.dxil);
        assert_eq!(control.stage, if pixel { HwStage::Ps } else { HwStage::Cs });
        sdk.validate(&mut before.clone())
            .unwrap_or_else(|e| panic!("control {id}: {e}"));
        save(format!("{id}.control.{stage}.dxil"), &before);
        eprintln!(
            "source={hex} control={} bytes={} bindings={}",
            blake3::hash(&before),
            before.len(),
            control.binding_digest(),
        );
        for combined in [false, true] {
            if combined && !PIXEL[..3].contains(&id) {
                continue;
            }
            let candidate = emit::with_resolved(short, &control.user_data, || {
                if combined {
                    emit::with_light_records(short, || emit::translate(input))
                } else {
                    Some(emit::translate(input))
                }
            });
            // Check scope restoration after both a hit and a failed proof.
            let mut again = emit::translate(input).unwrap();
            assert_eq!(std::mem::take(&mut again.dxil), before);
            assert_eq!(again, control);
            let Some((Some(alt), layout)) = candidate else {
                eprintln!("resolved={id} combined={combined} miss");
                continue;
            };
            let mut alt = alt.unwrap();
            let code = std::mem::take(&mut alt.dxil);
            assert_ne!(before, code, "{id}");
            assert_eq!(control, alt, "{id}");
            assert!(alt.root_srvs.contains(&emit::SLOT_TABLES));
            assert!(alt.root_srvs.contains(&emit::SLOT_SHIFTS));
            let mut distinct = std::collections::BTreeSet::new();
            let mut count = 0u32;
            let mut rows = b"index\tslot\tdword\tneeds_bias\tuser\n".to_vec();
            for word in &layout {
                assert_eq!(word.index, count);
                assert_eq!(word.dword % 8, 0);
                assert!(distinct.insert((word.slot, word.dword)));
                let mut users = alt
                    .user_data
                    .iter()
                    .filter(|u| u.root == RootType::Table && u.slot == word.slot && u.dword == 0);
                let user = users.next().unwrap().index;
                assert!(users.next().is_none());
                let bias = u32::from(word.needs_bias);
                writeln!(
                    rows,
                    "{}\t{}\t{}\t{bias}\t{user}",
                    word.index, word.slot, word.dword
                )
                .unwrap();
                count += 1 + bias;
            }
            let biases = count as usize - layout.len();
            assert!(biases > 0 && count <= 508);
            sdk.validate(&mut code.clone())
                .unwrap_or_else(|e| panic!("resolved {id} combined={combined}: {e}"));
            let suffix = if combined { ".combined" } else { "" };
            save(format!("{id}{suffix}.{stage}.dxil"), &code);
            save(format!("{id}{suffix}.{stage}.tsv"), &rows);
            if id == "5cf00dc39042edaf" && std::env::var_os("VINT_NATIVE_CHECKER_ROWS").is_some_and(|v| v=="1"){
                let (alt, map)=emit::with_checker_rows(||emit::with_resolved(short,&control.user_data,||emit::translate(input))).expect("grouped checker proof").unwrap();
                let mut alt=alt.unwrap();
                let checker=std::mem::take(&mut alt.dxil);
                assert_eq!(alt,control);
                assert_eq!(map,layout);
                assert_ne!(checker,code);
                sdk.validate(&mut checker.clone()).expect("grouped checker SDK validation");
                eprintln!("checker rows shader={id} digest={}",blake3::hash(&checker));
                save(format!("{id}.checker.cs.dxil"), &checker);
            }
            if !combined {
                let (mut bank, map, extra) =
                    emit::with_resolved_cbv(short, &control.user_data, false, || {
                        emit::translate(input).ok()
                    })
                    .unwrap_or_else(|| panic!("missing constant packet for {id}"));
                let cbv = std::mem::take(&mut bank.dxil);
                assert_eq!(bank.root_cbvs.pop(), Some(emit::RESOLVED_CBV));
                assert_eq!(bank, control);
                assert_eq!(map, layout);
                assert!(extra.is_empty());
                assert_ne!(cbv, code);
                assert_ne!(cbv, before);
                sdk.validate(&mut cbv.clone())
                    .unwrap_or_else(|e| panic!("packet {id}: {e}"));
                save(format!("{id}.bank.{stage}.dxil"), &cbv);
                audit_constant_views(id, stage, input, &control, &map, false, &mut sdk, &save);
                eprintln!(
                    "bank={id} digest={} bytes={}",
                    blake3::hash(&cbv),
                    cbv.len()
                );
                let (candidate, original_words, origins) =
                    emit::with_resolved_origins(short, &control.user_data, || {
                        emit::translate(input)
                    })
                    .expect("resolved companion declined identical table map");
                let mut candidate = candidate.unwrap();
                let bytes = std::mem::take(&mut candidate.dxil);
                assert_eq!(candidate, control);
                assert_eq!(original_words, layout);
                let size = count as usize + 2 * origins.len();
                let mut pairs = b"index\tinline_slot\tlimit\n".to_vec();
                for origin in &origins {
                    assert!(
                        layout
                            .iter()
                            .any(|w| w.index == origin.index && !w.needs_bias)
                    );
                    assert_eq!(origin.inline_slot, emit::heap_view_slot());
                    assert_eq!(origin.limit, emit::view_heap_limit());
                    writeln!(
                        pairs,
                        "{}\t{}\t{}",
                        origin.index, origin.inline_slot, origin.limit
                    )
                    .unwrap();
                }
                assert_eq!(origins.is_empty(), bytes == code);
                sdk.validate(&mut bytes.clone())
                    .unwrap_or_else(|e| panic!("resolved origins {id}: {e}"));
                if !origins.is_empty() && size <= 192 {
                    direct += 1;
                }
                save(format!("{id}.origin.{stage}.dxil"), &bytes);
                save(format!("{id}.origin.{stage}.tsv"), &pairs);
                eprintln!(
                    "origin={id} code={} bytes={} pairs={} dwords={size} map={}",
                    blake3::hash(&bytes),
                    bytes.len(),
                    origins.len(),
                    blake3::hash(&pairs)
                );
            }
            eprintln!(
                "resolved={id} combined={combined} code={} bytes={} entries={} biases={biases} dwords={count} layout={}",
                blake3::hash(&code),
                code.len(),
                layout.len(),
                blake3::hash(&rows),
            );
            if combined {
                paired += 1;
            } else if pixel {
                ps += 1;
            } else {
                cs += 1;
            }
        }
    });
    assert_eq!(read, data.len() as u64);
    assert_eq!(seen.len(), PIXEL.len() + COMPUTE.len());
    eprintln!(
        "resolved checked={} ps={ps}/6 cs={cs}/8 combined={paired}/3 origins={direct}/14",
        seen.len()
    );
    // A different tune can legitimately decline individual programs.
    // Exercise at least one complete path for each shader stage.
    assert!(ps > 0 && cs > 0);
}

/// Same translator configuration as the RX 9070 XT indoor comparison.
pub(in crate::pipeline) fn indoor_host() {
    crate::descriptor::translate_as_host(999_999);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna2(false);
}

fn check(input: &[u8], validator: &mut Validator, describe: bool) -> String {
    let mut shader = match emit::translate(input) {
        Ok(shader) => shader,
        Err(e) => {
            let reason = match e {
                vint_shader::ShaderError::Unsupported { .. } => "unsupported",
                _ => "decode-error",
            };
            return format!("-\t0\t-\t-\t{reason}");
        }
    };
    if describe {
        // Record the identity before detaching DXIL. Native companions guard
        // both code and all binding metadata as a single translation.
        let source = blake3::hash(input);
        eprintln!(
            "source={source} translation={} words={:?} views={:?} reads={:?} half={:?}",
            shader.translation_digest(),
            shader.user_data,
            shader.slot_views,
            shader.constant_reads,
            shader.half_views
        );
    }
    let mut code = std::mem::take(&mut shader.dxil);
    let digest = blake3::hash(&code);
    let bindings = shader.binding_digest();
    let bytes = code.len();
    // The SDK validator signs its input in place. Fingerprint the actual
    // translation above and validate the detached bytecode only.
    let status = if validator.validate(&mut code).is_ok() {
        "valid"
    } else {
        "invalid"
    };
    format!(
        "{:?}\t{bytes}\t{digest}\t{bindings}\t{status}",
        shader.stage
    )
}

#[test]
#[ignore = "VINT_LIST_BENCH_DIR, VINT_SHADER_AUDIT_PATH, Windows SDK, isolated test process"]
fn audit_recorded_shaders() {
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").expect("private history"));
    let to = PathBuf::from(std::env::var_os("VINT_SHADER_AUDIT_PATH").expect("new private TSV"));
    vint_core::ensure_outside_repo(&to).unwrap();
    assert!(!to.exists(), "select a fresh output file");
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let mut stages = BTreeMap::new();
    let mut count = 0;
    let read = visit_shaders(&data, |hash, input| {
        count += 1;
        let id = hash.to_hex()[..16].to_string();
        if let Some(old) = stages.insert(id, input) {
            assert_eq!(blake3::hash(old), hash, "ambiguous logged shader id");
        }
    });
    assert!(
        !stages.is_empty() && read == data.len() as u64,
        "empty or incomplete history"
    );
    indoor_host();
    let dll = Validator::default_path();
    // A focused replay should never silently lose a requested program.
    if let Some(ids) = std::env::var_os("VINT_SHADER_AUDIT_IDS") {
        let ids = ids.to_str().expect("expected comma-separated shader ids");
        let mut selected = BTreeMap::new();
        for id in ids.split(',') {
            let id = id.trim().to_ascii_lowercase();
            let input = stages
                .remove(&id)
                .unwrap_or_else(|| panic!("missing or duplicate audit id {id:?}"));
            selected.insert(id, input);
        }
        stages = selected;
    }
    let describe = std::env::var_os("VINT_SHADER_AUDIT_IDS").is_some()
        && std::env::var("VINT_NATIVE_AUDIT").as_deref() == Ok("1");
    let jobs: Vec<_> = stages.into_iter().collect();
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(12);
    let next = AtomicUsize::new(0);
    let mut rows = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut sdk = Validator::load(dll.as_deref()).unwrap();
                    let mut local = Vec::new();
                    while let Some((id, input)) = jobs.get(next.fetch_add(1, Relaxed)) {
                        local.push((id, check(input, &mut sdk, describe)));
                    }
                    local
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect::<Vec<_>>()
    });
    rows.sort_unstable_by_key(|r| r.0);
    let mut totals = BTreeMap::new();
    let mut file = BufWriter::new(std::fs::File::create_new(to).unwrap());
    writeln!(file, "shader\tstage\tbytes\tdxil\tbindings\tstatus").unwrap();
    for (id, row) in &rows {
        *totals
            .entry(row.rsplit('\t').next().unwrap())
            .or_insert(0usize) += 1;
        writeln!(file, "{id}\t{row}").unwrap();
    }
    file.flush().unwrap();
    eprintln!(
        "containers={count} unique={} options={} {totals:?}",
        rows.len(),
        emit::shader_opt()
    );
}

/// Emit a single signed shader for an offline compiler comparison.
/// Pair with a captured root signature only if the binding digests agree.
#[test]
#[ignore = "private indoor history, VINT_AUDIT_DXIL export, Windows SDK"]
fn audit_deferred_level() {
    indoor_host();
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    let to = PathBuf::from(std::env::var_os("VINT_AUDIT_DXIL").unwrap());
    vint_core::ensure_outside_repo(&to).unwrap();
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let mut seen = false;
    let n = visit_shaders(&data, |hash, input| {
        if seen || !hash.to_hex().starts_with("577248728544d74b") {
            return;
        }
        seen = true;
        let host = emit::translate(input).unwrap();
        let mut trial = crate::native_pass::deferred::variant(input, &host).expect("deferred plan");
        assert_eq!(emit::translate(input).unwrap(), host);
        validator.validate(&mut trial).unwrap();
        std::fs::File::create_new(&to)
            .unwrap()
            .write_all(&trial)
            .unwrap();
        eprintln!(
            "deferred control={} companion={} bytes={}",
            blake3::hash(&host.dxil),
            blake3::hash(&trial),
            trial.len()
        );
    });
    assert!(seen && n == data.len() as u64);
}

#[test]
#[ignore = "private history, VINT_AUDIT_COMPUTE id and fresh VINT_AUDIT_DXIL path"]
fn audit_compute_variant() {
    audit_variant("VINT_AUDIT_COMPUTE", vint_shader::HwStage::Cs);
}

#[test]
#[ignore = "private mesh history, Windows SDK, isolated process"]
fn native_mesh_constant_inputs() {
    use crate::native_pass::mesh_constants::{REPLAYS, SOURCES, translate};
    indoor_host();
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let output = std::env::var_os("VINT_NATIVE_MESH_CONSTANT_DIR").map(PathBuf::from);
    if let Some(dir) = &output {
        vint_core::ensure_outside_repo(dir).unwrap();
        std::fs::create_dir_all(dir).unwrap();
    }
    let mut sdk = Validator::load(Validator::default_path().as_deref()).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let n = visit_shaders(&data, |hash, input| {
        let hex = hash.to_hex();
        if !(SOURCES.contains(&hex.as_str()) || REPLAYS.contains(&hex.as_str()))
            || !seen.insert(hex.clone())
        {
            return;
        }
        let id = &hex[..16];
        let mut control = emit::translate(input).unwrap();
        let (mut candidate, word, view, sites) = translate(input, &hex, &control)
            .unwrap_or_else(|| panic!("unmatched mesh constants {id}"));
        eprintln!(
            "{id} {sites} reads {word:?} {view:?} {} {}",
            blake3::hash(&control.dxil),
            blake3::hash(&candidate),
        );
        // A private request must never change the original translation.
        assert!(
            emit::translate(input).unwrap() == control,
            "changed original {id}"
        );
        let replay = REPLAYS.contains(&hex.as_str());
        let (slot, index, entry, end) = if replay {
            (1, 9, 4, 128)
        } else if matches!(id, "9b330a4c15bc3e97" | "ff2afa5e9a460ff0") {
            (0, 8, 17, 640)
        } else {
            (0, 8, 28, 1320)
        };
        assert_eq!((word.slot, word.dword, view.end), (slot, entry * 8, end));
        assert_eq!(
            view.origin,
            emit::ResolvedOrigin {
                index: 0,
                inline_slot: 606_783,
                limit: 999_999,
            }
        );
        assert!(control.user_data.contains(&emit::UserData {
            slot,
            index,
            dword: 0,
            root: vint_shader::RootType::Table,
        }));
        assert!(sites >= if replay { 20 } else { 120 });
        for (mode, bytes) in [(0, &mut control.dxil), (5, &mut candidate)] {
            sdk.validate(bytes).unwrap();
            eprintln!("{id}.{mode} signed {}", blake3::hash(bytes));
            if let Some(dir) = &output {
                let path = dir.join(format!("{id}.{mode}.dxil"));
                vint_core::ensure_outside_repo(&path).unwrap();
                std::fs::File::create_new(path)
                    .unwrap()
                    .write_all(bytes)
                    .unwrap();
            }
        }
    });
    assert_eq!(n, data.len() as u64);
    assert_eq!(seen.len(), SOURCES.len() + REPLAYS.len());
}

#[test]
#[ignore = "private mesh history, AMD D3D12 device and isolated process"]
fn native_mesh_constant_pipelines() {
    use crate::native_pass::mesh_constants::{Entry, SOURCES, enabled};
    use crate::pipeline::host::HostPipeline;

    // Exercise the real graphics state, mesh + pixel linkage, root budget,
    // companion choice and paired PSOs. Do not run a production program
    // against guessed resources or populate the trained cache.
    assert!(crate::pipeline::blobs::dir().is_none());
    assert!(std::env::var_os("VINT_SHADER_SAVE").is_none());
    crate::shader_replace::open().expect("set VINT_SHADER_REPLACE to the built replacements");
    let host = crate::host::host().expect("D3D12 hardware");
    assert!(host.is_amd() && host.mesh_shaders());
    indoor_host();
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let mut stored = super::ListedShaders::new(&data);
    let recipes = std::fs::read(from.join(super::FILE)).unwrap();
    let (list, end) = super::parse(&recipes);
    assert_eq!(end, recipes.len() as u64);
    let mut seen = [0usize; SOURCES.len()];
    let mut pixel = 0;
    let mut biased = 0;
    for recipe in list {
        let Some((_, id)) = recipe.shaders.iter().find(|(stage, _)| *stage == "mesh") else {
            continue;
        };
        let Some(i) = SOURCES.iter().position(|source| &source[..16] == id) else {
            continue;
        };
        let stages: Vec<_> = recipe
            .shaders
            .iter()
            .map(|(stage, hash)| stored.resolve(stage, hash).expect("stored shader"))
            .collect();
        let graphics = recipe.graphics().expect("recorded graphics state");
        let p = HostPipeline::new(&stages, Some(&graphics), false)
            .unwrap_or_else(|| panic!("failed graphics pipeline {id}: {:?}", host.log_messages()));
        assert!(p.mesh && !p.compute);
        assert_eq!(
            p.mesh_constants.is_some(),
            enabled(),
            "companion selection {id}"
        );
        if let Some(pass) = p.mesh_constants.as_deref() {
            let stage = &p.stages[0];
            let (user, count) = stage.user_data.unwrap();
            assert_eq!(pass.user, user);
            assert!(stage.root_srvs.contains(&(emit::SLOT_TABLES, pass.lists)));
            assert!(stage.root_srvs.contains(&(emit::SLOT_SHIFTS, pass.shifts)));
            // These are mock addresses, never submitted. Check the actual
            // per-program proof against an exactly sized and a short view.
            let bytes = match pass.word.dword {
                136 => 640,
                224 => 1320,
                other => panic!("unexpected mesh constant dword {other}"),
            };
            let mut words = vec![0; count as usize];
            words[8] = 1024;
            for (word, slot, offset) in [(606_788, 606_788, 0), (0x8000_0002, 606_783, 32)] {
                let entry = Entry::capture(0x1234, &[(0, 1024)], 0, word).unwrap();
                let bind = |table, len, shift| {
                    pass.bind(&words, table, entry, |index| {
                        (index == slot).then_some((0x2000, len, shift))
                    })
                    .ok()
                };
                let span = offset + bytes;
                assert_eq!(bind(0x1234, span, 0), Some(0x2000 + offset));
                assert_eq!(bind(0x1234, span - 4, 0), None);
                assert_eq!(bind(0x1234, span, 4), None);
                assert_eq!(bind(0x1235, span, 0), None);
            }
        }
        if let Some(error) = host.log_messages() {
            panic!("D3D12 error creating mesh {id}: {error}");
        }
        seen[i] += 1;
        pixel += usize::from(stages.iter().any(|s| s.stage == "pixel"));
        biased += usize::from(p.depth_bias.is_some());
    }
    assert!(seen.iter().all(|&count| count != 0), "{seen:?}");
    let total: usize = seen.iter().sum();
    assert!(pixel > 0 && pixel < total);
    eprintln!(
        "mesh constants enabled={} {seen:?}, {total} PSO recipes, {pixel} pixel, {biased} dynamic bias",
        enabled()
    );
}

#[test]
#[ignore = "private history, VINT_AUDIT_MESH id and fresh VINT_AUDIT_DXIL path"]
fn audit_mesh_variant() {
    audit_variant("VINT_AUDIT_MESH", vint_shader::HwStage::Ms);
}

#[test]
#[ignore = "private history, VINT_AUDIT_PIXEL id and fresh VINT_AUDIT_DXIL path"]
fn audit_pixel_variant() {
    audit_variant("VINT_AUDIT_PIXEL", vint_shader::HwStage::Ps);
}

#[test]
#[ignore = "private history, VINT_AUDIT_VERTEX id and fresh VINT_AUDIT_DXIL path"]
fn audit_vertex_variant() {
    audit_variant("VINT_AUDIT_VERTEX", vint_shader::HwStage::Vs);
}

fn audit_variant(setting: &str, stage: vint_shader::HwStage) {
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    let to = PathBuf::from(std::env::var_os("VINT_AUDIT_DXIL").unwrap());
    let id = std::env::var(setting).unwrap();
    vint_core::ensure_outside_repo(&to).unwrap();
    assert_eq!(id.len(), 16);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let mut found = None;
    let read = visit_shaders(&data, |hash, input| {
        if hash.to_hex()[..16].eq_ignore_ascii_case(&id) {
            if let Some((prev, _)) = found {
                assert_eq!(hash, prev);
            }
            found = Some((hash, input));
        }
    });
    assert_eq!(read, data.len() as u64);
    indoor_host();
    let mut shader = emit::translate(found.expect("shader missing from history").1).unwrap();
    assert_eq!(shader.stage, stage);
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    let mut code = std::mem::take(&mut shader.dxil);
    let bindings = shader.binding_digest();
    let digest = blake3::hash(&code);
    validator.validate(&mut code).unwrap();
    std::fs::File::create_new(to)
        .unwrap()
        .write_all(&code)
        .unwrap();
    eprintln!(
        "shader={id} dxil={digest} bindings={bindings} bytes={}",
        code.len()
    );
}

/// Recover labels offline without changing the executable or trace keys.
fn shader_labels(data: &[u8]) -> BTreeMap<String, &str> {
    let mut all = BTreeMap::new();
    let read = visit_shaders(data, |hash, container| {
        let id = hash.to_hex()[..16].to_string();
        let name = crate::pipeline::make::entry_name(container);
        if let Some((other, _)) = all.insert(id, (hash, name)) {
            assert_eq!(other, hash, "ambiguous logged shader id");
        }
    });
    assert!(
        !all.is_empty() && read == data.len() as u64,
        "empty or incomplete history"
    );
    all.into_iter()
        .filter_map(|(id, (_, name))| Some((id, name?)))
        .collect()
}

#[test]
fn label_export_uses_log_ids_and_skips_unnamed_programs() {
    let named = b"\0MS_Test_aaaaaaaa_Wrapped\0";
    let mut bytes = super::SHADERS_TAG.to_vec();
    for data in [named.as_slice(), b"unknown", named] {
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
    }
    let labels = shader_labels(&bytes);
    assert_eq!(labels.len(), 1);
    assert_eq!(
        labels[&blake3::hash(named).to_hex()[..16]],
        "MS_Test_aaaaaaaa_Wrapped"
    );
}

#[test]
#[ignore = "private pipeline history and fresh VINT_SHADER_NAMES path"]
fn export_shader_labels() {
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    let to = PathBuf::from(std::env::var_os("VINT_SHADER_NAMES").unwrap());
    vint_core::ensure_outside_repo(&to).unwrap();
    let bytes = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let labels = shader_labels(&bytes);
    assert!(!labels.is_empty(), "no named shaders");
    let mut out = BufWriter::new(std::fs::File::create_new(to).unwrap());
    for (id, name) in labels {
        writeln!(out, "{id}\t{name}").unwrap();
    }
    out.flush().unwrap();
}

#[test]
#[ignore = "private indoor shader history and Windows SDK, isolated process"]
fn native_direct_inputs() {
    indoor_host();
    let from = PathBuf::from(std::env::var_os("VINT_LIST_BENCH_DIR").unwrap());
    let data = std::fs::read(from.join(SHADERS_FILE)).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let mut sdk = Validator::load(Validator::default_path().as_deref()).unwrap();
    let read = visit_shaders(&data, |hash, input| {
        let id = hash.to_hex();
        if !matches!(
            &id[..16],
            "34fb51b8a0312e82"
                | "f0c91b4d2578f5bf"
                | "fd46520032208bed"
                | "3d002bca51069e01"
                | "f753697c1c03772b"
                | "8cb27ccf2d50c606"
                | "982f3cccd5c04294"
                | "117143a278e9a631"
                | "488b12f581b37bfc"
        ) || !seen.insert(hash.to_hex())
        {
            return;
        }
        let mut shader = emit::translate(input).unwrap();
        let mut native = crate::native_pass::check_direct(&id, &shader).to_vec();
        sdk.validate(&mut shader.dxil).unwrap();
        sdk.validate(&mut native).unwrap();
    });
    assert_eq!(read, data.len() as u64);
    assert_eq!(seen.len(), 9);
}

fn audit_constant_views(
    id: &str,
    stage: &str,
    input: &[u8],
    control: &emit::HostShader,
    expected: &[emit::ResolvedWord],
    paired: bool,
    sdk: &mut Validator,
    save: &impl Fn(String, &[u8]),
) {
    let short = u64::from_str_radix(id, 16).unwrap();
    let translate = |rows: bool| {
        emit::with_constant_views(short, &control.user_data, || {
            if rows {
                emit::with_light_rows(short, || emit::translate(input))?.ok()
            } else {
                emit::translate(input).ok()
            }
        })
    };
    let Some((mut shader, layout, views)) = translate(paired) else {
        assert!(
            stage == "cs" && !matches!(&id[..4], "87df" | "915e" | "5cf0"),
            "no constant reads proved in {id}"
        );
        return;
    };
    let kind = if paired { "payload-rows" } else { "payload" };
    let bytes = std::mem::take(&mut shader.dxil);
    assert_eq!(layout, expected);
    assert!(!views.is_empty() && views.len() <= emit::CONSTANT_VIEWS);
    if paired {
        let (single, alone, order) = translate(false).unwrap();
        assert_ne!(single.dxil, bytes);
        assert_eq!((alone, order), (layout.clone(), views.clone()));
    }
    assert_eq!(shader.root_cbvs.pop(), Some(emit::RESOLVED_CBV));
    for i in (0..views.len()).rev() {
        assert_eq!(shader.root_srvs.pop(), Some(emit::CONSTANT_SRV + i as u8));
    }
    assert_eq!(&shader, control);
    let mut units = Vec::new();
    for &v in &views {
        let origin = v.origin;
        assert!(
            layout
                .iter()
                .any(|w| w.index == origin.index && !w.needs_bias)
        );
        assert!(v.end > 0 && v.end % 4 == 0);
        for x in [origin.index, origin.inline_slot, origin.limit, v.end] {
            units.extend_from_slice(&x.to_le_bytes());
        }
    }
    sdk.validate(&mut bytes.clone())
        .unwrap_or_else(|e| panic!("{kind} {id}: {e}"));
    let key = blake3::Hasher::new()
        .update(&bytes)
        .update(&units)
        .finalize();
    eprintln!(
        "{kind}={id} digest={key} bytes={} ends={:?}",
        bytes.len(),
        views
            .iter()
            .map(|v| (v.origin.index, v.end))
            .collect::<Vec<_>>()
    );
    save(format!("{id}.{kind}.{stage}.dxil"), &bytes);
    save(format!("{id}.{kind}.{stage}.views"), &units);
}
