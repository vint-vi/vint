//! Synthetic inputs for 34fb51b8a0312e82. The private variant compares all
//! eleven outputs on the original root. The public variant also verifies
//! exact write coverage and a known temporal blend without any title data.
use super::{direct::TEMPORAL, probes::synthetic_root, replay::Surface};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const NATIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/temporal.dxil"));
const WIDTH: usize = 32;
const HEIGHT: usize = 16;
const PIXELS: usize = WIDTH * HEIGHT;
const SRV: usize = 8;
const UAV: usize = SRV + 20;
const OUTPUTS: usize = 11;
const SENTINEL: [u32; 4] = [0xc040_0000; 4];
const SHARED_VIEW: usize = 606_783;
const NULL_VIEW: usize = 999_999;
const TABLE1: usize = 128;
const BIASES: usize = 256;
const BLOCK: usize = 1024; // dwords
const FIRST_TEXTURE: usize = SRV * BLOCK;
const ENTRIES: [usize; 20] = [
    86,
    56,
    TABLE1 + 2,
    TABLE1 + 6,
    TABLE1 + 15,
    58,
    65,
    TABLE1 + 1,
    TABLE1 + 14,
    TABLE1 + 4,
    TABLE1 + 9,
    TABLE1 + 7,
    TABLE1 + 8,
    80,
    TABLE1 + 11,
    TABLE1 + 5,
    TABLE1 + 3,
    TABLE1 + 13,
    TABLE1 + 12,
    TABLE1 + 10,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Cut,
    History,
    Packed,
    TileClear,
    Disoccluded,
    Moving,
    Mixed,
    Inline,
    Sloped,
    Camera,
    Gloss,
    Bright,
    Probe { previous: u32, edge: bool },
    Stress(u32),
}

const TARGETED: [Case; 12] = [
    Case::Cut,
    Case::History,
    Case::Packed,
    Case::TileClear,
    Case::Disoccluded,
    Case::Moving,
    Case::Mixed,
    Case::Inline,
    Case::Sloped,
    Case::Camera,
    Case::Gloss,
    Case::Bright,
];

const STRESS_SEEDS: u32 = 128;

fn synthetic_cases() -> impl Iterator<Item = Case> {
    // Cover both packing switches, roughness rejection and normal rejection.
    let seeds = [0, 1, 2, 3, 4, 7, 10, 15];
    TARGETED
        .into_iter()
        .chain(seeds.into_iter().map(Case::Stress))
}

impl Case {
    fn dims(self) -> (usize, usize) {
        if matches!(self, Self::TileClear | Self::Packed) {
            (29, 13)
        } else {
            (WIDTH, HEIGHT)
        }
    }

    fn packed(self) -> bool {
        matches!(self, Self::Packed | Self::TileClear)
            || matches!(self, Self::Stress(seed) if seed & 1 != 0)
    }

    fn pack_spec(self) -> bool {
        matches!(self, Self::Packed | Self::Inline)
            || matches!(self, Self::Stress(seed) if seed & 2 != 0)
    }

    fn exposure(self) -> f32 {
        if matches!(self, Self::Mixed | Self::Moving) {
            0.5
        } else {
            1.
        }
    }

