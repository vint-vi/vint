//! Deterministic radiance-filter inputs. The private comparison uses the
//! original translated PSO on the same root, with independently reset UAVs.
use super::{direct::RADIANCE, probes::synthetic_root, replay::Surface};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const NATIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/radiance.dxil"));
type Texel = [u32; 4];
const POISON: Texel = [0xc0a0_0000; 4];
const TABLE: usize = 128;
const BIASES: usize = 256;
const SHARED: usize = 606_783;
const MAX_PROBES: usize = 512;
const BLOCK: usize = 4 * MAX_PROBES; // words
const RAW: [usize; 7] = [28, 35, 23, 38, TABLE + 3, TABLE + 4, TABLE + 16];
const TYPED: [usize; 4] = [TABLE, TABLE + 1, TABLE + 2, TABLE + 5];
const TEXTURES: [usize; 6] = [65, 80, TABLE + 6, TABLE + 7, TABLE + 8, TABLE + 9];
const BUFFERS: usize = RAW.len() + 1;
const SRV: usize = BUFFERS + TYPED.len();
const UAV: usize = SRV + TEXTURES.len();
const OUTPUTS: usize = 5;
const BUFFER_TEXELS: usize = MAX_PROBES * 3;
const TILE: usize = 8;
const SEEDS: u32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Identity,
    Packed,
    History,
    Discard,
    Clipped,
    Moving,
    Offset,
    RowCrossing,
    Inline,
    Stress(u32),
}

const CASES: [Case; 9] = [
    Case::Identity,
    Case::Packed,
    Case::History,
    Case::Discard,
    Case::Clipped,
    Case::Moving,
    Case::Offset,
    Case::RowCrossing,
    Case::Inline,
];

fn pack(rgb: [f32; 3]) -> u32 {
    let m = rgb.into_iter().fold(1.0 / 65536.0, f32::max);
    let e = (m.to_bits() + 125845504) & 2139095040;
    let [r, g, b] = rgb.map(|v| (v + f32::from_bits(e)).to_bits());
    (e << 4).wrapping_add(268435456) | (b << 18) | (g << 9) | (r & 511)
}

fn fill(dst: &mut [u32], at: usize, values: &[u32]) {
    dst[at..at + values.len()].copy_from_slice(values);
}

impl Case {
    fn seed(self) -> u32 {
        match self {
            Self::Stress(seed) => seed,
            _ => 0,
        }
    }

    fn random(self, index: usize, channel: u32) -> u32 {
        let mut n = (index as u32)
            .wrapping_mul(0x9e37_79b9)
            .wrapping_add(self.seed().wrapping_mul(0x85eb_ca6b))
            .wrapping_add(channel.wrapping_mul(0xc2b2_ae35));
        n = (n ^ (n >> 16)).wrapping_mul(0x7feb_352d);
        n = (n ^ (n >> 15)).wrapping_mul(0x846c_a68b);
        n ^ (n >> 16)
    }

    fn fraction(self, index: usize, channel: u32) -> f32 {
        (self.random(index, channel) >> 8) as f32 / 16777216.0
    }

    fn packed(self) -> bool {
        matches!(self, Self::Packed | Self::Offset | Self::Inline) || self.seed() & 1 != 0
    }

    fn simple(self) -> bool {
        matches!(self, Self::Identity | Self::Packed)
    }

    fn varying(self) -> bool {
        matches!(
            self,
            Self::Moving | Self::Offset | Self::RowCrossing | Self::Inline | Self::Stress(_)
        )
    }

    fn grid(self) -> [usize; 2] {
        if self == Self::RowCrossing {
            [16, 16]
        } else {
            [4, 3]
        }
    }

    fn atlas(self) -> [usize; 2] {
        if self == Self::RowCrossing {
            [2048, 16]
        } else {
            [256, 8]
        }
    }

    fn range(self) -> std::ops::Range<usize> {
        match self {
            Self::RowCrossing => 252..264,
            Self::Offset => 13..23,
            Self::Stress(s) if s & 8 != 0 => 4..20,
            _ => 0..12,
        }
    }

