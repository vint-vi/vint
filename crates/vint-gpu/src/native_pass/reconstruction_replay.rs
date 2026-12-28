//! Offscreen replay of one classified indirect reconstruction dispatch.
//! Distinct input planes and poisoned output slots make unintended reads,
//! writes to skipped tiles and packed/unpacked routing errors observable.
use super::{direct::RECONSTRUCTION, probes::synthetic_root, replay::Surface};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const NATIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/reconstruction.dxil"));
type Texel = [u32; 4];
const POISON: Texel = [0xc0a0_0000; 4];
const SIDE: usize = 32;
const PIXELS: usize = SIDE * SIDE;
const TILES: [usize; 16] = [15, 0, 7, 5, 12, 3, 11, 8, 6, 13, 2, 4, 9, 1, 10, 14];
const B: usize = 128;
const BIASES: usize = 256;
const ARGS: usize = 512;
const BLOCK: usize = 1024; // words
const SHARED: usize = 606_783;
const RAW: [usize; 7] = [6, 8, 9, 11, 13, B, B + 2];
const ROWS: [usize; 5] = [99, 101, 103, B + 26, B + 27];
const TEXTURES: [usize; 20] = [
    21,
    27,
    34,
    36,
    39,
    44,
    51,
    63,
    64,
    75,
    89,
    93,
    B + 3,
    B + 7,
    B + 9,
    B + 10,
    B + 11,
    B + 12,
    B + 13,
    B + 15,
];
const LIST: usize = 1 + RAW.len() + ROWS.len();
const SRV: usize = LIST + 1;
const UAV: usize = SRV + TEXTURES.len();
const OUTPUTS: usize = 9;
const SEEDS: u32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Empty,
    Cut,
    Packed,
    History,
    Moving,
    MotionCorners,
    InvalidSelector,
    Disoccluded,
    Dark,
    Ring,
    Atmosphere,
    Water,
    Shore,
    Inline,
    Stress(u32),
    Chain(u32),
}

const CASES: [Case; 14] = [
    Case::Empty,
    Case::Cut,
    Case::Packed,
    Case::History,
    Case::Moving,
    Case::MotionCorners,
    Case::InvalidSelector,
    Case::Disoccluded,
    Case::Dark,
    Case::Ring,
    Case::Atmosphere,
    Case::Water,
    Case::Shore,
    Case::Inline,
];

