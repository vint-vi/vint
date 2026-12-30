use super::*;

mod ref_oracle;

#[test]
fn the_shipped_tables_parse() {
    assert!(Tables::builtin().is_ok());
}

fn tables() -> Vec<u8> {
    let mut t = Vec::new();
    for m in 0..MODELS {
        let g = m / 16;
        for b in 0..BUCKETS {
            let f: u16 = if b < g + 2 { 1 << (15 - g) } else { 0 };
            t.extend_from_slice(&f.to_le_bytes());
        }
    }
    t.extend((0..=255u8).map(|v| v & 0x77));
    t.extend(0..64u8);
    t.extend(0..=255u8);
    t.extend((0..64u8).map(|v| (v & 7) | (v >> 3) << 4));
    t.extend(0..64u8);
    for code in 0..512u16 {
        let ctrl: u16 = if code == 0 { 0x46 } else { 0 };
        t.extend_from_slice(&ctrl.to_le_bytes());
    }
    t.resize(TABLES_SIZE, 0);
    t
}

fn encode_fragment(
    t: &ref_oracle::RefTables,
    width: u8,
    shrink: u8,
    shape: u8,
    reset: bool,
    symbols: &[u8],
) -> Vec<u8> {
    let group = width - shrink;
    let model = usize::from(group * 16 + (shape & 15));
    let freqs = &t.freq[model];
    let starts = &t.start[model];
    let mut x = LOW;
    let mut bytes = Vec::new();
    for &s in symbols.iter().rev() {
        let (freq, start) = if s == 0 {
            (freqs[0] - 1, 1u32)
        } else {
            let k = (8 - s.leading_zeros()) as usize;
            let f = freqs[k];
            (f, starts[k] + (u32::from(s) - (1u32 << (k - 1))) * f)
        };
        while x >= (freq << 16) {
            bytes.push(x as u8);
            x >>= 8;
        }
        x = ((x / freq) << 16) + x % freq + start;
    }
    bytes.extend_from_slice(&x.to_le_bytes());
    bytes.reverse();
    let mut header = (shrink << 6) | (shape & 15);
    if reset {
        header |= 0x10;
    }
    let mut out = vec![header];
    if bytes.len() > 256 {
        out[0] |= 0x20;
        let n = bytes.len() - 257;
        out.extend_from_slice(&[n as u8, (n >> 8) as u8]);
    } else {
        out.push((bytes.len() - 1) as u8);
    }
    out.extend(bytes);
    out
}

fn fragment(width: u8, symbols: &[u8]) -> Vec<u8> {
    let f = 1u32 << (15 - width);
    let mut x = LOW;
    let mut bytes = Vec::new();
    for &s in symbols.iter().rev() {
        let (freq, start) = if s == 0 {
            (f - 1, 1)
        } else {
            (f, u32::from(s) * f)
        };
        while x >= (freq << 16) {
            bytes.push(x as u8);
            x >>= 8;
        }
        x = ((x / freq) << 16) + x % freq + start;
    }
    bytes.extend_from_slice(&x.to_le_bytes());
    bytes.reverse();
    let mut out = vec![0];
    if bytes.len() > 256 {
        out[0] |= 0x20;
        let n = bytes.len() - 257;
        out.extend_from_slice(&[n as u8, (n >> 8) as u8]);
    } else {
        out.push((bytes.len() - 1) as u8);
    }
    out.extend(bytes);
    out
}

fn stream(
    t: &ref_oracle::RefTables,
    widths: &[u8],
    per: usize,
    records: &[Vec<u8>],
) -> Vec<u8> {
    if records.is_empty() { return Vec::new(); }
    let stride = widths.len() * per;
    let mut queues: Vec<std::collections::VecDeque<u8>> = (0..widths.len())
        .map(|j| {
            let syms: Vec<u8> = records
                .iter()
                .flat_map(|r| r[j * per..j * per + per].to_vec())
                .collect();
            fragment(widths[j], &syms).into()
        })
        .collect();
    let mut out = Vec::new();
    let mut check = vec![0; records.len() * stride];
    let fetch = |j: usize| {
        let b = queues[j].pop_front()?;
        out.push(b);
        Some(b)
    };
    ref_oracle::lanes(t, widths, per, records.len(), fetch, &mut check).unwrap();
    assert_eq!(check, records.concat());
    out
}

fn stream_multi_fragment(
    t: &ref_oracle::RefTables,
    widths: &[u8],
    per: usize,
    records: &[Vec<u8>],
    chunk_syms: usize,
) -> Vec<u8> {
    if records.is_empty() { return Vec::new(); }
    let stride = widths.len() * per;
    let mut queues: Vec<std::collections::VecDeque<u8>> = (0..widths.len())
        .map(|j| {
            let syms: Vec<u8> = records
                .iter()
                .flat_map(|r| r[j * per..j * per + per].to_vec())
                .collect();
            let mut bytes = Vec::new();
            if syms.is_empty() {
                bytes.extend(encode_fragment(t, widths[j], 0, 0, true, &[]));
            } else {
                for (ci, chunk) in syms.chunks(chunk_syms).enumerate() {
                    let shape = ((j + ci * 3) & 15) as u8;
                    let max_sym = chunk.iter().copied().max().unwrap_or(0);
                    let shrink = if ci % 3 == 1 && max_sym < (1u8 << (widths[j] - 1)) {
                        1
                    } else {
                        0
                    };
                    bytes.extend(encode_fragment(t, widths[j], shrink, shape, true, chunk));
                }
            }
            bytes.into()
        })
        .collect();
    let mut out = Vec::new();
    let mut check = vec![0; records.len() * stride];
    let fetch = |j: usize| {
        let b = queues[j].pop_front()?;
        out.push(b);
        Some(b)
    };
    ref_oracle::lanes(t, widths, per, records.len(), fetch, &mut check).unwrap();
    assert_eq!(check, records.concat());
    out
}