    fn disabled(self, index: usize, previous: bool) -> bool {
        if previous {
            return self == Self::Discard || self.varying() && self.random(index, 5) % 7 == 0;
        }
        index == self.range().start + 2
    }

    fn active(self, index: usize) -> bool {
        self.range().contains(&index) && !self.disabled(index, false)
    }

    fn start(self, slot: usize) -> usize {
        slot * BLOCK
            + if self == Self::Inline {
                4
            } else if slot < RAW.len() {
                slot % 4
            } else {
                0
            }
    }

    fn state(self, index: usize) -> Texel {
        let count = if self.varying() {
            1 + self.random(index, 2) % 255
        } else {
            42
        };
        [count, 0xfeed, 0x3f00_0000 + index as u32, 0x4000_0000]
    }

    fn record(self, index: usize, previous: bool) -> [u32; 3] {
        let [cols, rows] = self.grid();
        let p = index % (cols * rows);
        let id = index + usize::from(previous) * MAX_PROBES;
        let x = p % cols * TILE
            + if self.varying() {
                self.random(id, 1) as usize % TILE
            } else {
                4
            };
        let y = p / cols * TILE
            + if self.varying() {
                self.random(id, 2) as usize % TILE
            } else {
                4
            };
        let primary = !self.varying() || self.random(id, 3) & 3 != 0;
        let linked = index < cols * rows && self.varying();
        let position =
            x as u32 | ((y as u32) << 13) | ((primary as u32) << 26) | ((linked as u32) << 31);
        let depth = if self.disabled(index, previous) {
            -1.0
        } else if self.varying() {
            0.8 + 0.45 * self.fraction(id, 4)
        } else {
            1.0
        };
        let normal = if self.varying() {
            let n = self.random(id, 6) & 0x00ff_ffff;
            n | ((self.random(id, 7) & 7) << 24)
        } else {
            0x00ff_8080
        };
        [position, depth.to_bits(), normal]
    }

    fn settings(self, data: &mut [u32]) {
        let v = self.varying();
        let row = |i: usize| self.start(7) + 4 * i;
        data[row(2)] = u32::from(!self.simple() && self.seed() & 16 == 0);
        data[row(2) + 3] = self.packed() as u32;
        data[row(3) + 2] = 0.965f32.to_bits();
        data[row(5) + 1] = if v {
            (0.3 + self.fraction(0, 72)).to_bits()
        } else {
            0
        };
        data[row(7)] = if v {
            0.713f32.to_bits()
        } else {
            0.5f32.to_bits()
        };
        data[row(8)] = 0.75f32.to_bits();
        data[row(16) + 3] = if v { 0.0625f32.to_bits() } else { 0 };
        let motion = if v {
            self.fraction(2, 21) * 0.08 - 0.04
        } else {
            0.0
        };
        for (i, vec) in [
            [1.0, motion, -motion],
            [-motion, 1.0, motion],
            [motion, motion, 1.0],
        ]
        .into_iter()
        .enumerate()
        {
            fill(data, row(21 + i), &vec.map(f32::to_bits));
        }
        data[row(28) + 2] = 32;
        data[row(29) + 1] = 2.0f32.to_bits();
        data[row(30) + 1] = 1.0f32.to_bits();
        data[row(31) + 1] = if self.simple() {
            0
        } else if v {
            2
        } else {
            1
        };
        let clip = if self == Self::Clipped {
            0.0
        } else if v {
            0.75
        } else {
            100.0
        };
        fill(data, row(33), &[1.0f32.to_bits(), 0, f32::to_bits(clip)]);
    }