    fn inputs(self) -> Vec<u32> {
        let mut words = vec![0; FIRST_TEXTURE];
        // Seven distinct resources after t252. The three raw SRVs each
        // have a different byte offset. CBVs use 16-byte rows directly.
        for (slot, at) in [TABLE1 + 28, 123, TABLE1 + 27, 120, TABLE1, 23, 38]
            .into_iter()
            .enumerate()
        {
            words[at] = (slot + 1) as u32;
        }
        for (i, at) in ENTRIES.into_iter().enumerate() {
            words[at] = (SRV + i) as u32;
        }
        for i in 0..OUTPUTS {
            words[TABLE1 + 16 + i] = (UAV + i) as u32;
        }
        let (w, h) = self.dims();
        let [w, h] = [w, h].map(|v| v as f32);
        let main = BLOCK;
        words[main + 4..][..4].copy_from_slice(&[w, h, 1. / w, 1. / h].map(f32::to_bits));
        words[main + 8] = u32::from(self != Self::Cut);
        words[main + 11] = self.packed() as u32;
        words[main + 7 * 4 + 3] = 8f32.to_bits();
        words[main + 8 * 4 + 1..][..3].copy_from_slice(&[16, 16, 0.25f32.to_bits()]);
        words[main + 11 * 4 + 2] = 0.5f32.to_bits();
        words[main + 13 * 4 + 3] = if self == Self::Mixed {
            1f32.to_bits()
        } else {
            0
        };
        words[main + 16 * 4 + 2] = 8f32.to_bits();
        words[main + 23 * 4 + 2] = 1f32.to_bits(); // previous ray +Z
        words[main + 30 * 4 + 2] = 1f32.to_bits();
        words[main + 32 * 4..][..3].copy_from_slice(&[0.5 * w, 0.5 * h, 0.5].map(f32::to_bits));
        if self == Self::TileClear {
            words[2 * BLOCK + 157 * 4 + 2..][..2].fill(1);
        }
        words[3 * BLOCK + 29 * 4 + 3] = 1f32.to_bits(); // previous clip W
        if self == Self::Moving || self == Self::Mixed {
            words[4 * BLOCK + 9 * 4] = 0.5f32.to_bits();
        }
        words[4 * BLOCK + 42 * 4] = self.pack_spec() as u32;
        let cam = 5 * BLOCK + if self == Self::Inline { 4 } else { 1 };
        words[BIASES + 5..][..3].copy_from_slice(&[4, 8, 12]);
        if self == Self::Inline {
            let inline = |at: usize| 0x8000_0000 | (at / 4) as u32;
            words[TABLE1 + 28] = inline(main);
            words[TABLE1] = inline(cam);
            // The ordinary DXIL can read the clamped bias before it
            // selects the inline offset. Poison just that last dword.
            words.resize(BIASES + 2_097_152, 0);
            words[BIASES + 2_097_151] = 12;
        }
        words[cam + 2] = 1f32.to_bits(); // 1/(1-depth)
        if self == Self::Camera {
            words[cam + 4] = 0.4f32.to_bits();
            words[cam + 8] = 0.3f32.to_bits();
            words[main + 21 * 4] = 0.35f32.to_bits();
            words[main + 22 * 4 + 1] = 0.36f32.to_bits();
        }
        if self == Self::Gloss {
            words[main + 13 * 4 + 3] = 1f32.to_bits();
            words[main + 25 * 4] = 1f32.to_bits();
            words[main + 25 * 4 + 1] = 0.63f32.to_bits();
        }
        if self == Self::Bright {
            words[4 * BLOCK + 9 * 4] = 0.65f32.to_bits();
        }
        if let Self::Stress(seed) = self {
            // Offset the previous camera slightly. The previous clip
            // projection stays close enough to exercise the slow path.
            words[cam + 4] = 0.47f32.to_bits();
            words[cam + 8] = 0.31f32.to_bits();
            words[main + 21 * 4] = (0.47 + 0.012 * (seed % 6) as f32).to_bits();
            words[main + 22 * 4 + 1] = 0.304f32.to_bits();
            words[main + 13 * 4 + 3] = if seed & 4 != 0 { 1f32.to_bits() } else { 0 };
            words[main + 25 * 4] = 1f32.to_bits();
            words[main + 25 * 4 + 1] = 0.63f32.to_bits();
            words[4 * BLOCK + 9 * 4] = (0.15 + seed as f32 * 0.011).to_bits();
            words[main + 8 * 4 + 3] = if seed & 8 == 0 { 0.33f32.to_bits() } else { 0 };
            words[3 * BLOCK + 26 * 4] = (1f32 / 0.94).to_bits();
            words[3 * BLOCK + 27 * 4 + 1] = (1f32 / 0.62).to_bits();
            words[main + 8 * 4 + 1] = 3 + seed % 11;
            words[main + 8 * 4 + 2] = 4 + seed % 12;
        }
        words[cam + 12] = 1f32.to_bits(); // current ray +Z
        words[cam + 14] = 64f32.to_bits(); // far clear
        words[cam + 19..][..2].copy_from_slice(&[1. / w, 1. / h].map(f32::to_bits));
        words[6 * BLOCK + 2..][..2].copy_from_slice(&[2f32.to_bits(), 0.5f32.to_bits()]);
        words[7 * BLOCK + 3] = self.exposure().to_bits();
        words
    }