const BC4_LANES: [u8; 12] = BC4_WIDTHS;

fn zigzag(v: i32) -> u8 {
    if v >= 0 {
        (2 * v) as u8
    } else {
        (-2 * v - 1) as u8
    }
}

#[test]
fn bc4_blocks_with_and_without_references() {
    let raw = tables();
    let t = Tables::parse(&raw).unwrap();
    let rt = ref_oracle::RefTables::parse(&raw).unwrap();
    let mut b0 = vec![0, 0, zigzag(10), zigzag(-3)];
    b0.extend((0..8).map(|k| ((2 * k) & 7) | ((2 * k + 1) & 7) << 3));
    let mut b1 = vec![0, 1, zigzag(1), zigzag(1)];
    b1.extend((0..8).map(|_| 1 | 1 << 3));
    let src = stream(&rt, &BC4_LANES, 1, &[b0, b1]);
    let mut dst = [0u8; 16];
    decode(4, &src, &mut dst, &t).unwrap();
    let block = |e0: u8, e1: u8, ix: &dyn Fn(usize) -> usize| {
        let bits = (0..16).fold(0u64, |a, p| a | ref_oracle::BC4_CODE[ix(p)] << (16 + 3 * p));
        (u64::from(e0) | u64::from(e1) << 8 | bits).to_le_bytes()
    };
    assert_eq!(dst[..8], block(138, 125, &|p| p & 7));
    assert_eq!(dst[8..], block(139, 126, &|p| (p + 1) & 7));
}

#[test]
fn lanes_take_bytes_in_schedule_order_and_long_fragments() {
    let raw = tables();
    let t = Tables::parse(&raw).unwrap();
    let rt = ref_oracle::RefTables::parse(&raw).unwrap();
    let records: Vec<Vec<u8>> = (0..400u32)
        .map(|i| {
            let mut r = vec![0, 0, (i * 7) as u8, (i * 13) as u8];
            r.extend((0..8).map(|k| ((i + k) * 5 % 64) as u8));
            r
        })
        .collect();
    let src = stream(&rt, &BC4_LANES, 1, &records);
    let mut got = vec![[0u8; 12]; records.len()];
    let mut lanes = [Lane::new(records.len()); 12];
    let mut src_pos = 0;
    lanes_strip::<12, 1, 12>(&t, &BC4_LANES, &mut lanes, &src, &mut src_pos, &mut got).unwrap();
    assert_eq!(got.as_flattened(), records.concat());
}

#[test]
fn bc7_mode6_block() {
    let raw = tables();
    let t = Tables::parse(&raw).unwrap();
    let rt = ref_oracle::RefTables::parse(&raw).unwrap();
    let mut s = vec![0u8; 32];
    s[4] = zigzag(0x55);
    s[5] = zigzag(-1);
    s[6] = zigzag(3);
    s[10] = zigzag(0x7f >> 1);
    let src = stream(&rt, &BC7_WIDTHS, 2, &[s]);
    let mut dst = [0u8; 16];
    decode(7, &src, &mut dst, &t).unwrap();
    let mut w = Bits::default();
    w.put(1 << 6, 7);
    for (v, n) in [
        (0x2a, 7),
        (0x7f, 7),
        (3, 7),
        (0, 7),
        (0, 7),
        (0, 7),
        (0x3f, 7),
        (0, 7),
    ] {
        w.put(v, n);
    }
    w.put(1, 1);
    w.put(1, 1);
    assert_eq!(dst, w.to_le_bytes());
}