    fn inputs(self) -> Vec<u32> {
        // The control speculatively fetches the clamped shift-table word
        // before choosing an inline offset. Back that root-SRV access too.
        let end = if self == Self::Inline {
            BIASES + 2097152
        } else {
            SRV * BLOCK
        };
        let mut data = vec![0u32; end];
        for (i, entry) in RAW.into_iter().enumerate() {
            let slot = i + 1;
            let start = self.start(slot);
            if self == Self::Inline {
                data[entry] = 0x8000_0000 | (start / 4) as u32;
            } else {
                data[entry] = slot as u32;
                data[BIASES + slot] = ((start - slot * BLOCK) * 4) as u32;
            }
        }
        for (i, entry) in TYPED.into_iter().chain(TEXTURES).enumerate() {
            data[entry] = (BUFFERS + i) as u32;
        }
        for i in 0..OUTPUTS {
            data[TABLE + 10 + i] = (UAV + i) as u32;
        }
        let [cols, rows] = self.grid();
        let [width, height] = self.atlas();
        let step = cols * rows;
        fill(
            &mut data,
            self.start(1) + 449,
            &[
                cols as u32,
                rows as u32,
                TILE as u32,
                0,
                (1.0 / width as f32).to_bits(),
                (1.0 / height as f32).to_bits(),
            ],
        );
        let scale = if self.varying() { 1.25f32 } else { 1.0 };
        fill(
            &mut data,
            self.start(3),
            &[scale.to_bits(), scale.recip().to_bits()],
        );
        data[self.start(4)] = if self.varying() { 0.85f32 } else { 1.0 }.to_bits();
        let camera = self.start(5);
        let skew = if self.varying() { 0.113f32 } else { 0.0 };
        fill(
            &mut data,
            camera + 4,
            &[1.0, skew, 0.0, -skew, 1.0, 0.0, skew, skew, 1.0].map(f32::to_bits),
        );
        data[camera + 19] = (1.0 / (cols * TILE) as f32).to_bits();
        data[camera + 20] = (1.0 / (rows * TILE) as f32).to_bits();
        self.settings(&mut data);
        for i in 0..2 * step {
            fill(&mut data, self.start(2) + 3 * i, &self.record(i, false));
            fill(&mut data, self.start(6) + 3 * i, &self.record(i, true));
            let previous = self.color(i, true);
            let current = self.color(i, false);
            let age = if self.varying() {
                1 + self.random(i, 26) % 31
            } else {
                4
            };
            let count = if self.varying() {
                self.random(i, 25) % 256
            } else {
                42
            };
            for (j, x) in [pack(previous), age, count, pack(current)]
                .into_iter()
                .enumerate()
            {
                data[(BUFFERS + j) * BLOCK + i * 4] = x;
            }
        }
        data
    }

    fn color(self, i: usize, previous: bool) -> [f32; 3] {
        if self.varying() {
            let factor = if previous { 1.2 } else { 1.0 };
            [0, 1, 2].map(|j| {
                let f = self.fraction(i, j + if previous { 20 } else { 12 });
                f * f * factor * if self.seed() & 2 != 0 { 48.0 } else { 2.0 }
            })
        } else if previous && self == Self::Clipped {
            [12.0, 9.0, 6.0]
        } else {
            [0.25, 0.5, 1.0]
        }
    }

    fn texel(self, texture: usize, i: usize) -> Texel {
        let v = self.varying();
        let f = |j| self.fraction(i, j);
        let rgba = match texture {
            0 if v => [f(41) * 15.0 - 7.5, f(42) * 15.0 - 7.5, 0.0, 0.0],
            0 => [0.0; 4],
            1 => [if v { 0.92 } else { 1.0 }; 4],
            2 | 5 => {
                [if v {
                    0.15 + f(30 + texture as u32) * 4.0
                } else {
                    1.0
                }; 4]
            }
            3 | 4 => {
                let [r, g, b] = self.color(i, texture == 3);
                [r, g, b, 1.0]
            }
            _ => unreachable!(),
        };
        rgba.map(f32::to_bits)
    }
}