fn fill(data: &mut [u32], at: usize, values: &[f32]) {
    for (out, &v) in data[at..at + values.len()].iter_mut().zip(values) {
        *out = v.to_bits();
    }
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

    fn varied(self) -> bool {
        matches!(self, Self::Moving | Self::Inline | Self::Stress(_))
    }

    fn packed(self) -> bool {
        matches!(self, Self::Packed | Self::Inline | Self::Shore) || self.seed() & 1 != 0
    }

    fn history(self) -> bool {
        !matches!(
            self,
            Self::Empty | Self::Cut | Self::Packed | Self::Ring | Self::Chain(0)
        ) && self.seed() & 32 == 0
    }

    fn base(self) -> usize {
        if self == Self::Cut {
            0
        } else {
            3 + self.seed() as usize % 7
        }
    }

    fn tiles(self) -> &'static [usize] {
        let count = match self {
            Self::Empty => 0,
            Self::Chain(_) => 16,
            Self::Stress(s) => 1 + s as usize % 16,
            _ => 10,
        };
        &TILES[..count]
    }

    fn address(self, binding: usize) -> usize {
        let slot = 1 + RAW
            .into_iter()
            .chain(ROWS)
            .position(|v| v == binding)
            .unwrap();
        let bias = if self == Self::Inline {
            4
        } else if slot <= RAW.len() {
            slot % 4
        } else {
            0
        };
        slot * BLOCK + bias
    }

    fn inputs(self) -> Vec<u32> {
        // The translated shader reads the shift map speculatively before
        // choosing the inline offset, even for a shared raw descriptor.
        let mut data = vec![
            0;
            if self == Self::Inline {
                BIASES + 2097152
            } else {
                SRV * BLOCK
            }
        ];
        for (i, binding) in RAW.into_iter().chain(ROWS).enumerate() {
            let slot = i + 1;
            let start = self.address(binding);
            if self == Self::Inline {
                data[binding] = 0x8000_0000 | (start / 4) as u32;
            } else {
                data[binding] = slot as u32;
                data[BIASES + slot] = ((start - slot * BLOCK) * 4) as u32;
            }
        }
        data[B + 1] = LIST as u32;
        for (i, entry) in TEXTURES.into_iter().enumerate() {
            data[entry] = (SRV + i) as u32;
        }
        for i in 0..OUTPUTS {
            data[B + 17 + i] = (UAV + i) as u32;
        }
        data[ARGS..ARGS + 3].copy_from_slice(&[self.tiles().len() as u32, 1, 1]);
        let list = LIST * BLOCK;
        data[list..list + BLOCK].fill(0xffff_ffff);
        for (i, &tile) in self.tiles().iter().enumerate() {
            let at = list + 4 * (TILES.len() + self.base() + i);
            data[at] = (((tile % 4) << 16) | tile / 4) as u32;
        }
        let a = |entry| self.address(entry);
        let varied = self.varied();
        let exposure: f32 = if varied { 1.25 } else { 1.0 };
        fill(&mut data, a(6), &[exposure, exposure.recip(), 0.72]);
        fill(&mut data, a(13), &[if varied { 0.875 } else { 1.0 }]);
        fill(&mut data, a(8) + 59, &[0.45, 0.21, 0.85]);
        fill(&mut data, a(8) + 66, &[0.65, 0.02, 0.87, 0.35]);
        let dark = self == Self::Shore || self.seed() & 4 != 0;
        fill(
            &mut data,
            a(8) + 145,
            if dark { &[0.0, -1.0] } else { &[0.21, 0.04] },
        );
        fill(&mut data, a(8) + 150, &[4.75, 0.35]);
        fill(&mut data, a(8) + 499, &[0.43, 0.64, 0.021]);
        fill(
            &mut data,
            a(9) + 310,
            &[0.71, 0.85, 0.87, 0.83, 0.49, 0.0, 0.15, 0.73, 0.52],
        );
        data[a(9) + 380] = 5 + self.seed();
        fill(&mut data, a(11) + 18, &[0.48, 0.17, 0.11, 0.75]);
        fill(&mut data, a(B) + 68, &[0.23, 0.61, -0.74]);
        fill(&mut data, a(B) + 75, &[0.65, 0.82, 0.44]);
        fill(
            &mut data,
            a(B + 2) + 4,
            &[0.93, 0.07, 0.22, -0.04, 0.96, -0.09, 0.21, 0.12, -0.85],
        );
        fill(&mut data, a(B + 2) + 14, &[8.0]);
        fill(
            &mut data,
            a(99) + 36,
            &[0.33, 0.23, -0.75, 0.0, -0.34, 0.81, 0.14],
        );
        fill(
            &mut data,
            a(103),
            &[-22.0, -26.0, 44.0, 52.0, -8.0, -6.0, 16.0, 12.0],
        );
        fill(
            &mut data,
            a(B + 26) + 132,
            &[
                0.061, 0.0, 0.0, 0.5, 0.0, 0.051, 0.0, 0.53, 0.0, 0.0, -0.21, 0.4,
            ],
        );
        fill(&mut data, a(B + 27) + 48, &[0.01, 0.07, -20.0]);
        self.settings(&mut data);
        data
    }

    fn settings(self, data: &mut [u32]) {
        let mut row = |i: usize, values: [f32; 4]| fill(data, self.address(101) + i * 4, &values);
        let reduced = self.seed() & 8 != 0;
        let [w, h] = if reduced { [30.0, 28.0] } else { [32.0, 32.0] };
        let parity = if self == Self::Ring {
            0
        } else {
            1 ^ (self.seed() >> 1 & 1)
        };
        row(24, [parity as f32, 0.0, 0.0, 0.0]);
        row(27, [1.0 / w, 1.0 / h, w, h]);
        row(28, [0.0, 0.0, w * 0.5, h * 0.5]);
        row(29, [0.0, 0.0, 0.0, if self.history() { 1.0 } else { 0.0 }]);
        row(35, [0.0, 0.0, 0.0, 0.41]);
        if self.seed() & 16 == 0 {
            row(42, [0.73, 0.11, 0.52, 0.0]);
            row(43, [0.23, 0.62, 0.71, 0.0]);
        }
        row(54, [0.6, 0.42, 0.9, 0.0]);
        row(55, [0.1, 0.5, 0.2, 0.0]);
        row(60, [0.2, 0.37, 0.41, 0.0]);
        row(61, [0.55, 0.42, 0.26, 0.0]);
        row(69, [0.75, 0.56, 0.87, 0.0]);
        row(71, [0.8, 0.37, 0.0, 0.0]);
        row(77, [0.0, 0.0, 0.31, 1.6]);
        row(79, [0.0, 0.0, 7.0, 0.22]);
        row(81, [0.0, 0.0, 0.033, 0.054]);
        row(82, [0.53, 0.72, 6400.0, 0.0]);
        row(83, [0.78, 0.18, 0.36, 0.0]);
        row(84, [0.0, 0.0, 0.0, 500.0]);
        row(112, [0.073, 0.018, 0.016, 0.3]);
        row(113, [0.016, 0.025, 0.038, 0.0]);
        let flags = match self {
            Self::Shore => 56,
            Self::Stress(s) => ((s >> 1) & 7) * 8,
            _ => 0,
        };
        row(115, [0.02, 0.06, 0.03, f32::from_bits(flags)]);
        row(116, [0.09, 0.01, 0.08, 0.0]);
        row(135, [0.0, 0.0, 0.0, 0.02]);
        row(145, [0.0, 0.0, 7.0, 16.0]);
        row(146, [0.0, 0.0, 0.0, 0.53]);
        row(
            150,
            [
                0.0,
                0.0,
                0.0,
                f32::from_bits(if self.packed() { 32 } else { 0 }),
            ],
        );
        row(161, [0.075, 0.08, 0.0, 0.0]);
        row(185, [f32::from_bits(4), f32::from_bits(4), 0.0, 0.0]);
    }

    fn depth(self, i: usize) -> f32 {
        match self {
            Self::Atmosphere => 32.0,
            Self::Water | Self::Shore | Self::Ring => 10.0,
            Self::Stress(_) => match self.random(i, 42) % 8 {
                0 => 32.0,
                1 => 9.25 + self.fraction(i, 41) * 2.0,
                _ => 0.7 + self.fraction(i, 43) * 0.7,
            },
            _ => 1.0,
        }
    }

    fn texel(self, binding: usize, plane: usize, i: usize) -> Texel {
        let f = |j| self.fraction(i + plane * PIXELS, j);
        let varied = self.varied();
        let channels = |j| [f(j), f(j + 1), f(j + 2), f(j + 3)];
        let rgba = if binding < B {
            channels(64 + binding as u32 * 4)
        } else {
            match binding - B {
                3 if varied || self == Self::Ring => channels(0),
                3 => [0.75, 0.25, 0.5, 0.0],
                7 if varied => channels(5).map(|v| v * 6.0),
                7 => [0.62, 0.75, 0.12, 0.0],
                9 if self == Self::MotionCorners && matches!(i, 0 | 255) => [2.0, 0.0, 0.0, 2.0],
                9 if varied => [
                    (f(10) - 0.5) * 0.25,
                    (f(11) - 0.5) * 0.18,
                    42.0,
                    if self.seed() & 8 != 0 {
                        (f(12) * 3.0).floor()
                    } else {
                        f(12)
                    },
                ],
                9 => [0.0, 0.0, 0.0, 1.0],
                10 if self == Self::InvalidSelector => {
                    let sub = [0, 1, 2, 3, 4, 54, 55, 65535][i % 8];
                    [sub as f32, if i % 3 == 0 { 0.0 } else { 1.0 }, 0.0, 0.0]
                }
                10 => {
                    let sub = if varied {
                        self.random(i, 13) as usize & 3
                    } else {
                        i % 4
                    };
                    let x = 2 * (i % (SIDE / 2)) + ((sub ^ (sub >> 1)) & 1);
                    let y = 2 * (i / (SIDE / 2)) + (sub >> 1);
                    let depth = if self == Self::Ring && ((i % 16) % 4 != 1 || (i / 16) % 4 != 1) {
                        1.0
                    } else {
                        self.depth(y * SIDE + x)
                    };
                    [sub as f32, depth, 0.0, 0.0]
                }
                11 if self == Self::Dark => [0.01, 0.03, 0.02, 1.0],
                11 if varied => channels(14),
                11 => [0.34, 0.61, 0.25, 1.0],
                12 if self == Self::Ring => {
                    let outer = i % 4 == 1 && (i / 16) % 4 == 1;
                    [if outer { 1.0 } else { 0.0 }, f(19), f(20), 0.0]
                }
                12 if varied || self == Self::InvalidSelector => channels(18).map(|v| v * v * 4.0),
                12 => [0.25, 0.5, 1.0, 0.0],
                13 if matches!(self, Self::Disoccluded | Self::Dark) => [0.125; 4],
                13 | 15 => [self.depth(i); 4],
                _ => unreachable!(),
            }
        };
        rgba.map(f32::to_bits)
    }

    fn check(self, values: &[Texel]) -> Result<()> {
        ensure!(values.len() == PIXELS * OUTPUTS);
        let mut retained = 0;
        let mut modified = 0;
        for i in 0..PIXELS {
            let xy = (i % SIDE, i / SIDE);
            let tile = xy.0 / 8 + (xy.1 / 8) * 4;
            let active = self.tiles().contains(&tile);
            let at = |slot: usize| values[(slot - 17) * PIXELS + i];
            for slot in 17..=25 {
                let written = match slot {
                    18 | 22 | 24 => self.packed(),
                    19 | 21 | 23 => !self.packed(),
                    _ => true,
                };
                ensure!(
                    at(slot) == POISON || (active && written),
                    "unexpected UAV {slot} write at {xy:?}"
                );
                if active && written {
                    ensure!(at(slot) != POISON, "missing UAV {slot} write at {xy:?}");
                }
            }
            if !active {
                continue;
            }
            ensure!(at(20) == [1.0f32.to_bits(); 4]);
            ensure!(at(if self.packed() { 18 } else { 21 }) == [0; 4]);
            let alpha = f32::from_bits(at(17)[3]);
            ensure!(
                (0.0..=1.0).contains(&alpha) && at(17)[3] == at(25)[3],
                "age at {xy:?}"
            );
            retained += usize::from(alpha > 0.0);
            if self == Self::MotionCorners {
                // A unique winner exactly two half-res texels away sends
                // history off-screen. Three away is outside the footprint.
                match xy {
                    (4, 4) | (26, 26) => ensure!(alpha == 0.0, "missed corner at {xy:?}"),
                    (6, 6) | (24, 24) => ensure!(alpha == 1.0, "leaked corner at {xy:?}"),
                    _ => {}
                }
            }
            if self == Self::Ring && xy == (6, 2) {
                // Only the optional (+/-2, 0) taps are red and match this depth.
                ensure!(f32::from_bits(at(23)[0]) > 0.0, "missing outer ring");
            }
            if !self.history() || self == Self::Disoccluded {
                ensure!(alpha == 0.0, "retained stale history at {xy:?}");
            }
            let (source, result) = if self.packed() { (24, 22) } else { (23, 19) };
            modified += usize::from(at(source) != at(result));
            if self.packed() {
                for slot in [source, result] {
                    ensure!(at(slot) == [at(slot)[0]; 4], "packed channels at {xy:?}");
                }
            } else {
                for slot in [source, result] {
                    ensure!(
                        at(slot)[3] == 0
                            && at(slot).map(f32::from_bits).into_iter().all(f32::is_finite),
                        "invalid UAV {slot} at {xy:?}"
                    );
                }
            }
            if self.depth(i) <= 8.0 {
                ensure!(
                    at(17) == at(25) && at(source) == at(result),
                    "unexpected post effect at {xy:?}"
                );
            }
            let phase = ((xy.1 & 1) << 1) | ((xy.0 ^ xy.1) & 1);
            let selector = (xy.0 / 2) % 4;
            if let Self::Chain(frame) = self {
                let expected = if phase == selector {
                    frame as f32 / 3.0
                } else {
                    0.0
                };
                ensure!(
                    alpha == expected,
                    "history age at {xy:?}: {alpha} vs {expected}"
                );
            }
            if matches!(self, Self::Cut | Self::Packed) {
                let expected = if self.packed() {
                    [0x8401_0040; 4]
                } else {
                    [0.25, 0.5, 1.0, 0.0].map(f32::to_bits)
                };
                if phase == selector {
                    ensure!(
                        at(source) == expected,
                        "centre color at {xy:?}: {:x?}",
                        at(source)
                    );
                }
            }
            if matches!(self, Self::Water | Self::Shore) {
                ensure!(at(25)[..3] == [0; 3], "water transmission at {xy:?}");
            }
        }
        if matches!(
            self,
            Self::Moving | Self::Inline | Self::Dark | Self::History | Self::Chain(1..)
        ) {
            ensure!(retained > 0, "history not exercised");
        }
        if matches!(self, Self::Atmosphere | Self::Water | Self::Shore) {
            ensure!(modified > 0, "post effect not exercised");
        }
        Ok(())
    }
}