#[test]
fn bc7_rotation_applies_only_to_modes_4_and_5() {
    const CTRL7_OFFSET: usize = MODELS * BUCKETS * 2 + 256 + 64 + 256 + 64 + 64;
    let tables_for = |ctrl: u16| {
        let mut raw = tables();
        raw[CTRL7_OFFSET..CTRL7_OFFSET + 2].copy_from_slice(&ctrl.to_le_bytes());
        let t = Tables::parse(&raw).unwrap();
        let rt = ref_oracle::RefTables::parse(&raw).unwrap();
        assert_eq!(t.ctrl7_meta[0].ctrl, ctrl);
        assert_eq!(rt.ctrl7[0], ctrl);
        (t, rt)
    };

    let mut record = vec![0u8; 32];
    for (i, &val) in [11, 23, 5, 19, 13, 29, 7, 17, 3, 25, 9, 21, 15, 31, 1, 12]
        .iter()
        .enumerate()
    {
        record[4 + i] = zigzag(val);
    }
    record[20] = zigzag(6);
    record[21] = zigzag(14);

    for (mode, subsets) in [(0u16, 3u16), (1, 2), (2, 3), (3, 2), (6, 1), (7, 2)] {
        let base_ctrl = (subsets << 6) | mode;
        let (base_tables, base_ref) = tables_for(base_ctrl);
        let base_src = stream(&base_ref, &BC7_WIDTHS, 2, std::slice::from_ref(&record));
        let mut want = [0u8; 16];
        decode(7, &base_src, &mut want, &base_tables).unwrap();

        for rot in 1..=3u16 {
            let ctrl = base_ctrl | (rot << 3);
            let (t, rt) = tables_for(ctrl);
            let src = stream(&rt, &BC7_WIDTHS, 2, std::slice::from_ref(&record));
            let mut got = [0u8; 16];
            decode(7, &src, &mut got, &t).unwrap();
            assert_eq!(got, want, "mode {mode} rot {rot}");
            assert_eq!(
                bc7_precision(ctrl),
                bc7_precision(base_ctrl),
                "mode {mode} rot {rot}"
            );
        }
    }

    for (mode, base_bits) in [(4u16, [5u8, 5, 5, 6]), (5u16, [7u8, 7, 7, 8])] {
        for rot in 1..=3usize {
            let ctrl = (1 << 6) | ((rot as u16) << 3) | mode;
            let mut expected_prec = base_bits;
            expected_prec.swap(3, rot - 1);
            assert_eq!(bc7_precision(ctrl), expected_prec, "mode {mode} rot {rot}");
        }

        let ctrl = (1 << 6) | (1 << 3) | mode;
        let (t, rt) = tables_for(ctrl);
        let mut s = vec![0u8; 32];
        s[4] = zigzag(0x21);
        s[5] = zigzag(0x12);
        s[6] = zigzag(0x05);
        s[7] = zigzag(0x06);
        s[8] = zigzag(0x09);
        s[9] = zigzag(0x0a);
        s[10] = zigzag(0x0d);
        s[11] = zigzag(0x0e);
        let src = stream(&rt, &BC7_WIDTHS, 2, &[s]);
        let mut dst = [0u8; 16];
        decode(7, &src, &mut dst, &t).unwrap();

        let color_bits = u32::from(base_bits[0]);
        let alpha_bits = u32::from(base_bits[3]);
        let mut w = Bits::default();
        w.put(1 << mode, u32::from(mode) + 1);
        w.put(1, 2);
        if mode == 4 {
            w.put(0, 1);
        }
        for (v, n) in [
            (0x0d, color_bits),
            (0x0e, color_bits),
            (0x05, color_bits),
            (0x06, color_bits),
            (0x09, color_bits),
            (0x0a, color_bits),
            (0x21, alpha_bits),
            (0x12, alpha_bits),
        ] {
            w.put(v, n);
        }
        assert_eq!(dst, w.to_le_bytes(), "mode {mode} rot 1");
    }
}

#[test]
fn malformed_input_is_an_error() {
    let raw = tables();
    let t = Tables::parse(&raw).unwrap();
    let rt = ref_oracle::RefTables::parse(&raw).unwrap();
    let records: Vec<Vec<u8>> = (0..64u8)
        .map(|i| vec![0, 0, i, i, 1, 2, 3, 4, 5, 6, 7, 8])
        .collect();
    let src = stream(&rt, &BC4_LANES, 1, &records);
    let mut dst = vec![0u8; 64 * 8];
    decode(4, &src, &mut dst, &t).unwrap();
    assert!(decode(4, &src[..src.len() / 2], &mut dst, &t).is_err());
    let headers = [[0x30; 8], [0xff; 8]].concat();
    assert!(decode(4, &headers, &mut dst[..8], &t).is_err());
    assert!(decode(4, &[], &mut dst, &t).is_err());
    assert!(decode(4, &src, &mut dst[..12], &t).is_err());
    assert!(decode(4, &src, &mut [], &t).is_err());
    assert!(decode(4, &src, &mut vec![0u8; 65 * 8], &t).is_err());
    assert!(decode(2, &src, &mut dst, &t).is_err());
    assert!(Tables::parse(&[0; 16]).is_err());
    let mut no_tiling = tables();
    no_tiling[0] = 1;
    assert!(Tables::parse(&no_tiling).is_err());
}