    fn flags(self, x: usize) -> u32 {
        ((x & 3) as u32) << 2
    }

    fn material(self, x: usize) -> u32 {
        if matches!(self, Self::Mixed | Self::Gloss) {
            (x % 4) as u32
        } else {
            0
        }
    }

    fn foreground(self, x: usize, y: usize) -> bool {
        if let Self::Probe { edge, .. } = self {
            return !edge || (x, y) != (10, 4);
        }
        !(x + 3 * y).is_multiple_of(13)
    }

    fn texel(self, texture: usize, x: usize, y: usize) -> [u32; 4] {
        let rgba = |r, g, b| [r, g, b, 0.0f32].map(f32::to_bits);
        if let Self::Probe { previous, .. } = self {
            match texture {
                // One sample on a flat plane, just right of a specular pixel.
                4 | 14 => return rgba(if (x, y) == (10, 4) { 0.5 } else { 0. }, 0., 0.),
                9 => return [previous, 0, 0, 0],
                _ => {}
            }
        }
        if let Self::Stress(seed) = self {
            // A reproducible value per seed, pixel and channel keeps the
            // four gathers consistent across all invocations and repeats.
            let random = |k: u32| {
                let mut z = seed.wrapping_mul(0xfead1325)
                    ^ (x as u32 + WIDTH as u32 * y as u32)
                    ^ k.wrapping_mul(0x8a5d14e3);
                z = (z ^ (z >> 16)).wrapping_mul(0x7feb352d);
                z = (z ^ (z >> 15)).wrapping_mul(0x846ca68b);
                (z ^ (z >> 16)) & 65535
            };
            let r = |k| random(k) as f32 / 65535.;
            let ox = (x as u32 * 61 + seed * 81) & 4095;
            let oy = (y as u32 * 117 + seed * 91) & 4095;
            // Feed the same normal into the current packed 12+12 input
            // and the previous frame's two-channel octahedral history.
            let oct = ox | (oy << 12);
            let material = (x as u32 / 8 + seed) % 4;
            match texture {
                2 => {
                    return rgba(
                        (oct & 255) as f32 / 255.,
                        ((oct >> 8) & 255) as f32 / 255.,
                        (oct >> 16) as f32 / 255.,
                    );
                }
                3 => return [random(3) & 255, 0, 0, 0],
                5 => return [0, material, 0, 0],
                6 => return rgba((r(6) - 0.35) * 1.1, (r(61) - 0.6) * 1.7, 0.),
                7 => return rgba(1.9 + 0.2 * r(7), 0., 0.),
                8 => return rgba(ox as f32 / 4095., oy as f32 / 4095., 0.),
                9 => return [(material << 6) | (random(9) & 63), 0, 0, 0],
                11 => return rgba(r(11), 1.8 + 0.4 * r(110), 0.),
                17 if random(17) & 3 == 0 => return [0; 4],
                4 | 10 | 14..=17 => {
                    let k = 100 * texture as u32;
                    return rgba(4. * r(k), 11. * r(k + 1), 0.85 * r(k + 2));
                }
                18 | 19 => return [random(texture as u32), 0, 0, 0],
                _ => {}
            }
        }
        match texture {
            0 => rgba(if self.foreground(x, y) { 0.5 } else { 0. }, 0., 0.),
            1 => [(x == 1) as u32, 0, 0, 0],
            2 if self == Self::Sloped => {
                let oct = ((x * 83 + y * 53) & 1023) | (((x * 37 + y * 41) & 1023) << 12);
                let channel = |shift: usize| ((oct >> shift) & 255) as f32 / 255.;
                rgba(channel(0), channel(8), channel(16))
            }
            2 => [0; 4], // decodes as -Z
            3 if self == Self::Gloss => [((x * 37 + y * 23) & 255) as u32, 0, 0, 0],
            3 => [0x7f, 0, 0, 0],
            4 if self == Self::Bright => rgba(x as f32 * 0.62, y as f32 * 0.37, 1.25),
            4 => rgba(0.125, 0.25, 0.375),
            5 => [0, self.material(x), 0, 0],
            6 if self == Self::Moving => rgba(if x < 10 { -12. } else { 0.25 }, 0.5, 0.),
            6 if matches!(self, Self::Sloped | Self::Bright | Self::Camera) => rgba(-0.3, 0.6, 0.),
            6 => [0; 4],
            7 if self == Self::Disoccluded => rgba(8., 0., 0.),
            7 if self == Self::Sloped => rgba(2. + ((x + 3 * y) % 7) as f32 * 0.032, 0., 0.),
            7 => rgba(-2., 0., 0.),
            8 if self == Self::Mixed && x < 6 => rgba(0.5, 0.5, 0.), // reject opposite normal
            8 => rgba(1., 1., 0.),
            9 if self == Self::Sloped => [((x + 3 * y) % 16) as u32, 0, 0, 0],
            9 => [(self.material(x) << 6) | 3, 0, 0, 0],
            10 if self == Self::Bright => rgba(9., 0.76 * x as f32, y as f32 * 0.38),
            11 if self == Self::Gloss => rgba(
                (x + 1) as f32 / 16.,
                if y.is_multiple_of(3) { 4. } else { 2. },
                0.,
            ),
            14 | 16 if self == Self::Bright => rgba(5.67, 1.43 * y as f32, 6.91),
            15 | 17 if self == Self::Bright => rgba(x as f32 * 0.69, (y + 1) as f32 * 2.23, 0.372),
            10 if self == Self::Moving => rgba(x as f32 / 16., y as f32 / 8., 8.),
            10 => rgba(0.75, 0.625, 0.875),
            11 => rgba(0.875, 2., 0.),
            12 => [0, self.flags(x), 0, 0],
            13 => rgba(0.25, 0., 0.),
            14 => rgba(0.25, 0.375, 0.125),
            15 => rgba(0.5, 0.75, 0.875),
            16 => rgba(0.5, 0.125, 0.25),
            17 if self == Self::Moving && (12..20).contains(&x) => [0; 4],
            17 => rgba(0.625, 0.75, 0.875),
            18 => [65535, 0, 0, 0],
            19 => [0; 4],
            _ => unreachable!(),
        }
    }