#[test]
fn reconstruction_fixture_coverage() {
    for case in CASES.into_iter().chain((0..SEEDS).map(Case::Stress)) {
        let data = case.inputs();
        assert_eq!(data[ARGS] as usize, case.tiles().len());
        let mut seen = [false; 16];
        for (index, &tile) in case.tiles().iter().enumerate() {
            let word = data[LIST * BLOCK + 4 * (TILES.len() + case.base() + index)];
            assert_eq!((word >> 16) + 4 * (word & 65535), tile as u32);
            assert!(!std::mem::replace(&mut seen[tile], true));
        }
    }
    // Each 8x8 full-res group addresses four half-res centres per
    // axis. Even the optional outer taps must have one shared owner.
    let mut owners = [0; 64];
    for local in 0..64 {
        for dx in -2..=2 {
            for dy in -2..=2 {
                let x = (local % 8) / 2 + dx + 2;
                let y = (local / 8) / 2 + dy + 2;
                assert!((0..8).contains(&x) && (0..8).contains(&y));
                owners[(x * 8 + y) as usize] += 1;
            }
        }
    }
    assert!(owners.into_iter().all(|n| n >= 4));
}

#[test]
#[ignore = "requires D3D12 shader model 6.6"]
fn synthetic_reconstruction() -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let samplers = [0, 1, 2, 3].map(|slot| {
        let mode = if slot == 1 {
            D3D12_TEXTURE_ADDRESS_MODE_WRAP
        } else {
            D3D12_TEXTURE_ADDRESS_MODE_CLAMP
        };
        D3D12_STATIC_SAMPLER_DESC {
            Filter: match slot {
                0 => D3D12_FILTER_MIN_MAG_MIP_POINT,
                2 => D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                _ => D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            },
            AddressU: mode,
            AddressV: mode,
            AddressW: mode,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            ShaderRegister: slot,
            MaxAnisotropy: 1,
            MaxLOD: 12.0,
            ..Default::default()
        }
    });
    let root = synthetic_root(&h.device, &samplers)?;
    replay(h, &root, None)
}