impl Case {
    fn check(self, result: &[Texel]) -> Result<()> {
        let [width, height] = self.atlas();
        let pixels = width * height;
        ensure!(result.len() == BUFFER_TEXELS + 2 * pixels);
        for i in 0..MAX_PROBES {
            let state = result[i];
            let original = self.state(i);
            let rgb = result[MAX_PROBES + i];
            let ages = result[MAX_PROBES * 2 + i];
            if !self.active(i) {
                ensure!(
                    state == original && rgb == POISON && ages == POISON,
                    "unexpected buffer write at {i}"
                );
                continue;
            }
            ensure!(
                state[0] == original[0] && state[2..] == original[2..] && state[1] <= 255,
                "invalid status at {i}: {state:x?}"
            );
            ensure!(rgb[1..] == [0; 3], "missing packed diffuse output at {i}");
            ensure!(
                ages == [ages[0]; 4] && (1..=32).contains(&ages[0]),
                "invalid age at {i}: {ages:x?}"
            );
            if self.simple() || self == Self::Discard {
                ensure!(
                    ages[0] == 1 && state[1] == 0,
                    "history survived reset at {i}"
                );
            }
            if self == Self::History {
                ensure!(
                    ages[0] == 5 && state[1] == 0,
                    "steady age failed at {i}: {ages:x?} {state:x?}"
                );
            }
            if self == Self::Clipped {
                ensure!(state[1] & 15 != 0, "missing local history rejection at {i}");
            }
        }
        for i in 0..pixels {
            let probe = i % width / TILE + (i / width / TILE) * 256;
            let plain = result[BUFFER_TEXELS + i];
            let packed = result[BUFFER_TEXELS + pixels + i];
            let (selected, other) = if self.packed() {
                (packed, plain)
            } else {
                (plain, packed)
            };
            ensure!(other == POISON, "inactive output touched at {i}");
            if !self.active(probe) {
                ensure!(selected == POISON, "skipped probe {probe} wrote texel {i}");
                continue;
            }
            ensure!(selected != POISON, "missing probe {probe} texel {i}");
            if self.packed() {
                ensure!(selected == [selected[0]; 4], "non-replicated RGB9E5 at {i}");
            } else {
                ensure!(
                    selected[3] == 0
                        && selected.map(f32::from_bits).into_iter().all(f32::is_finite),
                    "invalid color at {i}: {selected:x?}"
                );
            }
            if self.simple() {
                let rgb = self.color(i, false);
                let expected = if self.packed() {
                    [pack(rgb); 4]
                } else {
                    [rgb[0].to_bits(), rgb[1].to_bits(), rgb[2].to_bits(), 0]
                };
                ensure!(
                    selected == expected,
                    "pass-through changed at {i}: {selected:x?}"
                );
            }
        }
        Ok(())
    }
}

#[test]
fn radiance_fixture_coverage() {
    for case in CASES.into_iter().chain((0..SEEDS).map(Case::Stress)) {
        let [cols, rows] = case.grid();
        let [width, height] = case.atlas();
        let source = case.inputs();
        ensure_frame_size(&source);
        assert!(2 * cols * rows <= MAX_PROBES);
        for i in 0..2 * cols * rows {
            assert!((i & 255) * TILE + TILE <= width);
            assert!((i >> 8) * TILE + TILE <= height);
        }
        for (i, entry) in RAW.into_iter().enumerate() {
            let d = source[entry];
            let word = if d >> 31 != 0 {
                (d << 4) as usize / 4
            } else {
                BLOCK * d as usize + source[BIASES + d as usize] as usize / 4
            };
            assert_eq!(word, case.start(i + 1));
        }
        for i in 0..OUTPUTS {
            assert_eq!(source[TABLE + 10 + i], (UAV + i) as u32);
        }
        assert!(case.range().any(|i| case.active(i)));
        assert!(case.range().any(|i| !case.active(i)));
    }
}

fn ensure_frame_size(data: &[u32]) {
    assert_eq!(
        data.len() * 4 % D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize,
        0
    );
}

#[test]
#[ignore = "requires D3D12 SM 6.6 and no title files"]
fn synthetic_radiance() -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxAnisotropy: 1,
        MaxLOD: 12.0,
        ..Default::default()
    };
    let root = synthetic_root(&h.device, &[sampler])?;
    let native =
        super::companion(&h.device, &root, NATIVE, "synthetic radiance").context("radiance PSO")?;
    for case in CASES.into_iter().chain((0..8).map(Case::Stress)) {
        case.check(&dispatch(h, &root, &native, case, None, false)?)
            .with_context(|| format!("{case:?}"))?;
    }
    sequence(h, &root, &native, None, false)
}