#[test]
fn noise_never_panics() {
    let t = Tables::parse(&tables()).unwrap();
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    for round in 0..300 {
        let len = round * 7 % 900;
        let src: Vec<u8> = (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect();
        for bc in [1, 3, 4, 5, 6, 7] {
            let mut dst = vec![0u8; 16 * (1 + round % 40)];
            let _ = decode(bc, &src, &mut dst, &t);
        }
    }
}

#[test]
fn bucket_lookup_matches_a_scan_of_the_starts() {
    let mut narrow = tables();
    for m in 0..MODELS {
        let used = m / 16 + 2;
        let rest = (1u32 << 16) - (1..used).map(|b| 1u32 << (b - 1)).sum::<u32>();
        for b in 0..used {
            let f = if b == 0 { rest } else { 1 };
            narrow[(m * BUCKETS + b) * 2..][..2].copy_from_slice(&(f as u16).to_le_bytes());
        }
    }
    let synth_raw = tables();
    for raw in [
        include_bytes!("../bcpack-tables.bin").as_slice(),
        synth_raw.as_slice(),
        narrow.as_slice(),
    ] {
        let t = Tables::parse(raw).unwrap();
        let rt = ref_oracle::RefTables::parse(raw).unwrap();
        for model in 0..MODELS as u8 {
            let start = &rt.start[usize::from(model)];
            let mt = &t.models[usize::from(model)];
            for slot in 0..1u32 << 16 {
                let scan = start[1..].iter().filter(|&&s| s <= slot).count();
                assert_eq!(
                    ref_oracle::bucket_of(&rt, model, slot),
                    scan,
                    "ref model {model} slot {slot}"
                );
                let slot16 = slot as u16;
                let mut b = usize::from(mt.slot_hi[(slot16 >> 8) as usize]) & 15;
                while mt.buckets[b].last_slot < slot16 {
                    b = (b + 1) & 15;
                }
                assert_eq!(b, scan, "fast model {model} slot {slot}");
            }
        }
    }
}

fn reference_decode(t: &ref_oracle::RefTables, model: u8, x: u32) -> (u8, u32) {
    let (freq, start) = (&t.freq[usize::from(model)], &t.start[usize::from(model)]);
    let slot = x & 0xffff;
    let b = start[1..BUCKETS].iter().filter(|&&s| s <= slot).count();
    let sym = match b {
        0 => 0,
        1 => 1,
        _ => (1u32 << (b - 1)) + (slot - start[b]) / freq[b],
    } as u8;
    let (f, c) = if sym == 0 {
        (freq[0] - 1, 1)
    } else {
        let k = (8 - sym.leading_zeros()) as usize;
        let f = freq[k];
        (
            f,
            ((u32::from(sym) - (1 << (k - 1))) * f + start[k]) & 0xffff,
        )
    };
    (
        sym,
        (x >> 16).wrapping_mul(f).wrapping_sub(c).wrapping_add(slot),
    )
}

#[test]
fn payload_step_matches_the_reference_decode() {
    let mut freq0_one = tables();
    let mut narrow = tables();
    for m in 0..MODELS {
        let used = m / 16 + 2;
        let rest = (1u32 << 16) - (1..used).map(|b| 1u32 << (b - 1)).sum::<u32>();
        for b in 0..used {
            let f_narrow = if b == 0 { rest } else { 1 };
            narrow[(m * BUCKETS + b) * 2..][..2]
                .copy_from_slice(&(f_narrow as u16).to_le_bytes());

            let f_one = if b == 1 { rest } else { 1 };
            freq0_one[(m * BUCKETS + b) * 2..][..2]
                .copy_from_slice(&(f_one as u16).to_le_bytes());
        }
    }
    let synth_raw = tables();
    for raw in [
        include_bytes!("../bcpack-tables.bin").as_slice(),
        synth_raw.as_slice(),
        narrow.as_slice(),
        freq0_one.as_slice(),
    ] {
        let t = Tables::parse(raw).unwrap();
        let rt = ref_oracle::RefTables::parse(raw).unwrap();
        for model in 0..MODELS as u8 {
            let mt = &t.models[usize::from(model)];
            for high in [0x100u32, 0x1234, 0xffff] {
                for slot in 0..1u32 << 16 {
                    let x = high << 16 | slot;
                    if x <= LOW {
                        continue;
                    }
                    let got_fast = Lane::decode_symbol(mt, x);
                    let (sym, next) = reference_decode(&rt, model, x);
                    assert_eq!(got_fast, (sym, next), "fast model {model} x {x:#x}");

                    if slot < 4 || slot == 0xffff {
                        let mut lane = Lane {
                            phase: 3, model, x, left: 1,
                            ..Lane::new(1)
                        };
                        let result = lane.step_slow(7, &t);
                        if slot == 0 {
                            assert_eq!(result, Err(Error("unused rANS slot")));
                        } else {
                            result.unwrap();
                            assert_eq!((lane.out, lane.x), (i16::from(sym), next));
                        }
                    }
                }
            }
        }
    }
}

fn random_records(widths: &[u8], per: usize, blocks: usize, bc7: bool) -> Vec<Vec<u8>> {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    (0..blocks)
        .map(|_| {
            let mut r: Vec<u8> = (0..widths.len() * per)
                .map(|k| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let alphabet = 1u32 << (widths[k / per] + 1);
                    (seed as u32 % alphabet) as u8
                })
                .collect();
            if bc7 {
                r[30] = 0;
                r[31] = 0;
            }
            r
        })
        .collect()
}