    fn check(self, data: &[[u32; 4]]) -> Result<()> {
        let (w, h) = self.dims();
        ensure!(data.len() == OUTPUTS * PIXELS);
        for (i, &value) in data.iter().enumerate() {
            let target = i / PIXELS;
            let scale = if target == 10 { 2 } else { 1 };
            let (x, y) = (i % WIDTH * scale, (i % PIXELS) / WIDTH * scale);
            let live = self.foreground(x, y) && !(self == Self::TileClear && x >= 16);
            let has_spec = live && self.flags(x) & 4 != 0;
            let written = x < w
                && y < h
                && match target {
                    0 | 2 => true,
                    1 | 10 => live,
                    3 => has_spec && self.pack_spec(),
                    4 => {
                        if live {
                            self.pack_spec()
                        } else {
                            self.packed()
                        }
                    }
                    5 => {
                        if live {
                            !self.pack_spec()
                        } else {
                            !self.packed()
                        }
                    }
                    6 => !self.packed(),
                    7 => self.packed(),
                    8 => has_spec,
                    9 => has_spec && !self.pack_spec(),
                    _ => unreachable!(),
                };
            ensure!(
                written == (value != SENTINEL),
                "{self:?} UAV {target} ({x},{y}) expected write={written}, got {value:x?}"
            );
            if !written {
                continue;
            }
            if target == 0 {
                let z: f32 = if !live {
                    64.
                } else if has_spec {
                    -2.
                } else {
                    2.
                };
                ensure!(
                    value == [z.to_bits(); 4],
                    "{self:?} depth at ({x},{y}) {value:x?}"
                );
            } else if !live {
                ensure!(value == [0; 4], "{self:?} clear at ({x},{y}) {value:x?}");
            }
        }
        // The center is lit and all four history taps have matching normals,
        // signed depth -2 and history count 3. Cuts and disocclusions must
        // leave current radiance intact. Otherwise blend with weight 3/4.
        if matches!(
            self,
            Self::Cut | Self::History | Self::Disoccluded | Self::Inline
        ) {
            let at = 4 * WIDTH + 8;
            let accepted = matches!(self, Self::History | Self::Inline);
            let expected = if accepted {
                [0.3125, 0.296875, 0.421875, 0.]
            } else {
                [0.125, 0.25, 0.375, 0.]
            };
            ensure!(
                data[6 * PIXELS + at] == expected.map(f32::to_bits),
                "{self:?} diffuse {:?} meta {:?}",
                data[6 * PIXELS + at].map(f32::from_bits),
                data[PIXELS + at]
            );
            ensure!(
                data[PIXELS + at][0] & 15 == if accepted { 4 } else { 1 },
                "{self:?} history count"
            );
        }
        Ok(())
    }
}

