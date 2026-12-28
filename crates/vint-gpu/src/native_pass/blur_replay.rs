//! Replay the two separable blur passes on fresh RGBA32F surfaces. Check
//! guards and an independent scalar filter even without translated PSOs.
use super::{
    direct::{BLUR_X, BLUR_Y, WAVE_BLUR},
    probes::synthetic_root,
    replay::Surface,
};
use crate::{
    host::{Host, host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const CODE: [&[u8]; 2] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/blur_x.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/blur_y.dxil")),
];

const TABLE0: usize = 8;
const TABLE1: usize = 192;
const BIASES: usize = 256;
const BLOCK: usize = 512; // dwords per raw SRV
const SHARED: usize = 606_783;
const LAST_BIAS: usize = 2_097_151;
const EXPOSURE: usize = 4;
const INPUT: usize = 5;
const OUTPUT: usize = 6;
const GUARD: u32 = (-3f32).to_bits();

#[derive(Clone, Copy, Debug)]
enum Pattern {
    Black,
    Pulses,
    Ties,
    Signed,
    Boundary,
    Limit,
    Exceptional,
    Seed(u32),
}

#[derive(Clone, Copy, Debug)]
struct Case {
    size: [usize; 2],
    level: usize,
    pattern: Pattern,
    exposure: f32,
    pre: f32,
}

fn cases() -> impl Iterator<Item = Case> {
    use Pattern::*;
    [
        ([23, 13], 0, Black, 0., 2.),
        ([1, 1], 4, Ties, 0., 1.),
        ([19, 17], 3, Pulses, 0., 0.25),
        ([19, 17], 3, Pulses, 0.75, 0.25),
        ([32, 16], 1, Ties, 0., 1.),
        ([17, 9], 2, Signed, 0., 2.),
        ([16, 8], 1, Boundary, 0.8125, 0.375),
        ([3, 5], 2, Seed(8), 0.03125, 1.5),
        ([29, 21], 0, Seed(25), 0., 0.125),
        ([29, 21], 0, Seed(25), 0.375, 0.125),
        ([120, 67], 4, Seed(23), 1.3125, 3.625),
    ]
    .into_iter()
    .map(|(size, level, pattern, exposure, pre)| Case {
        size,
        level,
        pattern,
        exposure,
        pre,
    })
}

impl Case {
    // Poison beyond the logical extent and keep at least six extra texels
    // after the final group. Physical pitch and upload offsets stay aligned.
    fn extent(self) -> [usize; 2] {
        let [x, y] = self.size;
        [
            (x.next_multiple_of(8) + 8).next_multiple_of(16),
            y.next_multiple_of(8) + 8,
        ]
    }

    fn texel(self, x: usize, y: usize) -> [f32; 4] {
        let [w, h] = self.size;
        if x >= w || y >= h {
            return [999., 1500., 4088., 13.];
        }
        let black = [0., 0., 0., 17.];
        match self.pattern {
            Pattern::Black => black,
            Pattern::Pulses if x == 0 || y + 1 == h => [0., 1., 0., 0.],
            Pattern::Pulses if x + 1 == w || y == 0 => [0., 0., 7., 0.],
            Pattern::Pulses if x == 8 && y == 7 => [3., 0., 0., 0.],
            Pattern::Pulses => black,
            Pattern::Ties => {
                let n = ((x + 3 * y) % 8) as f32;
                [
                    1. + (2. * n + 1.) / 2048.,
                    (n + 0.5) / 16_777_216.,
                    64. - n / 64.,
                    n,
                ]
            }
            Pattern::Signed => match (3 * x + 7 * y) % 5 {
                0 => [-0., 0., -0., 1.],
                1 => [-1., 0., 0., 1.],
                2 => [0., -0.25, 0., 1.],
                3 => [0., 0., -16., 1.],
                _ => [-65_504., -2., 0., 0.],
            },
            Pattern::Limit => [65_504., -65_504., 65_504., 1.],
            Pattern::Exceptional => {
                // Mix finite, overflowing and non-finite encoded half lanes.
                let v = [
                    f32::INFINITY,
                    -f32::INFINITY,
                    f32::from_bits(0xffc0_e000),
                    98_304.,
                    -98_304.,
                    0.,
                    1.,
                ];
                [v[(x + y) % 7], v[(x + y + 3) % 7], v[(x + y + 6) % 7], 1.]
            }
            Pattern::Seed(_) | Pattern::Boundary => {
                // Isolate pixel (724, 63) from the 960x540 replay. Its +3
                // red tap is one float32 step below a half rounding tie.
                let (seed, x, y) = match self.pattern {
                    Pattern::Seed(seed) => (seed, x, y),
                    _ => (1024, x + 716, y + 56),
                };
                let mut state = seed ^ (x as u32).wrapping_mul(0x9e37_79b9) ^ ((y as u32) << 16);
                let mut value = || {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    // Finite HDR, including half subnormals and rounding boundaries.
                    f32::from_bits(((104 + state % 37) << 23) | (state & 0x007f_ffff))
                };
                if (x + 3 * y).is_multiple_of(5) {
                    black
                } else {
                    [value(), value(), value(), value()]
                }
            }
        }
    }

    fn words(self, inline: bool) -> Vec<u32> {
        let mut data = vec![0; EXPOSURE * BLOCK];
        data[TABLE0 + 159] = EXPOSURE as u32;
        data[TABLE1 + 1] = INPUT as u32;
        data[TABLE1 + 2] = OUTPUT as u32;
        // Raw scale and dimensions have distinct shifts. The constants view
        // ignores the shift entirely. Inline all three at nonzero offsets.
        data[BIASES + 1..=BIASES + 3].copy_from_slice(&[12, 4, 8]);
        let mut view = |index: usize, slot: usize, shift: usize| {
            if inline {
                let at = slot * BLOCK + slot * 4;
                data[index] = 0x8000_0000 | (at / 4) as u32;
                at
            } else {
                data[index] = slot as u32;
                slot * BLOCK + shift
            }
        };
        let scale = view(TABLE0 + 38, 1, 3);
        let dimensions = view(TABLE1, 2, 1) + self.level * 8;
        let settings = view(TABLE1 + 3, 3, 0);
        data[scale] = self.pre.to_bits();
        data[scale + 1] = self.pre.recip().to_bits();
        data[dimensions..dimensions + 2].copy_from_slice(&self.size.map(|v| v as u32));
        data[settings + 3 * 4 + 2] = if self.exposure == 0. { 0 } else { 7 };
        if inline {
            // Control reads the bounded shift before selecting its inline base.
            data.resize(BIASES + LAST_BIAS + 1, 0);
            data[BIASES + LAST_BIAS] = 28;
        }
        data
    }

    fn filter(self, axis: usize, xy: [usize; 2]) -> [f32; 4] {
        // Exact binary16 coefficients. Round after each tap in the guest's
        // alternating order, keeping the exposure weight in the fourth lane.
        const WEIGHTS: [f32; 7] = [
            0.18249512,
            0.16442871,
            0.12011719,
            0.07116699,
            0.034210205,
            0.013336182,
            0.004219055,
        ];
        let mut sum = [0.; 4];
        for d in [0isize, 1, -1, 2, -2, 3, -3, 4, -4, 5, -5, 6, -6] {
            let mut pos = xy;
            pos[axis] = pos[axis].saturating_add_signed(d).min(self.size[axis] - 1);
            let [r, g, b, _] = self.texel(pos[0], pos[1]).map(|v| v * self.pre);
            if r == 0. && g == 0. && b == 0. {
                continue;
            }
            let luma = b.mul_add(0.0721, r.mul_add(0.2125, g * 0.7154));
            let q = luma.mul_add(self.exposure, 1.).recip();
            let sample = [r, g, b].map(|v| half(v * q * self.pre.recip()));
            let weight = WEIGHTS[d.unsigned_abs()];
            for (s, v) in sum.iter_mut().zip(sample.into_iter().chain([half(q)])) {
                *s = half(v.mul_add(weight, *s));
            }
        }
        let norm = half(sum[3].max(half(0.0001)).recip());
        // Blue is an unrounded float product on the original store.
        [half(sum[0] * norm), half(sum[1] * norm), sum[2] * norm, 1.]
    }

    fn check(self, axis: usize, result: &[[u32; 4]]) -> Result<()> {
        let [pitch, rows] = self.extent();
        ensure!(result.len() == pitch * rows);
        let [w, h] = self.size;
        for (i, &bits) in result.iter().enumerate() {
            let (x, y) = (i % pitch, i / pitch);
            if x >= w || y >= h {
                ensure!(
                    bits == [GUARD; 4],
                    "{self:?} wrote guard ({x},{y}) {bits:x?}"
                );
                continue;
            }
            let pixel = bits.map(f32::from_bits);
            if matches!(self.pattern, Pattern::Boundary) && axis == 0 && (x, y) == (8, 7) {
                ensure!(bits[0] == 0x4146_e000, "rounded red twice: {bits:x?}");
            }
            ensure!(
                pixel[3] == 1. && pixel.iter().all(|v| v.is_finite()),
                "{self:?} invalid ({x},{y}) {pixel:?}"
            );
            if w <= 120 {
                let expected = self.filter(axis, [x, y]);
                // Only the independent CPU estimate allows reciprocal error.
                // Both GPU comparisons below always check all four words exactly.
                for (a, b) in pixel.into_iter().zip(expected) {
                    ensure!(
                        (a - b).abs() <= b.abs() * 0.004 + 0.000_001,
                        "{self:?} axis {axis} ({x},{y}) {pixel:?} CPU {expected:?}"
                    );
                }
            }
        }
        Ok(())
    }
}

// Binary16 quantization for the finite, in-range fixture values. Fix the
// exponent at -14 in the subnormal interval, giving steps of 2^-24.
fn half(v: f32) -> f32 {
    let exponent = (v.abs().to_bits() >> 23).max(113);
    let step = f32::from_bits((exponent - 10) << 23);
    (v / step).round_ties_even() * step
}

#[test]
fn wave_blur_finite_bounds_and_rounding_grid() {
    let widen = |h: u32| {
        if h < 1024 {
            h as f32 / 16_777_216.
        } else {
            f32::from_bits(0x3800_0000 + (h << 13))
        }
    };
    // Positive coefficients make the recurrence monotone in the absolute
    // values. Bound even a first tap rounded up to the next half.
    let weights = [12759, 12611, 12208, 11406, 10337, 8916, 7250].map(widen);
    let mut upper = 11_960.;
    assert!(65_504. * weights[0] <= upper);
    for &w in &weights[1..] {
        for _ in 0..2 {
            let next = 65_504f32.mul_add(w, upper);
            assert!(next < 65_520.);
            upper = half(next);
        }
    }
    assert_eq!(upper, 65_376.);

    // Every half tie in range and the f32 neighbours on either side.
    for h in 0..0x7bff {
        let midpoint = ((widen(h) + widen(h + 1)) * 0.5).to_bits();
        for m in [widen(h).to_bits(), midpoint - 1, midpoint, midpoint + 1] {
            let step = f32::from_bits(((m & 0x7f80_0000) + 0x0680_0000).max(0x3f00_0000));
            let x = f32::from_bits(m);
            let rounded = (x + step) - step;
            assert_eq!(rounded.to_bits(), half(x).to_bits());
            assert_eq!(rounded.to_bits() | 0x8000_0000, half(-x).to_bits());
        }
    }
}

#[test]
fn blur_filter_and_halos() {
    assert_eq!(half(1. + 1. / 2048.), 1.);
    assert_eq!(half(1. + 3. / 2048.), 1. + 2. / 1024.);
    for c in cases() {
        let [pitch, rows] = c.extent();
        assert_eq!(pitch * rows * 16 % 512, 0);
        assert_eq!(c.words(false).len(), EXPOSURE * BLOCK);
        if matches!(c.pattern, Pattern::Boundary) {
            assert_eq!(c.filter(0, [8, 7])[0].to_bits(), 0x4146_e000);
        }
        if matches!(c.pattern, Pattern::Pulses) && c.exposure == 0. {
            for axis in 0..2 {
                let mut xy = [8, 7];
                xy[axis] += 6;
                assert!(c.filter(axis, xy)[0] > 0.);
                assert_eq!(c.filter(axis ^ 1, xy)[0], 0.);
                xy[axis] += 1;
                assert_eq!(c.filter(axis, xy)[0], 0.);
            }
        }
    }
}

#[test]
#[ignore = "requires D3D12 SM 6.6 and wave64, no title files"]
fn synthetic_blur() -> Result<()> {
    let h = host().context("D3D12 adapter")?;
    let root = synthetic_root(&h.device, &[])?;
    for (axis, code) in CODE.into_iter().enumerate() {
        replay(h, &root, axis, code, None)?;
        wave_blur(h, &root, axis, None)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires private translated VINT_NATIVE_BLUR_DIR and wave64 control"]
fn blur_reference() -> Result<()> {
    let dir = PathBuf::from(
        std::env::var_os("VINT_NATIVE_BLUR_DIR").context("private analysis directory")?,
    );
    let h = host().context("D3D12 adapter")?;
    for (axis, program) in [&BLUR_X, &BLUR_Y].into_iter().enumerate() {
        let (root, control) = program.read_control(&dir)?;
        // SAFETY: Pinned bytes remain live until signature creation returns.
        let root = unsafe { h.device.CreateRootSignature(0, &root)? };
        let control =
            super::companion(&h.device, &root, &control, "blur control").context("control PSO")?;
        replay(h, &root, axis, CODE[axis], Some(&control))?;
        wave_blur(h, &root, axis, Some(&control))?;
    }
    Ok(())
}

fn wave_blur(
    h: &Host,
    root: &ID3D12RootSignature,
    axis: usize,
    control: Option<&ID3D12PipelineState>,
) -> Result<()> {
    replay(h, root, axis, WAVE_BLUR[axis], control)?;
    let ordinary = super::companion(&h.device, root, CODE[axis], "native blur")
        .context("ordinary blur PSO")?;
    let wave =
        super::companion(&h.device, root, WAVE_BLUR[axis], "wave blur").context("wave blur PSO")?;
    let seeds = if control.is_some() { 48 } else { 4 };
    for (i, pattern) in (0..seeds)
        .map(Pattern::Seed)
        .chain([Pattern::Limit, Pattern::Exceptional])
        .enumerate()
    {
        let stress = matches!(pattern, Pattern::Seed(_));
        let c = Case {
            size: [37, 25],
            level: 2,
            pattern,
            pre: if stress { (i % 8 + 1) as f32 / 3. } else { 1. },
            exposure: if stress { (i % 5) as f32 / 9. } else { 0. },
        };
        let actual = dispatch(h, root, &wave, c, false)?;
        for (name, pso) in [("native", Some(&ordinary)), ("translated", control)] {
            let Some(pso) = pso else { continue };
            let expected = dispatch(h, root, pso, c, false)?;
            for (j, (a, b)) in actual.iter().zip(&expected).enumerate() {
                ensure!(
                    a == b,
                    "wave axis {axis} {pattern:?} texel {j}: {a:x?}, {name}: {b:x?}"
                );
            }
        }
    }
    println!("Wave blur axis {axis} matched {seeds} seeds and both exceptional-range fixtures");
    Ok(())
}

fn replay(
    h: &Host,
    root: &ID3D12RootSignature,
    axis: usize,
    code: &[u8],
    control: Option<&ID3D12PipelineState>,
) -> Result<()> {
    let pso = super::companion(&h.device, root, code, "blur").context("native PSO")?;
    let larger = (0..4).map(|level| Case {
        level,
        size: [1920 >> level, 1080 >> level],
        pattern: Pattern::Seed(1023 + level as u32),
        exposure: if level % 2 == 0 { 0. } else { 0.8125 },
        pre: 0.375,
    });
    for c in cases().chain(larger.filter(|_| control.is_some())) {
        let [pitch, _] = c.extent();
        let mut shifted = None;
        for inline in [false, true] {
            if inline && !matches!(c.pattern, Pattern::Seed(25)) {
                continue;
            }
            let actual = dispatch(h, root, &pso, c, inline)?;
            if let Some(reference) = control {
                let expected = dispatch(h, root, reference, c, inline)?;
                for (i, (a, b)) in actual.iter().zip(&expected).enumerate() {
                    ensure!(
                        a == b,
                        "blur axis {axis} {c:?} inline={inline} ({},{}) {a:x?} expected {b:x?}",
                        i % pitch,
                        i / pitch
                    );
                }
                println!(
                    "blur axis {axis} {c:?} inline={inline} matched all pixels and guards bitwise"
                );
            }
            c.check(axis, &actual)?;
            if inline {
                ensure!(
                    shifted.as_ref() == Some(&actual),
                    "inline changed {c:?} axis {axis}"
                );
            } else {
                shifted = Some(actual);
            }
        }
    }
    Ok(())
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    case: Case,
    inline: bool,
) -> Result<Vec<[u32; 4]>> {
    let device = &h.device;
    let mut data = case.words(inline);
    let [width, height] = case.extent();
    data.reserve(4 * (16 * 2 + 2 * width * height));
    let mut inputs = Vec::new();
    for slot in [EXPOSURE, INPUT] {
        let (w, h) = if slot == EXPOSURE {
            (16, 2)
        } else {
            (width, height)
        };
        let texture = Surface::with_format(
            device,
            w as u32,
            h as u32,
            DXGI_FORMAT_R32G32B32A32_FLOAT,
            16,
            D3D12_RESOURCE_FLAG_NONE,
        )?;
        let offset = data.len() * 4;
        ensure!(offset % 512 == 0 && texture.bytes() == w * h * 16);
        for y in 0..h {
            for x in 0..w {
                let color = if slot == INPUT {
                    case.texel(x, y)
                } else if (x, y) == (0, 0) {
                    [
                        if case.exposure == 0. {
                            9.
                        } else {
                            case.exposure
                        },
                        2.,
                        3.,
                        4.,
                    ]
                } else {
                    [99.; 4]
                };
                data.extend(color.map(f32::to_bits));
            }
        }
        inputs.push((slot, texture, offset));
    }
    let output = Surface::new(device, width as u32, height as u32, true)?;
    let pixels = width * height;
    let offset = data.len() * 4;
    ensure!(offset % 512 == 0 && output.bytes() == pixels * 16);
    data.resize(data.len() + 4 * pixels, GUARD);
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, (data.len() * 4) as u64)
        .context("blur upload")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, (16 * pixels) as u64)
        .context("blur readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    // SAFETY: All buffer ranges and heap slots fit their allocations.
    // Aligned footprints include every guard texel. All resources and the
    // descriptor heap remain live through synchronous execution.
    unsafe {
        mapped
            .cast::<u32>()
            .copy_from_nonoverlapping(data.as_ptr(), data.len());
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: if inline { SHARED + 1 } else { OUTPUT + 1 } as u32,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let first = heap.GetCPUDescriptorHandleForHeapStart().ptr;
        let step = device.GetDescriptorHandleIncrementSize(kind) as usize;
        let at = |index: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: first + index * step,
        };
        for i in (0..EXPOSURE).chain(inline.then_some(SHARED)) {
            let (base, size) = if i == SHARED {
                (0, EXPOSURE * BLOCK)
            } else {
                (i * BLOCK, BLOCK)
            };
            let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: base as u64,
                        NumElements: size as u32,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            device.CreateShaderResourceView(&upload, Some(&raw), at(i));
        }
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        for (slot, t, src) in &inputs {
            device.CreateShaderResourceView(&t.texture, None, at(*slot));
            l.CopyTextureRegion(&t.location(), 0, 0, 0, &t.buffer(&upload, *src), None);
            l.ResourceBarrier(&[transition(
                &t.texture,
                copy,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
        }
        device.CreateUnorderedAccessView(&output.texture, None, None, at(OUTPUT));
        l.CopyTextureRegion(
            &output.location(),
            0,
            0,
            0,
            &output.buffer(&upload, offset),
            None,
        );
        l.ResourceBarrier(&[transition(&output.texture, copy, write)]);
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
        l.SetComputeRootShaderResourceView(2, upload.GetGPUVirtualAddress() + 4 * BIASES as u64);
        let words = [
            0u32,
            0,
            0,
            0,
            (TABLE0 * 32) as u32,
            (TABLE1 * 32) as u32,
            case.level as u32,
            0,
        ];
        l.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        let [x, y] = case.size.map(|v| v.div_ceil(8));
        l.Dispatch(x as u32, y as u32, 1);
        l.ResourceBarrier(&[transition(
            &output.texture,
            write,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        l.CopyTextureRegion(&output.buffer(&back, 0), 0, 0, 0, &output.location(), None);
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let result = std::slice::from_raw_parts(ptr.cast::<[u32; 4]>(), pixels).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}