fn valid_records_for(bc: u8, t: &Tables, blocks: usize, seed_init: u64) -> Vec<Vec<u8>> {
    let (widths, per): (&[u8], usize) = match bc {
        1 => (&BC1_WIDTHS, 1),
        3 => (&BC3_WIDTHS, 2),
        4 => (&BC4_WIDTHS, 1),
        5 => (&BC5_WIDTHS, 2),
        6 => (&BC6_WIDTHS, 2),
        _ => (&BC7_WIDTHS, 2),
    };
    let valid_ctrl7: Vec<u16> = (0..512u16)
        .filter(|&c| t.ctrl7_meta[usize::from(c)].ctrl != 0)
        .collect();
    let mut seed = seed_init;
    (0..blocks)
        .map(|bi| {
            let mut r: Vec<u8> = (0..widths.len() * per)
                .map(|k| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let alphabet = 1u32 << (widths[k / per] + 1);
                    (seed as u32 % alphabet) as u8
                })
                .collect();
            if bc == 6 {
                r[30] = (bi % 14) as u8;
            } else if bc == 7 {
                let code = valid_ctrl7[bi % valid_ctrl7.len()];
                r[30] = (code & 31) as u8;
                r[31] = ((code >> 5) & 15) as u8;
            }
            r
        })
        .collect()
}

#[test]
fn every_layout_round_trips_through_the_lanes() {
    let raw = tables();
    let t = Tables::parse(&raw).unwrap();
    let rt = ref_oracle::RefTables::parse(&raw).unwrap();
    for blocks in [0, 1, 2, 17, 255, 256, 257, 300, 1000] {
        macro_rules! check_layout {
            ($widths:expr, $L:literal, $P:literal, $S:literal) => {{
                let records = random_records(&$widths, $P, blocks, false);
                let src = stream(&rt, &$widths, $P, &records);
                let mut got = vec![[0u8; $S]; blocks];
                let mut lanes = [Lane::new(blocks * $P); $L];
                let mut src_pos = 0;
                for chunk in got.chunks_mut(STRIP) {
                    lanes_strip::<$L, $P, $S>(
                        &t,
                        &$widths,
                        &mut lanes,
                        &src,
                        &mut src_pos,
                        chunk,
                    )
                    .unwrap();
                }
                assert_eq!(
                    got.as_flattened(),
                    records.concat(),
                    "{:?} x{}, {blocks} blocks",
                    $widths,
                    $P
                );
            }};
        }
        check_layout!(BC1_WIDTHS, 12, 1, 12);
        check_layout!(BC3_WIDTHS, 12, 2, 24);
        check_layout!(BC4_WIDTHS, 12, 1, 12);
        check_layout!(BC5_WIDTHS, 12, 2, 24);
        check_layout!(BC6_WIDTHS, 16, 2, 32);
        check_layout!(BC7_WIDTHS, 16, 2, 32);
    }
}

#[test]
fn oracle_parity_all_formats_and_strip_boundaries() {
    let builtin = Tables::builtin().unwrap();
    let builtin_ref = ref_oracle::RefTables::builtin().unwrap();
    let synth_raw = tables();
    let synth = Tables::parse(&synth_raw).unwrap();
    let synth_ref = ref_oracle::RefTables::parse(&synth_raw).unwrap();

    for (label, t, rt, use_multi) in [
        ("builtin", &builtin, &builtin_ref, true),
        ("synthetic", &synth, &synth_ref, false),
        ("synthetic-multi", &synth, &synth_ref, true),
    ] {
        for (bc, widths, per, block_bytes) in [
            (1u8, &BC1_WIDTHS[..], 1usize, 8usize),
            (3, &BC3_WIDTHS[..], 2, 16),
            (4, &BC4_WIDTHS[..], 1, 8),
            (5, &BC5_WIDTHS[..], 2, 16),
            (6, &BC6_WIDTHS[..], 2, 16),
            (7, &BC7_WIDTHS[..], 2, 16),
        ] {
            for blocks in [0usize, 1, 2, 255, 256, 257, 512, 513, 1024] {
                if blocks == 0 {
                    let mut got = [];
                    let mut want = [];
                    assert_eq!(
                        decode(bc, &[], &mut got, t),
                        ref_oracle::decode(bc, &[], &mut want, rt),
                        "{label} BC{bc} 0 blocks"
                    );
                    continue;
                }
                if label == "synthetic-multi" && blocks > 513 {
                    continue;
                }
                let recs = valid_records_for(
                    bc,
                    t,
                    blocks,
                    0x1234_5678_9abc_def0 ^ u64::from(bc) ^ (blocks as u64).rotate_left(17),
                );
                let src = if use_multi {
                    let chunk = if blocks >= 512 { 380 } else { 37 };
                    stream_multi_fragment(rt, widths, per, &recs, chunk)
                } else {
                    stream(rt, widths, per, &recs)
                };
                let mut got = vec![0u8; blocks * block_bytes];
                let mut want = vec![0u8; blocks * block_bytes];
                decode(bc, &src, &mut got, t).unwrap();
                ref_oracle::decode(bc, &src, &mut want, rt).unwrap();
                assert_eq!(got, want, "{label} BC{bc} {blocks} blocks");
            }
        }
    }
}