#[test]
fn temporal_fixture_maps_do_not_alias() {
    for case in synthetic_cases() {
        let words = case.inputs();
        for (texture, entry) in ENTRIES.into_iter().enumerate() {
            assert_eq!(words[entry], (SRV + texture) as u32);
        }
        for u in 0..OUTPUTS {
            assert_eq!(words[TABLE1 + 16 + u], (UAV + u) as u32);
        }
        assert!(case.foreground(8, 4));
        assert_eq!(words.len() * 4 % 512, 0);
    }
}

#[test]
#[ignore = "requires D3D12 SM 6.6 and no title files"]
fn synthetic_temporal() -> Result<()> {
    synthetic(None)
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn native_compact_temporal() -> Result<()> {
    synthetic(Some(false))
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn native_tile_order_temporal() -> Result<()> {
    synthetic(Some(true))
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn native_gi_constants_temporal() -> Result<()> {
    for tile in [false, true] {
        replay_compact(Some(tile), true)?;
    }
    Ok(())
}

fn synthetic(compact: Option<bool>) -> Result<()> {
    replay_compact(compact, false)
}

fn samplers() -> [D3D12_STATIC_SAMPLER_DESC; 2] {
    [0, 1].map(|i| D3D12_STATIC_SAMPLER_DESC {
        Filter: if i == 0 {
            D3D12_FILTER_MIN_MAG_MIP_POINT
        } else {
            D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT
        },
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxAnisotropy: 1,
        MaxLOD: 12.,
        ShaderRegister: i,
        ..Default::default()
    })
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn synthetic_hustler_temporal() -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let samplers = samplers();
    let root = synthetic_root(&h.device, &samplers)?;
    let (shader, passes) =
        super::direct::hustler::fixtures(&h.device, "34fb51b8a0312e82", &samplers)?;
    let create = |bytes| super::companion(&h.device, &root, bytes, "GI stability").context("PSO");
    let control = create(NATIVE)?;
    let stable = create(shader)?;
    for (previous, edge) in [(0, false), (0, true), (3, false), (7, false)] {
        let case = Case::Probe { previous, edge };
        let old = dispatch(h, &root, &control, case, None)?;
        let new = dispatch(h, &root, &stable, case, None)?;
        case.check(&old)?;
        case.check(&new)?;
        for uav in [0, 1, 2, 3, 4, 5, 7, 10] {
            let range = uav * PIXELS..(uav + 1) * PIXELS;
            ensure!(
                old[range.clone()] == new[range],
                "{case:?} changed UAV {uav}"
            );
        }
        let at = 4 * WIDTH + 9;
        let red = |out: &[[u32; 4]], uav: usize| f32::from_bits(out[uav * PIXELS + at][0]);
        ensure!(
            new[PIXELS + at][0] & 15 == previous + 1,
            "{case:?} history age"
        );
        let delta = red(&new, 6) - red(&old, 6);
        let expected = if edge || previous >= 7 {
            0.
        } else {
            0.5 / (17. * (previous + 1) as f32)
        };
        ensure!(
            (delta - expected).abs() < 1e-6,
            "{case:?} diffuse {delta} expected {expected}"
        );
        if previous == 0 {
            // The 16 black texels have zero rough-specular weight.
            let spec = red(&new, 8);
            ensure!(
                spec == if edge { 0. } else { 0.5 },
                "{case:?} specular {spec}"
            );
        }
        for (i, pass) in passes.iter().enumerate() {
            let actual = dispatch_with(h, &root, &stable, case, None, Some(pass))?;
            ensure!(actual == new, "{case:?} compact variant {i}");
        }
    }
    Ok(())
}

fn replay_compact(compact: Option<bool>, constants: bool) -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let samplers = samplers();
    let root = synthetic_root(&h.device, &samplers)?;
    let native =
        super::companion(&h.device, &root, NATIVE, "synthetic temporal").context("temporal PSO")?;
    let compact = compact
        .map(|tiled| {
            let create = if tiled {
                super::compact::Pass::tile_fixture
            } else {
                super::compact::Pass::fixture
            };
            let mut pass = create(&h.device, "34fb51b8a0312e82", &samplers)?;
            if constants {
                pass.enable_fixture_windows(&h.device, &samplers)?;
            }
            Ok::<_, anyhow::Error>(pass)
        })
        .transpose()?;
    for case in synthetic_cases() {
        let expected = dispatch(h, &root, &native, case, None)?;
        case.check(&expected)?;
        if let Some(pass) = &compact {
            let actual = dispatch_with(h, &root, &native, case, None, Some(pass))?;
            ensure!(actual == expected, "{case:?} compact temporal mismatch");
        }
    }
    let compare = compact.is_some().then_some(&native);
    sequence(h, &root, &native, compare, compact.as_ref())
}

#[test]
#[ignore = "requires private VINT_NATIVE_TEMPORAL_DIR and D3D12 SM 6.6"]
fn temporal_reference() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_TEMPORAL_DIR").context("private analysis directory")?,
    );
    let (signature, original) = TEMPORAL.read_control(&dir)?;
    let h = host().context("D3D12 adapter")?;
    // SAFETY: The pinned signature remains live through creation.
    let root = unsafe { h.device.CreateRootSignature(0, &signature)? };
    let create =
        |code| super::companion(&h.device, &root, code, "temporal replay").context("temporal PSO");
    let control = create(&original)?;
    let native = create(NATIVE)?;
    let mut failures = 0;
    for case in TARGETED
        .into_iter()
        .chain((0..STRESS_SEEDS).map(Case::Stress))
    {
        let expected = dispatch(h, &root, &control, case, None)?;
        let actual = dispatch(h, &root, &native, case, None)?;
        for (name, data) in [("control", &expected), ("native", &actual)] {
            if let Err(error) = case.check(data) {
                println!("{name} {case:?} failed {error}");
                failures += 1;
            }
        }
        for u in 0..OUTPUTS {
            let start = u * PIXELS;
            let mut diff = (0..PIXELS).filter(|i| expected[start + i] != actual[start + i]);
            if let Some(i) = diff.next() {
                failures += 1;
                println!(
                    "{case:?} UAV {u} {} mismatches first ({},{}) control {:x?} native {:x?}",
                    1 + diff.count(),
                    i % WIDTH,
                    i / WIDTH,
                    expected[start + i],
                    actual[start + i]
                );
            }
        }
    }
    sequence(h, &root, &native, Some(&control), None)?;
    ensure!(failures == 0, "{failures} temporal replay failures");
    println!(
        "Matched all {OUTPUTS} temporal outputs bitwise across {} targeted cases, {STRESS_SEEDS} seeds and a five-frame sequence",
        TARGETED.len()
    );
    Ok(())
}