#[test]
#[ignore = "requires private VINT_NATIVE_RECONSTRUCTION_DIR and D3D12 SM 6.6"]
fn reconstruction_reference() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_RECONSTRUCTION_DIR").context("private analysis directory")?,
    );
    let (signature, original) = RECONSTRUCTION.read_control(&dir)?;
    let h = host().context("D3D12 adapter")?;
    // SAFETY: The exact pinned signature lives through root creation.
    let root = unsafe { h.device.CreateRootSignature(0, &signature)? };
    let control = super::companion(&h.device, &root, &original, "translated reconstruction")
        .context("control PSO")?;
    replay(h, &root, Some(&control))
}

fn replay(
    h: &Host,
    root: &ID3D12RootSignature,
    control: Option<&ID3D12PipelineState>,
) -> Result<()> {
    let native =
        super::companion(&h.device, root, NATIVE, "native reconstruction").context("native PSO")?;
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
        ..Default::default()
    };
    let mut signature = None;
    // SAFETY: No root arguments. The signature reads one dispatch triplet.
    unsafe {
        h.device.CreateCommandSignature(
            &D3D12_COMMAND_SIGNATURE_DESC {
                ByteStride: 12,
                NumArgumentDescs: 1,
                pArgumentDescs: &argument,
                NodeMask: 0,
            },
            None::<&ID3D12RootSignature>,
            &mut signature,
        )?;
    }
    let signature = signature.context("dispatch signature")?;
    let seeds = if control.is_some() { SEEDS } else { 8 };
    let mut failures = 0;
    let mut previous = None;
    for case in CASES
        .into_iter()
        .chain((0..seeds).map(Case::Stress))
        .chain([0, 1, 2, 3, 0, 1].map(Case::Chain))
    {
        let input = previous.as_deref();
        let actual = dispatch(h, root, &native, &signature, case, input)?;
        if let Some(control) = control {
            let expected = dispatch(h, root, control, &signature, case, input)?;
            for slot in 0..OUTPUTS {
                let mut changed =
                    (slot * PIXELS..(slot + 1) * PIXELS).filter(|&i| actual[i] != expected[i]);
                if let Some(i) = changed.next() {
                    if failures < 20 {
                        println!(
                            "{case:?} UAV {} changed {} at ({},{}) control {:x?} native {:x?}",
                            slot + 17,
                            1 + changed.count(),
                            i % SIDE,
                            (i % PIXELS) / SIDE,
                            expected[i],
                            actual[i]
                        );
                    }
                    failures += 1;
                }
            }
            if let Err(err) = case.check(&expected) {
                if failures < 20 {
                    println!("{case:?} control: {err}");
                }
                failures += 1;
            }
        }
        if let Err(err) = case.check(&actual) {
            if failures < 20 {
                println!("{case:?} native: {err}");
            }
            failures += 1;
        }
        if matches!(case, Case::Chain(_)) {
            previous = Some(actual);
        }
    }
    ensure!(
        failures == 0,
        "{failures} reconstruction comparison failures"
    );
    if control.is_some() {
        println!(
            "All {OUTPUTS} reconstruction UAVs matched bitwise across {} fixtures, {seeds} seeds and a six-frame sequence",
            CASES.len()
        );
    }
    Ok(())
}