#[test]
fn oracle_parity_all_bc7_modes_rotations_subsets() {
    const CTRL7_OFFSET: usize = MODELS * BUCKETS * 2 + 256 + 64 + 256 + 64 + 64;
    let mut raw = tables();
    let mut codes: Vec<u16> = Vec::new();
    for mode in 0u16..8 {
        let subsets = match mode {
            0 | 2 => 3u16,
            1 | 3 | 7 => 2u16,
            _ => 1u16,
        };
        match mode {
            0 => {
                for part in 0..16u16 {
                    codes.push((part << 8) | (subsets << 6) | mode);
                }
            }
            1 | 2 | 3 | 7 => {
                for part in 0..64u16 {
                    codes.push((part << 8) | (subsets << 6) | mode);
                }
            }
            4 => {
                for rot in 0..4u16 {
                    for idx_sel in 0..2u16 {
                        codes.push((subsets << 6) | (idx_sel << 5) | (rot << 3) | mode);
                    }
                }
            }
            5 => {
                for rot in 0..4u16 {
                    codes.push((subsets << 6) | (rot << 3) | mode);
                }
            }
            6 => {
                for rot in 0..4u16 {
                    codes.push((subsets << 6) | (rot << 3) | mode);
                }
            }
            _ => unreachable!(),
        }
    }
    assert!(codes.len() <= 512);
    for (i, &ctrl) in codes.iter().enumerate() {
        let off = CTRL7_OFFSET + i * 2;
        raw[off..off + 2].copy_from_slice(&ctrl.to_le_bytes());
    }
    let t = Tables::parse(&raw).unwrap();
    let rt = ref_oracle::RefTables::parse(&raw).unwrap();

    let blocks = 600usize;
    let mut recs = valid_records_for(7, &t, blocks, 0xfeed_face_cafe_babe);
    for (i, r) in recs.iter_mut().enumerate() {
        let code = (i % codes.len()) as u16;
        r[30] = (code & 31) as u8;
        r[31] = ((code >> 5) & 15) as u8;
    }
    let src = stream(&rt, &BC7_WIDTHS, 2, &recs);
    let mut got = vec![0u8; blocks * 16];
    let mut want = vec![0u8; blocks * 16];
    decode(7, &src, &mut got, &t).unwrap();
    ref_oracle::decode(7, &src, &mut want, &rt).unwrap();
    assert_eq!(got, want);

    let builtin = Tables::builtin().unwrap();
    let builtin_ref = ref_oracle::RefTables::builtin().unwrap();
    let builtin_blocks = 512usize;
    let recs_b = valid_records_for(7, &builtin, builtin_blocks, 0x0123_4567_89ab_cdef);
    let src_b = stream_multi_fragment(&builtin_ref, &BC7_WIDTHS, 2, &recs_b, 128);
    let mut got_b = vec![0u8; builtin_blocks * 16];
    let mut want_b = vec![0u8; builtin_blocks * 16];
    decode(7, &src_b, &mut got_b, &builtin).unwrap();
    ref_oracle::decode(7, &src_b, &mut want_b, &builtin_ref).unwrap();
    assert_eq!(got_b, want_b);
}

#[test]
fn oracle_parity_all_bc6_modes() {
    let builtin = Tables::builtin().unwrap();
    let builtin_ref = ref_oracle::RefTables::builtin().unwrap();
    let synth_raw = tables();
    let synth = Tables::parse(&synth_raw).unwrap();
    let synth_ref = ref_oracle::RefTables::parse(&synth_raw).unwrap();
    let blocks = 14 * 32;
    for (label, t, rt, use_multi) in [
        ("builtin", &builtin, &builtin_ref, true),
        ("synthetic", &synth, &synth_ref, false),
    ] {
        let mut recs = valid_records_for(6, t, blocks, 0xabcd_ef01_2345_6789);
        for (i, r) in recs.iter_mut().enumerate() {
            r[30] = (i % 14) as u8;
            r[31] = ((i / 14) % 32) as u8;
        }
        let src = if use_multi {
            stream_multi_fragment(rt, &BC6_WIDTHS, 2, &recs, 150)
        } else {
            stream(rt, &BC6_WIDTHS, 2, &recs)
        };
        let mut got = vec![0u8; blocks * 16];
        let mut want = vec![0u8; blocks * 16];
        decode(6, &src, &mut got, t).unwrap();
        ref_oracle::decode(6, &src, &mut want, rt).unwrap();
        assert_eq!(got, want, "{label} BC6H all modes");
    }
}