#[test]
#[ignore = "requires private VINT_NATIVE_RADIANCE_DIR and D3D12 SM 6.6"]
fn radiance_reference() -> Result<()> {
    reference(NATIVE, false)
}

#[test]
#[ignore = "requires private VINT_NATIVE_RADIANCE_DIR, VINT_NATIVE_RESOLVED_CANDIDATE_DIR and D3D12"]
fn resolved_probe_filter() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_RESOLVED_CANDIDATE_DIR").context("resolved export")?,
    );
    vint_core::ensure_outside_repo(&dir)?;
    let code = std::fs::read(dir.join("8cb27ccf2d50c606.cs.dxil"))?;
    ensure!(
        blake3::hash(&code).to_hex().as_str()
            == "78159685d1c872206d3efa567abcc5a40c7d09a43d6b70fbc921fb29e96af106"
    );
    reference(&code, true)
}

fn reference(code: &[u8], packed: bool) -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_RADIANCE_DIR").context("private analysis directory")?,
    );
    let (signature, original) = RADIANCE.read_control(&dir)?;
    let h = host().context("D3D12 adapter")?;
    // SAFETY: The pinned signature is live until root creation has returned.
    let root = unsafe { h.device.CreateRootSignature(0, &signature)? };
    let create =
        |code| super::companion(&h.device, &root, code, "radiance replay").context("radiance PSO");
    let control = create(&original)?;
    if packed {
        ensure!(
            blake3::hash(&original).to_hex().as_str()
                == "452cbcc332008480516dfe02f2b3fbed4d8e89e0c9ed5a493305d33b049389c0"
        );
    }
    let native = create(code)?;
    let mut failures = 0;
    for case in CASES.into_iter().chain((0..SEEDS).map(Case::Stress)) {
        let expected = dispatch(h, &root, &control, case, None, false)?;
        let actual = dispatch(h, &root, &native, case, None, packed)?;
        for (name, result) in [("control", &expected), ("native", &actual)] {
            if let Err(error) = case.check(result) {
                if failures < 12 {
                    println!("{case:?} {name}: {error}");
                }
                failures += 1;
            }
        }
        let [width, height] = case.atlas();
        let mut base = 0;
        for (u, len) in [
            MAX_PROBES,
            MAX_PROBES,
            MAX_PROBES,
            width * height,
            width * height,
        ]
        .into_iter()
        .enumerate()
        {
            let mut different = (base..base + len).filter(|&i| expected[i] != actual[i]);
            if let Some(i) = different.next() {
                if failures < 12 {
                    println!(
                        "{case:?} UAV {} changed {} values at {} control {:x?} native {:x?}",
                        10 + u,
                        1 + different.count(),
                        i - base,
                        expected[i],
                        actual[i]
                    );
                }
                failures += 1;
            }
            base += len;
        }
    }
    sequence(h, &root, &native, Some(&control), packed)?;
    ensure!(failures == 0, "{failures} radiance comparison failures");
    println!(
        "Matched all {OUTPUTS} radiance outputs bitwise across {} fixtures, {SEEDS} seeds and a five-frame sequence",
        CASES.len()
    );
    Ok(())
}

// Keep the scene fixed and feed all previous outputs into the next pass.
// At the fourth frame, clear the old records to force a fresh history.
fn sequence(
    h: &Host,
    root: &ID3D12RootSignature,
    native: &ID3D12PipelineState,
    control: Option<&ID3D12PipelineState>,
    packed: bool,
) -> Result<()> {
    let mut previous = None;
    for (frame, age) in [1u32, 2, 3, 1, 2].into_iter().enumerate() {
        let case = if age == 1 {
            Case::Discard
        } else {
            Case::History
        };
        let input = previous.as_deref();
        let actual = dispatch(h, root, native, case, input, packed)?;
        if let Some(control) = control {
            let expected = dispatch(h, root, control, case, input, false)?;
            if let Some(at) = expected.iter().zip(&actual).position(|(a, b)| a != b) {
                anyhow::bail!(
                    "frame {frame} texel {at} control {:x?} native {:x?}",
                    expected[at],
                    actual[at]
                );
            }
        }
        for i in case.range().filter(|&i| case.active(i)) {
            let value = actual[2 * MAX_PROBES + i];
            ensure!(
                value == [age; 4],
                "frame {frame} probe {i} expected age {age}, got {value:x?}"
            );
        }
        previous = Some(actual);
    }
    Ok(())
}