// Feed the prior seven history surfaces back through a cut, accumulation,
// off-screen motion, recovery and another cut. The center should accumulate
// exactly one frame on either side of the motion and forget everything else.
fn sequence(
    h: &Host,
    root: &ID3D12RootSignature,
    native: &ID3D12PipelineState,
    control: Option<&ID3D12PipelineState>,
    compact: Option<&super::compact::Pass>,
) -> Result<()> {
    let mut history = None;
    let at = 4 * WIDTH + 8;
    for (i, case) in [
        Case::Cut,
        Case::History,
        Case::Moving,
        Case::History,
        Case::Cut,
    ]
    .into_iter()
    .enumerate()
    {
        let actual = dispatch_with(h, root, native, case, history.as_deref(), compact)?;
        if let Some(control) = control {
            let expected = dispatch(h, root, control, case, history.as_deref())?;
            for u in 0..OUTPUTS {
                let start = u * PIXELS;
                if let Some(j) = (0..PIXELS).find(|j| expected[start + j] != actual[start + j]) {
                    anyhow::bail!(
                        "history frame {i} {case:?} UAV {u} ({},{}) control {:x?} native {:x?}",
                        j % WIDTH,
                        j / WIDTH,
                        expected[start + j],
                        actual[start + j]
                    );
                }
            }
        }
        let accumulated = case == Case::History;
        let diffuse = if accumulated {
            [0.09375, 0.1875, 0.28125, 0.]
        } else {
            [0.125, 0.25, 0.375, 0.]
        };
        ensure!(
            actual[PIXELS + at][0] & 15 == 1 + u32::from(accumulated),
            "history frame {i} count"
        );
        ensure!(
            actual[6 * PIXELS + at] == diffuse.map(f32::to_bits),
            "history frame {i} diffuse {:?}",
            actual[6 * PIXELS + at].map(f32::from_bits)
        );
        history = Some(actual);
    }
    Ok(())
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
    history: Option<&[[u32; 4]]>,
) -> Result<Vec<[u32; 4]>> {
    dispatch_with(h, root, pso, case, history, None)
}