#[test]
fn oracle_parity_errors_and_noise() {
    let builtin = Tables::builtin().unwrap();
    let builtin_ref = ref_oracle::RefTables::builtin().unwrap();
    let synth_raw = tables();
    let synth = Tables::parse(&synth_raw).unwrap();
    let synth_ref = ref_oracle::RefTables::parse(&synth_raw).unwrap();

    for (bc, widths, per, block_bytes) in [
        (1u8, &BC1_WIDTHS[..], 1usize, 8usize),
        (3, &BC3_WIDTHS[..], 2, 16),
        (4, &BC4_WIDTHS[..], 1, 8),
        (5, &BC5_WIDTHS[..], 2, 16),
        (6, &BC6_WIDTHS[..], 2, 16),
        (7, &BC7_WIDTHS[..], 2, 16),
    ] {
        let blocks = 300usize;
        let recs =
            valid_records_for(bc, &builtin, blocks, 0x7777_1111_2222_3333 ^ u64::from(bc));
        let src = stream_multi_fragment(&builtin_ref, widths, per, &recs, 100);
        for cut in [0, 1, 7, 8, 9, src.len() / 3, src.len() / 2, src.len() - 1] {
            let mut got = vec![0u8; blocks * block_bytes];
            let mut want = vec![0u8; blocks * block_bytes];
            let r_got = decode(bc, &src[..cut], &mut got, &builtin);
            let r_want = ref_oracle::decode(bc, &src[..cut], &mut want, &builtin_ref);
            assert_eq!(r_got, r_want, "BC{bc} truncated at {cut}/{}", src.len());
            if r_got.is_ok() {
                assert_eq!(got, want, "BC{bc} ok at {cut}");
            }
        }
    }

    for bad_block in [0usize, 5, 255, 256, 260] {
        for bad_s30 in [14u8, 15, 31] {
            let blocks = 270;
            let mut recs = valid_records_for(6, &synth, blocks, 0x4242);
            recs[bad_block][30] = bad_s30;
            let src = stream(&synth_ref, &BC6_WIDTHS, 2, &recs);
            let mut got = vec![0u8; blocks * 16];
            let mut want = vec![0u8; blocks * 16];
            assert_eq!(
                decode(6, &src, &mut got, &synth),
                ref_oracle::decode(6, &src, &mut want, &synth_ref),
                "BC6H bad mode s30={bad_s30} at block {bad_block}"
            );
            assert_eq!(
                decode(6, &src, &mut got, &synth),
                Err(Error("BC6H mode out of range"))
            );
        }
    }

    for bad_block in [0usize, 5, 255, 256, 260] {
        let blocks = 270;
        let mut recs = valid_records_for(7, &synth, blocks, 0x9999);
        recs[bad_block][30] = 1;
        recs[bad_block][31] = 0;
        let src = stream(&synth_ref, &BC7_WIDTHS, 2, &recs);
        let mut got = vec![0u8; blocks * 16];
        let mut want = vec![0u8; blocks * 16];
        assert_eq!(
            decode(7, &src, &mut got, &synth),
            ref_oracle::decode(7, &src, &mut want, &synth_ref),
            "BC7 unused ctrl at block {bad_block}"
        );
        assert_eq!(
            decode(7, &src, &mut got, &synth),
            Err(Error("unused BC7 control code"))
        );
    }

    let mut seed = 0x2545_f491_4f6c_dd1du64;
    for round in 0..200 {
        let len = (round * 13) % 900;
        let src: Vec<u8> = (0..len)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect();
        let (t, rt) = if round % 2 == 0 {
            (&builtin, &builtin_ref)
        } else {
            (&synth, &synth_ref)
        };
        for bc in [1u8, 3, 4, 5, 6, 7] {
            let block_bytes = if matches!(bc, 1 | 4) { 8 } else { 16 };
            let blocks = 1 + (round % 40);
            let mut got = vec![0u8; blocks * block_bytes];
            let mut want = vec![0u8; blocks * block_bytes];
            let r_got = decode(bc, &src, &mut got, t);
            let r_want = ref_oracle::decode(bc, &src, &mut want, rt);
            assert_eq!(r_got, r_want, "noise round {round} BC{bc}");
            if r_got.is_ok() {
                assert_eq!(got, want, "noise ok round {round} BC{bc}");
            }
        }
    }
}

#[test]
#[ignore = "benchmark"]
fn bcpack_throughput() {
    let raw = tables();
    let t = Tables::parse(&raw).unwrap();
    let rt = ref_oracle::RefTables::parse(&raw).unwrap();
    let cases: [(u8, &[u8], usize, usize); 3] = [
        (1, &BC1_WIDTHS, 1, 8),
        (4, &BC4_LANES, 1, 8),
        (7, &BC7_WIDTHS, 2, 16),
    ];
    for (bc, widths, per, block) in cases {
        let blocks = 1 << 14;
        let records = random_records(widths, per, blocks, bc == 7);
        let src = stream(&rt, widths, per, &records);
        let mut dst = vec![0u8; blocks * block];
        decode(bc, &src, &mut dst, &t).unwrap();
        let runs = 40;
        let started = std::time::Instant::now();
        for _ in 0..runs {
            decode(bc, std::hint::black_box(&src), &mut dst, &t).unwrap();
        }
        let secs = started.elapsed().as_secs_f64() / f64::from(runs);
        println!(
            "BC{bc}: {blocks} blocks, {:.1} MB out/s, {:.1} ns/block",
            (blocks * block) as f64 / secs / 1e6,
            secs * 1e9 / blocks as f64
        );
    }
}