// The exact 22-entry program map corresponding to the pinned DXIL above.
// B[16] contributes a descriptor word without a t253 load. Deliberately
// erase t252 after packing so the ordinary shader cannot pass this test.
fn pack_views(data: &mut [u32]) -> Result<()> {
    let mut words = Vec::new();
    let mut index = 0;
    for (slot, entries) in [
        (0u8, &[23u32, 28, 35, 38, 65, 80][..]),
        (
            1,
            &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 16][..],
        ),
    ] {
        for &entry in entries {
            let needs_bias = if slot == 0 {
                entry <= 38
            } else {
                matches!(entry, 3 | 4)
            };
            words.push(vint_shader::emit::ResolvedWord {
                index,
                slot,
                dword: entry * 8,
                needs_bias,
            });
            index += 1 + u32::from(needs_bias);
        }
    }
    let packet = super::resolved::replay_packet(
        &words,
        [0, TABLE as u32 * 32],
        |slot, dword| {
            data.get(usize::from(slot) * TABLE + dword as usize / 8)
                .copied()
        },
        |word| {
            if word >> 31 == 1 {
                Some(word << 4)
            } else {
                data.get(BIASES + word as usize).copied()
            }
        },
    )
    .context("incomplete radiance map")?;
    ensure!(packet.len() == 28);
    data[..BIASES].fill(0);
    data[BIASES..BIASES + 28].copy_from_slice(&packet);
    Ok(())
}