fn dispatch_with(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
    history: Option<&[[u32; 4]]>,
    compact: Option<&super::compact::Pass>,
) -> Result<Vec<[u32; 4]>> {
    let device = &h.device;
    let mut data = case.inputs();
    let mut textures = Vec::new();
    for t in 0..ENTRIES.len() {
        let half = matches!(t, 11 | 18 | 19);
        let w = if half { WIDTH / 2 } else { WIDTH };
        let h = if half { HEIGHT / 2 } else { HEIGHT };
        let format = if matches!(t, 1 | 3 | 5 | 12 | 18 | 19) {
            DXGI_FORMAT_R32G32B32A32_UINT
        } else {
            DXGI_FORMAT_R32G32B32A32_FLOAT
        };
        let src = Surface::with_format(
            device,
            w as u32,
            h as u32,
            format,
            16,
            D3D12_RESOURCE_FLAG_NONE,
        )?;
        ensure!(src.bytes() == w * h * 16);
        textures.push((src, data.len() * 4));
        for y in 0..h {
            for x in 0..w {
                // Full-resolution outputs and the upper-left half-resolution
                // rectangle are read back with the same padded row stride.
                let previous = match t {
                    7 => Some(0),   // signed depth
                    8 => Some(2),   // packed normals
                    9 => Some(1),   // history count, roughness, class
                    10 => Some(6),  // diffuse
                    15 => Some(8),  // specular
                    17 => Some(5),  // transmission
                    19 => Some(10), // half-resolution 6-5-5
                    _ => None,
                };
                let texel = if let Some((frame, u)) = history.zip(previous) {
                    let prior = frame[u * PIXELS + y * WIDTH + x];
                    if prior == SENTINEL { [0; 4] } else { prior }
                } else {
                    case.texel(t, x, y)
                };
                data.extend(texel);
            }
        }
    }
    let outputs = (0..OUTPUTS)
        .map(|_| Surface::new(device, WIDTH as u32, HEIGHT as u32, true))
        .collect::<Result<Vec<_>>>()?;
    let poison = data.len() * 4;
    let bytes = outputs[0].bytes();
    ensure!(bytes == PIXELS * 16);
    data.resize(data.len() + 4 * PIXELS, SENTINEL[0]);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("temporal upload")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (OUTPUTS * bytes) as u64)
        .context("temporal readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: Every upload and readback region is 512-byte aligned and in
    // bounds. All resources remain live through synchronous execution.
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
                    NULL_VIEW + 1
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
        let extra = (case == Case::Inline).then_some([SHARED_VIEW, NULL_VIEW]);
        for i in (0..SRV).chain(extra.into_iter().flatten()) {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: if i < SRV { (i * BLOCK) as u64 } else { 0 },
                        NumElements: if i == SHARED_VIEW {
                            FIRST_TEXTURE
                        } else {
                            BLOCK
                        } as u32,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(
                (i != NULL_VIEW).then_some(&upload),
                Some(&desc),
                at(i),
            );
        }
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        for (i, (src, offset)) in textures.iter().enumerate() {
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
        for (i, dst) in outputs.iter().enumerate() {
            device.CreateUnorderedAccessView(&dst.texture, None, None, at(UAV + i));
            l.CopyTextureRegion(&dst.location(), 0, 0, 0, &dst.buffer(&upload, poison), None);
            l.ResourceBarrier(&[transition(&dst.texture, copy, write)]);
        }
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        l.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 4 * BIASES as u64);
        let words = [0u32, 0, 0, 0, 0, TABLE1 as u32 * 32, 0, 0];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        if let Some(pass) = compact {
            let base = upload.GetGPUVirtualAddress();
            pass.bind_windows(
                &list,
                &words,
                &data,
                BIASES,
                case == Case::TileClear,
                |slot| {
                    if slot == SHARED_VIEW as u32 && case == Case::Inline {
                        Some((base, FIRST_TEXTURE as u64 * 4))
                    } else if (1..=4).contains(&slot) {
                        Some((base + u64::from(slot) * 4 * BLOCK as u64, 4 * BLOCK as u64))
                    } else {
                        None
                    }
                },
            )?;
        }
        // Pad to one complete 8x4-group tile in the compact fixtures.
        // The original bounds check rejects the extra pixels before any
        // image access, including with the 29x13 camera.
        let groups = (WIDTH as u32 / 8).next_multiple_of(if compact.is_some() { 8 } else { 1 });
        l.Dispatch(groups, HEIGHT as u32 / 4, 1);
        for (i, dst) in outputs.iter().enumerate() {
            l.ResourceBarrier(&[transition(
                &dst.texture,
                write,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            l.CopyTextureRegion(
                &dst.buffer(&back, i * bytes),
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
        let values = std::slice::from_raw_parts(ptr.cast::<[u32; 4]>(), OUTPUTS * PIXELS).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(values)
    }
}
