//! Offscreen activation from the 39f0e9aeb156a61c probe record onward.
//!
//! One 32-thread group per probe. Table 1 entry 10 holds 12-byte records
//! (13-bit x, 13-bit y, flags, then depth and packed normal). Every group
//! clears 128 elements per layer in entry 13, even for invalid depth.
//! Nonnegative ordered depth admits a probe. Lane zero reduces three
//! upstream score terms and writes (bin << 8) | count to entry 11. The
//! atomic on entry 14 adds the count, without consuming the old value.
//! This is a histogram, not an append queue. Independent ordering is safe
//! only for this addition and the disjoint packed words.
//!
//! These are *partial* writes. The replay supplies finite history and
//! two edge terms via b0[0] instead of reconstructing visibility, temporal
//! sampling, ray payloads and probe updates. Use only with ordinary bounded,
//! distinct views, a nonzero coordinate divisor and nonempty bin grid. The
//! private test compares just shared outputs, including typed clear words on
//! inactive probes. Neither test certifies a complete live replacement.

mod device;
pub(super) use device::synthetic_root;

use anyhow::{Context, Result, ensure};
use std::path::PathBuf;

const NATIVE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/probes.dxil"));
const POISON: u32 = 0xcafe_1234;
const WIDTH: usize = 240;
const HEIGHT: usize = 135;
const GRID: usize = WIDTH * HEIGHT;
const BIAS: usize = 4; // dwords in the raw descriptors
const RECORDS: usize = 8160;

#[derive(Clone, Copy, Debug)]
enum Pattern {
    Inactive,
    Sparse,
    Full,
}

struct Inputs {
    records: Vec<[u32; 3]>,
    scores: Vec<[f32; 3]>,
    layers: u32,
    pitch: usize,
    seed: u32,
    divisor: u32,
    floor: u32,
    offset: f32,
}

impl Inputs {
    fn new(n: usize, pattern: Pattern, layers: u32) -> Self {
        let mut records = Vec::new();
        let mut scores = Vec::new();
        for i in 0..n as u32 {
            let pixel = ((i * 71) & 8191) | (((i * 337) & 8191) << 13);
            let flags = (i & 63) << 26;
            let depth = match pattern {
                Pattern::Inactive => {
                    if i % 2 == 0 {
                        -1.0
                    } else {
                        f32::NAN
                    }
                }
                Pattern::Sparse if i % 5 != 0 => -1.0,
                _ => {
                    if i % 3 == 0 {
                        -0.0
                    } else {
                        1.0
                    }
                }
            };
            records.push([pixel | flags, depth.to_bits(), 0x00ff8080]);
            scores.push(match i % 4 {
                0 => [0., 0., 0.],
                1 => [0.125, 0.75, -0.25],
                2 => [0.75, 0., 0.5],
                _ => [0.125, 0., 1.5],
            });
        }
        Self {
            records,
            scores,
            layers,
            pitch: n + 1,
            seed: 0xaabb_ccdd,
            divisor: 1,
            floor: 0,
            offset: 0.,
        }
    }

    fn expected(&self, i: usize) -> Option<(usize, u32)> {
        let [packed, depth, _] = self.records[i];
        let depth = f32::from_bits(depth);
        if depth.is_nan() || depth < 0.0 {
            return None;
        }
        let [x, y] = [packed & 8191, (packed >> 13) & 8191];
        let [jx, jy] = jitter(x, y, self.seed);
        let tile = |v: u32, random: u32, limit: usize| {
            let at = ((v / self.divisor) as f32 / 16.0 - 0.5).max(0.);
            let up = at.fract() > random as f32 / 16777216.;
            (at as usize + usize::from(up)).min(limit - 1)
        };
        let bin = tile(y, jy, HEIGHT) * WIDTH + tile(x, jx, WIDTH);
        let [history, a, b] = self.scores[i];
        let edge = |value: f32| 0.5 * value.clamp(0., 1.);
        let score = history
            .max(self.floor as f32 * (1. / 96.))
            .max(edge(a))
            .max(edge(b));
        let cap = if packed & (1 << 26) == 0 { 96.0 } else { 88.0 };
        Some((bin, ((score + self.offset).clamp(0., 1.) * cap) as u32))
    }
}

fn jitter(x: u32, y: u32, seed: u32) -> [u32; 2] {
    let mut s = [x, y, seed].map(|v| {
        (v & 0xffffff)
            .wrapping_mul(12616645)
            .wrapping_add(1013904223)
    });
    for round in 0..2 {
        for i in 0..3 {
            let a = s[(i + 1) % 3] & 0xffffff;
            let b = s[(i + 2) % 3] & 0xffffff;
            s[i] = s[i].wrapping_add(a.wrapping_mul(b));
        }
        if round == 0 {
            s = s.map(|v| v ^ (v >> 12));
        }
    }
    [s[0] & 0xffffff, s[1] & 0xffffff]
}