#[test]
fn resolved_packet_keeps_inline_and_staged_views_distinct() -> Result<()> {
    for case in [Case::Inline, Case::History] {
        let mut data = case.inputs();
        let old = data[23];
        let bias = if case == Case::Inline {
            old << 4
        } else {
            data[BIASES + old as usize]
        };
        pack_views(&mut data)?;
        assert_eq!(&data[BIASES..BIASES + 2], &[old, bias]);
        assert_eq!(data[BIASES + 22], UAV as u32);
        assert!(data[..BIASES].iter().all(|&x| x == 0));
    }
    Ok(())
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
    previous: Option<&[Texel]>,
    packed: bool,
) -> Result<Vec<Texel>> {
    let device = &h.device;
    let [cols, rows] = case.grid();
    let [w, height] = case.atlas();
    let pixels = w * height;
    let mut data = case.inputs();
    if packed {
        pack_views(&mut data)?;
    }
    if let Some(frame) = previous {
        ensure!(matches!(case, Case::History | Case::Discard));
        ensure!(frame.len() == BUFFER_TEXELS + 2 * pixels);
        for i in case.range() {
            if case == Case::History {
                fill(&mut data, case.start(6) + 3 * i, &case.record(i, false));
            }
            for (j, buffer) in [1, 2, 0].into_iter().enumerate() {
                data[(BUFFERS + j) * BLOCK + 4 * i] = frame[buffer * MAX_PROBES + i][0];
            }
        }
    }
    let mut sources = Vec::new();
    for i in 0..TEXTURES.len() {
        let (x, y) = if i < 2 {
            (cols * TILE, rows * TILE)
        } else {
            (w, height)
        };
        let src = Surface::with_format(
            device,
            x as u32,
            y as u32,
            DXGI_FORMAT_R32G32B32A32_FLOAT,
            16,
            D3D12_RESOURCE_FLAG_NONE,
        )?;
        ensure!(src.bytes() == x * y * 16);
        ensure_frame_size(&data);
        sources.push((src, data.len() * 4));
        for at in 0..x * y {
            data.extend(match previous {
                Some(frame) if i == 3 => frame[BUFFER_TEXELS + at],
                _ => case.texel(i, at),
            });
        }
    }
    let targets = (0..2)
        .map(|_| Surface::new(device, w as u32, height as u32, true))
        .collect::<Result<Vec<_>>>()?;
    ensure!(targets[0].bytes() == pixels * 16);
    let storage_bytes = BUFFER_TEXELS * 16;
    let storage = h
        .uav_buffer(Pool::Bind, storage_bytes as u64)
        .context("typed output buffers")?;
    let initial = data.len() * 4;
    for i in 0..MAX_PROBES {
        data.extend(case.state(i));
    }
    data.resize(data.len() + MAX_PROBES * 8, POISON[0]);
    ensure_frame_size(&data);
    let poison = data.len() * 4;
    data.resize(data.len() + pixels * 4, POISON[0]);
    let count = BUFFER_TEXELS + 2 * pixels;
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("radiance upload")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (count * 16) as u64)
        .context("radiance readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: All table indices refer to the live, shader-visible heap.
    // Copy offsets are aligned and every resource stays live through execute.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if case == Case::Inline {
                    SHARED + 1
                } else {
                    UAV + OUTPUTS
                } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + i * stride,
        };
        for i in (0..SRV).chain((case == Case::Inline).then_some(SHARED)) {
            let typed = (BUFFERS..SRV).contains(&i);
            let (first, length) = if i == SHARED {
                (0, BUFFERS * BLOCK)
            } else if typed {
                (i * BLOCK / 4, MAX_PROBES)
            } else {
                (i * BLOCK, BLOCK)
            };
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: if typed {
                    DXGI_FORMAT_R32G32B32A32_FLOAT
                } else {
                    DXGI_FORMAT_R32_TYPELESS
                },
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: first as u64,
                        NumElements: length as u32,
                        Flags: if typed {
                            D3D12_BUFFER_SRV_FLAG_NONE
                        } else {
                            D3D12_BUFFER_SRV_FLAG_RAW
                        },
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(&upload, Some(&desc), at(i));
        }
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let read = D3D12_RESOURCE_STATE_COPY_SOURCE;
        l.ResourceBarrier(&[transition(&storage, D3D12_RESOURCE_STATE_COMMON, copy)]);
        l.CopyBufferRegion(&storage, 0, &upload, initial as u64, storage_bytes as u64);
        l.ResourceBarrier(&[transition(&storage, copy, write)]);
        for i in 0..3 {
            let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: (i * MAX_PROBES) as u64,
                        NumElements: MAX_PROBES as u32,
                        ..Default::default()
                    },
                },
            };
            device.CreateUnorderedAccessView(&storage, None, Some(&desc), at(UAV + i));
        }
        for (i, (src, offset)) in sources.iter().enumerate() {
            device.CreateShaderResourceView(&src.texture, None, at(SRV + i));
            l.CopyTextureRegion(
                &src.location(),
                0,
                0,
                0,
                &src.buffer(&upload, *offset),
                None,
            );
            l.ResourceBarrier(&[transition(
                &src.texture,
                copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        for (i, dst) in targets.iter().enumerate() {
            device.CreateUnorderedAccessView(&dst.texture, None, None, at(UAV + 3 + i));
            l.CopyTextureRegion(&dst.location(), 0, 0, 0, &dst.buffer(&upload, poison), None);
            l.ResourceBarrier(&[transition(&dst.texture, copy, write)]);
        }
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        l.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 4 * BIASES as u64);
        let range = case.range();
        let words = [0u32, 0, 0, 0, 0, TABLE as u32 * 32, range.start as u32, 0];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        l.Dispatch(range.len() as u32, 1, 1);
        l.ResourceBarrier(&[transition(&storage, write, read)]);
        l.CopyBufferRegion(&back, 0, &storage, 0, storage_bytes as u64);
        for (i, dst) in targets.iter().enumerate() {
            l.ResourceBarrier(&[transition(&dst.texture, write, read)]);
            let offset = storage_bytes + i * dst.bytes();
            l.CopyTextureRegion(&dst.buffer(&back, offset), 0, 0, 0, &dst.location(), None);
        }
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let result = std::slice::from_raw_parts(ptr.cast::<Texel>(), count).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}