struct Source {
    texture: Surface,
    planes: Vec<(usize, D3D12_SUBRESOURCE_FOOTPRINT)>,
}

fn source(
    device: &ID3D12Device,
    case: Case,
    binding: usize,
    previous: Option<&[Texel]>,
    data: &mut Vec<u32>,
) -> Result<Source> {
    let (width, height, layers, mips) = match binding {
        36 => (16, 16, 7, 1),
        75 => (64, 64, 2, 1),
        89 => (32, 1, 1, 1),
        44 | 64 => (32, 16, 1, 2),
        k if k < B => (16, 16, 1, 1),
        k if matches!(k - B, 3 | 9 | 10 | 12) => (16, 16, 1, 1),
        _ => (32, 32, 1, 1),
    };
    let format = DXGI_FORMAT_R32G32B32A32_FLOAT;
    let mut texture = None;
    // SAFETY: All inputs use uncompressed planes of one format, with
    // explicitly aligned buffer offsets and row pitches for every mip.
    unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: if binding == 89 {
                    D3D12_RESOURCE_DIMENSION_TEXTURE1D
                } else {
                    D3D12_RESOURCE_DIMENSION_TEXTURE2D
                },
                Width: width as u64,
                Height: height,
                DepthOrArraySize: layers,
                MipLevels: mips,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut texture,
        )?;
    }
    let mut planes = Vec::new();
    for n in 0..layers * mips {
        let w = width >> (n % mips);
        let h = height >> (n % mips);
        let footprint = D3D12_SUBRESOURCE_FOOTPRINT {
            Format: format,
            Width: w,
            Height: h,
            Depth: 1,
            RowPitch: w * 16,
        };
        ensure!(
            footprint
                .RowPitch
                .is_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT)
        );
        let at = data
            .len()
            .next_multiple_of(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize / 4);
        data.resize(at, 0);
        planes.push((at * 4, footprint));
        for i in 0..(w * h) as usize {
            let texel = match previous {
                Some(frame) if binding == B + 7 => frame[(23 - 17) * PIXELS + i],
                Some(frame) if binding == B + 11 => frame[i],
                _ => case.texel(binding, n as usize, i),
            };
            data.extend(texel);
        }
    }
    Ok(Source {
        texture: Surface {
            texture: texture.context("replay texture")?,
            footprint: planes[0].1,
        },
        planes,
    })
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    signature: &ID3D12CommandSignature,
    case: Case,
    previous: Option<&[Texel]>,
) -> Result<Vec<Texel>> {
    let device = &h.device;
    let mut data = case.inputs();
    let sources = TEXTURES
        .into_iter()
        .map(|binding| source(device, case, binding, previous, &mut data))
        .collect::<Result<Vec<_>>>()?;
    let targets = (0..OUTPUTS)
        .map(|_| Surface::new(device, SIDE as u32, SIDE as u32, true))
        .collect::<Result<Vec<_>>>()?;
    let poison = data.len() * 4;
    ensure!(poison.is_multiple_of(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT as usize));
    data.resize(data.len() + PIXELS * 4, POISON[0]);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("reconstruction upload")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (OUTPUTS * PIXELS * 16) as u64)
        .context("reconstruction readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: Descriptor heap, resources and signature stay live through
    // execution. The typed tile list, root tables and one dispatch record
    // occupy disjoint ranges of the same read-only upload buffer.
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
            let typed = i == LIST;
            let (first, length) = if i == SHARED {
                (0, LIST * BLOCK)
            } else if typed {
                (i * BLOCK / 4, BLOCK / 4)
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
        for (i, src) in sources.iter().enumerate() {
            let tex = &src.texture;
            device.CreateShaderResourceView(&tex.texture, None, at(SRV + i));
            for (n, &(offset, footprint)) in src.planes.iter().enumerate() {
                let mut dst = tex.location();
                dst.Anonymous.SubresourceIndex = n as u32;
                let mut placed = tex.buffer(&upload, offset);
                placed.Anonymous.PlacedFootprint.Footprint = footprint;
                l.CopyTextureRegion(&dst, 0, 0, 0, &placed, None);
            }
            l.ResourceBarrier(&[transition(
                &tex.texture,
                copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        for (i, dst) in targets.iter().enumerate() {
            device.CreateUnorderedAccessView(&dst.texture, None, None, at(UAV + i));
            l.CopyTextureRegion(&dst.location(), 0, 0, 0, &dst.buffer(&upload, poison), None);
            l.ResourceBarrier(&[transition(&dst.texture, copy, write)]);
        }
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        l.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 4 * BIASES as u64);
        let words = [0u32, 0, 0, 0, 0, B as u32 * 32, 0, case.base() as u32];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        l.ExecuteIndirect(signature, 1, &upload, (ARGS * 4) as u64, None, 0);
        for (i, dst) in targets.iter().enumerate() {
            l.ResourceBarrier(&[transition(
                &dst.texture,
                write,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            l.CopyTextureRegion(
                &dst.buffer(&back, i * dst.bytes()),
                0,
                0,
                0,
                &dst.location(),
                None,
            );
        }
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let result = std::slice::from_raw_parts(ptr.cast::<Texel>(), PIXELS * OUTPUTS).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}