#[test]
#[ignore = "benchmark"]
fn bcpack_throughput_builtin() {
    let t = Tables::builtin().unwrap();
    let rt = ref_oracle::RefTables::builtin().unwrap();
    let cases: [(u8, &[u8], usize, usize); 6] = [
        (1, &BC1_WIDTHS, 1, 8),
        (3, &BC3_WIDTHS, 2, 16),
        (4, &BC4_WIDTHS, 1, 8),
        (5, &BC5_WIDTHS, 2, 16),
        (6, &BC6_WIDTHS, 2, 16),
        (7, &BC7_WIDTHS, 2, 16),
    ];
    for (bc, widths, per, block) in cases {
        let blocks = 1 << 14;
        let records = valid_records_for(bc, &t, blocks, 0x9e37_79b9_7f4a_7c15 ^ u64::from(bc));
        let src = stream_multi_fragment(&rt, widths, per, &records, 4096);
        let mut dst = vec![0u8; blocks * block];
        decode(bc, &src, &mut dst, &t).unwrap();
        let runs = 40;
        let started = std::time::Instant::now();
        for _ in 0..runs {
            decode(bc, std::hint::black_box(&src), &mut dst, &t).unwrap();
        }
        let secs = started.elapsed().as_secs_f64() / f64::from(runs);
        println!(
            "builtin BC{bc}: {blocks} blocks, {:.1} MB out/s, {:.1} ns/block",
            (blocks * block) as f64 / secs / 1e6,
            secs * 1e9 / blocks as f64
        );
    }
}

#[test]
#[ignore = "needs the format tables and reference chunks"]
fn reference_chunks() {
    let tables = std::env::var_os("ENGINEHOOK_BCPACK_TABLES").expect("ENGINEHOOK_BCPACK_TABLES");
    let cases = std::env::var_os("ENGINEHOOK_BCPACK_CASES").expect("ENGINEHOOK_BCPACK_CASES");
    let t = Tables::parse(&std::fs::read(tables).unwrap()).unwrap();
    let mut n = 0;
    for entry in std::fs::read_dir(cases).unwrap() {
        let path = entry.unwrap().path();
        let Some(bc) = path
            .extension()
            .and_then(|e| e.to_str()?.strip_prefix("bc")?.parse().ok())
        else {
            continue;
        };
        let want = std::fs::read(path.with_extension("out")).unwrap();
        let mut got = vec![0u8; want.len()];
        decode(bc, &std::fs::read(&path).unwrap(), &mut got, &t).unwrap();
        assert!(got == want, "{}", path.display());
        n += 1;
    }
    assert!(n > 0);
}

#[test]
fn bc7_dictionary_indices_line_up() {
    let t = Tables::builtin().unwrap();
    let bytes = include_bytes!("../bcpack-tables.bin");
    let start = TABLES_SIZE - DICTIONARY * 116;
    for (k, (ep, ix)) in t.bc7.iter().enumerate() {
        let record = &bytes[start + k * 116..start + (k + 1) * 116];
        assert_eq!(ep.ctrl, u16::from_le_bytes([record[0], record[1]]));
        assert_eq!(ix.bits, [record[50], record[51]]);
        for p in 0..32 {
            let at = 52 + 2 * p;
            assert_eq!(
                ix.ix[p / 16][p % 16],
                i16::from_le_bytes([record[at], record[at + 1]]),
                "entry {k} index {p}"
            );
        }
    }
    assert_eq!(
        t.bc7[0].1.ix[0],
        [2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
}

/// `(BC format, stream, unpacked size, FNV-1a 64 of the unpacked bytes)`: one
/// 24-block stream per format, written by [`own_stream`].
const STREAMS: [(u8, &str, usize, u64); 7] = include!("tests/streams.rs");

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// A stream of 24 pseudo-random blocks of format `bc`, encoded here.
fn own_stream(bc: u8, t: &Tables, rt: &ref_oracle::RefTables) -> Vec<u8> {
    if bc == 2 {
        return stream_multi_fragment(rt, &BC2_WIDTHS, 2, &random_records(&BC2_WIDTHS, 2, 24, false), 37);
    }
    let (widths, per): (&[u8], usize) = match bc {
        1 => (&BC1_WIDTHS, 1),
        3 => (&BC3_WIDTHS, 2),
        4 => (&BC4_WIDTHS, 1),
        5 => (&BC5_WIDTHS, 2),
        6 => (&BC6_WIDTHS, 2),
        _ => (&BC7_WIDTHS, 2),
    };
    stream_multi_fragment(rt, widths, per, &valid_records_for(bc, t, 24, 0x51ed_270b_9f3c_a1d7 ^ u64::from(bc)), 37)
}

/// The kept streams are the ones encoded here and unpack to the kept bytes,
/// without touching a byte around the destination; a cut stream is an error.
#[test]
fn own_streams_unpack_to_their_kept_bytes() {
    let t = Tables::builtin().unwrap();
    let rt = ref_oracle::RefTables::builtin().unwrap();
    for (bc, hex, size, hash) in STREAMS {
        let packed = own_stream(bc, &t, &rt);
        let text: String = packed.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(text, hex, "BC{bc}");
        let mut guarded = vec![0xA5u8; size + 32];
        decode(bc, &packed, &mut guarded[16..16 + size], &t).unwrap();
        assert_eq!(fnv(&guarded[16..16 + size]), hash, "BC{bc}");
        assert!(guarded[..16].iter().chain(&guarded[16 + size..]).all(|&b| b == 0xA5), "BC{bc}");
        for cut in [0, 1, packed.len() / 2] {
            assert!(decode(bc, &packed[..cut], &mut guarded[16..16 + size], &t).is_err(), "BC{bc} cut at {cut}");
        }
    }
}