#[test]
fn activation_boundaries() {
    assert_eq!(jitter(0, 0, 0), [15839167, 6603474]);
    assert_eq!(jitter(3840, 2160, 65535), [1112929, 11252655]);
    assert_eq!(jitter(8191, 1, u32::MAX), [3462920, 4756265]);
    let mut input = Inputs::new(4, Pattern::Inactive, 0);
    assert!((0..4).all(|i| input.expected(i).is_none()));
    input.records[0] = [0, (-0.0f32).to_bits(), 0];
    input.records[1] = [u32::MAX, 0, 0];
    assert_eq!(input.expected(0), Some((0, 0)));
    assert_eq!(input.expected(1), Some((GRID - 1, 33)));
    input.offset = 2.;
    assert_eq!(input.expected(0), Some((0, 96)));
    assert_eq!(input.expected(1), Some((GRID - 1, 88)));
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn probe_worklist() -> Result<()> {
    let run = device::Replay::new(None)?;
    for (n, pattern, layers) in [
        (32, Pattern::Inactive, 2),
        (33, Pattern::Sparse, 0),
        (RECORDS, Pattern::Sparse, 2),
        (RECORDS, Pattern::Full, 1),
        (1, Pattern::Inactive, 4097),
    ] {
        let mut input = Inputs::new(n, pattern, layers);
        if matches!(pattern, Pattern::Full) {
            input.floor = 96;
        }
        run.check(&input)?;
        if matches!(pattern, Pattern::Sparse) {
            input.seed = u32::MAX;
            input.divisor = 3;
            input.offset = -0.125;
            run.check(&input)?;
        }
    }
    // All counters preseeded, 8160 groups contending on a single bin.
    let mut input = Inputs::new(RECORDS, Pattern::Full, 0);
    input.floor = 96;
    input.divisor = 1024;
    run.check(&input)
}

#[test]
#[ignore = "requires private ordinary compute analysis pair for 39f0e9aeb156a61c"]
fn probe_reference() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_PROBE_DIR").context("private analysis directory")?,
    );
    let read = |extension: &str, digest: &str| -> Result<Vec<u8>> {
        let path = dir
            .join("39f0e9aeb156a61c-d872e031c00b3241e2082fe0c9521195")
            .with_extension(extension);
        vint_core::ensure_outside_repo(&path)?;
        let bytes = std::fs::read(path)?;
        ensure!(
            blake3::hash(&bytes).to_hex().as_str() == digest,
            "unexpected probe {extension}"
        );
        Ok(bytes)
    };
    let root = read(
        "rootsig",
        "0680a45c6e3ba05dc5a755e52ca43d97fbb9ae974f57927a27a8b065026cafa5",
    )?;
    let code = read(
        "dxil",
        "9daa585716dcf65d705f324516bfcc39e8fc6dab43558cc600f6cc07dcaef2e3",
    )?;
    let run = device::Replay::new(Some((&root, &code)))?;
    for layers in [0, 1, 3] {
        run.check(&Inputs::new(33, Pattern::Inactive, layers))?;
    }
    // One layer avoids the second-layer lighting path. Saturating the
    // history floor makes the synthetic scene's unknown scores irrelevant.
    for (offset, divisor) in [(-1.0, 1), (-0.5, 2), (0.0, 3)] {
        let mut input = Inputs::new(32, Pattern::Full, 1);
        input.floor = 96;
        input.offset = offset;
        input.divisor = divisor;
        run.check(&input)?;
    }
    // The history SRV is filled with negative depths. With no history
    // contribution the activation score is 1, even without a forced
    // floor. Mix inactive and active records in the same 4K dispatch.
    for pattern in [Pattern::Sparse, Pattern::Full] {
        let mut input = Inputs::new(RECORDS, pattern, 1);
        input.scores.fill([1., 0., 0.]);
        input.offset = -0.25;
        input.seed = 0x0012_3456;
        run.check(&input)?;
    }
    Ok(())
}

pub(crate) fn compare_placement(
    dir: &std::path::Path,
    original: &str,
    words: &[vint_shader::emit::UserData],
    baseline: &[u8],
    placed: &[u8],
) -> Result<()> {
    let (file, digest, promoted) = match original {
        "9daa585716dcf65d705f324516bfcc39e8fc6dab43558cc600f6cc07dcaef2e3" => (
            "39f0e9aeb156a61c-d872e031c00b3241e2082fe0c9521195.rootsig",
            "0680a45c6e3ba05dc5a755e52ca43d97fbb9ae974f57927a27a8b065026cafa5",
            None,
        ),
        "5429b5caa00920845b9ff45d8a0129a7ece26a7915967764de949ca36606f9c5" => (
            "39f0e9aeb156a61c-e17346f38fbbbcb2f18243bd38126e10.rootsig",
            "7e20c36c49a7d263d17845d5b3b992b3ae7bb5dde6e682abce5b3424a677cb41",
            Some(words),
        ),
        "ed51ba133a6a43d4b71832b1c3b4e5d2830a0f98adf618026d57c0f89a7b2d43" => (
            "39f0e9aeb156a61c-9e8bef211a1a147f70eedb75cb7528aa.rootsig",
            "7e20c36c49a7d263d17845d5b3b992b3ae7bb5dde6e682abce5b3424a677cb41",
            Some(words),
        ),
        _ => anyhow::bail!("unknown activation layout"),
    };
    let path = dir.join(file);
    vint_core::ensure_outside_repo(&path)?;
    let root = std::fs::read(path)?;
    ensure!(blake3::hash(&root).to_hex().as_str() == digest);
    let run = device::Replay::new(Some((&root, baseline)))?;
    let mut input = Inputs::new(RECORDS, Pattern::Sparse, 1);
    input.offset = -0.25;
    run.compare_placed(placed, &input, promoted)
}
