//! The DSP's convolution, computed on the CPU.
//!
//! The title hands over each impulse response already in the coprocessor's
//! layout. Read from the responses the retail title passes to `XDspActivate`
//! (every block checked against its neighbours), for a stream of `B`-frame
//! blocks (1024 in the title): blocks of `2B` floats, each the unscaled
//! `2B`-point FFT of a `2B`-sample span of the response that starts one
//! block (`B` samples) before that block's own `B` samples (span k covers
//! samples (k-1)*B .. (k+1)*B, zeros before 0). The bins are interleaved
//! re/im, 0 to B-1 in natural order; bin 0's imaginary slot is 0 (the
//! Nyquist bin is not kept). A last block that starts with the word
//! 0xFFFFACE1 holds the hardware's schedule and is not response data.
//!
//! With spans like that, an input block zero-padded to `2B` samples and
//! multiplied with span k gives, in the second half of the inverse FFT,
//! that block's part of the output k blocks later: each output block is the
//! second half of IFFT(sum over k of X[t-k] * H[k]) / 2B. How the hardware
//! scales its result is not known; `dsp::GAIN` makes up for it.
//!
//! Partitions where the response or the input block is silent add nothing
//! and are skipped (Vodka's convolver does the same): a reverb tail
//! after a burst of sound costs only the partitions the burst still covers.
//!
//! The per-bin multiply-accumulate, the FFT stages with eight or more
//! butterflies to a group and the output's scaling run on `enginehook-simd`'s
//! float kernels. They do the same arithmetic in the same order per bin, so
//! the output is the same to the bit as the scalar loops.

use std::sync::{Arc, OnceLock};

use enginehook_simd::float::FloatKernels;

/// The word that starts the hardware's schedule block after a response.
const TRAILER: u32 = 0xFFFF_ACE1;

/// The fewest butterflies in a group that go to the vector kernel: one vector's.
const WIDE_STAGE: usize = 8;

/// The block sizes a convolution stream takes, in frames.
pub(super) const BLOCKS: [usize; 2] = [512, 1024];

/// A complex radix-2 FFT of `n` points.
struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
    rev: Vec<u16>,
    /// Each stage's twiddles in a row (`cos[k * step]` for k below the
    /// stage's half, the stage of half `h` from `h - 1` on), and the sines
    /// times the forward and the inverse sign: what the vector kernel loads.
    stage_cos: Vec<f32>,
    stage_sin: [Vec<f32>; 2],
}

/// The FFT for `n` points (twice one of [`BLOCKS`]), made once.
fn fft(n: usize) -> &'static Fft {
    static SMALL: OnceLock<Fft> = OnceLock::new();
    static LARGE: OnceLock<Fft> = OnceLock::new();
    match n {
        1024 => SMALL.get_or_init(|| Fft::new(1024)),
        2048 => LARGE.get_or_init(|| Fft::new(2048)),
        _ => unreachable!("convolution FFTs are 1024 or 2048 points, not {n}"),
    }
}

impl Fft {
    fn new(n: usize) -> Fft {
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| (i.reverse_bits() >> (usize::BITS - bits)) as u16).collect();
        let (cos, sin): (Vec<f32>, Vec<f32>) = (0..n / 2)
            .map(|k| {
                let a = -2.0 * std::f64::consts::PI * k as f64 / n as f64;
                (a.cos() as f32, a.sin() as f32)
            })
            .unzip();
        let mut stage_cos = vec![0f32; n - 1];
        let mut stage_sin = [vec![0f32; n - 1], vec![0f32; n - 1]];
        let mut half = 1;
        while half < n {
            let step = n / (2 * half);
            for k in 0..half {
                stage_cos[half - 1 + k] = cos[k * step];
                stage_sin[0][half - 1 + k] = sin[k * step];
                stage_sin[1][half - 1 + k] = -sin[k * step];
            }
            half *= 2;
        }
        Fft { n, cos, sin, rev, stage_cos, stage_sin }
    }

    /// In place; `inverse` flips the sign of the exponent and does not scale.
    fn run_with(&self, re: &mut [f32], im: &mut [f32], inverse: bool, kernels: FloatKernels) {
        let n = self.n;
        assert!(re.len() == n && im.len() == n);
        for i in 0..n {
            let j = self.rev[i] as usize;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let sign = if inverse { -1.0 } else { 1.0 };
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            if kernels.vector && half >= WIDE_STAGE {
                let (wr, wi) = (&self.stage_cos[half - 1..len - 1], &self.stage_sin[usize::from(inverse)][half - 1..len - 1]);
                for start in (0..n).step_by(len) {
                    let (ar, br) = re[start..start + len].split_at_mut(half);
                    let (ai, bi) = im[start..start + len].split_at_mut(half);
                    (kernels.butterflies)(ar, ai, br, bi, wr, wi);
                }
                len *= 2;
                continue;
            }
            for start in (0..n).step_by(len) {
                for k in 0..half {
                    let (wr, wi) = (self.cos[k * step], sign * self.sin[k * step]);
                    let (a, b) = (start + k, start + k + half);
                    let (br, bi) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                    re[b] = re[a] - br;
                    im[b] = im[a] - bi;
                    re[a] += br;
                    im[a] += bi;
                }
            }
            len *= 2;
        }
    }
}

/// One channel's impulse response, read once at activation; shared by the
/// channels that use it (a mono response on a stereo stream).
pub(super) struct Response {
    /// Frames per block (`B`).
    block: usize,
    /// The response's spans: `parts` blocks of `B` bins, split re/im.
    h_re: Vec<f32>,
    h_im: Vec<f32>,
    /// Whether each span has any non-zero bin.
    live: Vec<bool>,
    parts: usize,
}

impl Response {
    /// `None` when the response is not in the layout described above.
    pub(super) fn new(ir: &[f32], block: usize) -> Option<Arc<Self>> {
        let n = 2 * block;
        if !BLOCKS.contains(&block) || ir.is_empty() || !ir.len().is_multiple_of(n) {
            return None;
        }
        let mut blocks = ir.len() / n;
        if ir[(blocks - 1) * n].to_bits() == TRAILER {
            blocks -= 1;
        }
        // Trailing spans of zeros add nothing.
        while blocks > 0 && ir[(blocks - 1) * n..blocks * n].iter().all(|&v| v == 0.0) {
            blocks -= 1;
        }
        let parts = blocks.max(1);
        let mut h_re = vec![0f32; parts * block];
        let mut h_im = vec![0f32; parts * block];
        let mut live = vec![false; parts];
        for k in 0..blocks {
            let span = &ir[k * n..(k + 1) * n];
            for (bin, pair) in span.chunks_exact(2).enumerate() {
                // A non-finite value is not response data; leave it out.
                let (r, i) = (pair[0], pair[1]);
                let (r, i) = (if r.is_finite() { r } else { 0.0 }, if i.is_finite() { i } else { 0.0 });
                h_re[k * block + bin] = r;
                h_im[k * block + bin] = i;
                live[k] |= r != 0.0 || i != 0.0;
            }
        }
        Some(Arc::new(Self { block, h_re, h_im, live, parts }))
    }
}

/// One channel's convolution state.
pub(super) struct Convolver {
    response: Arc<Response>,
    /// The last `parts` input spectra, oldest overwritten; `head` is the newest.
    x_re: Vec<f32>,
    x_im: Vec<f32>,
    /// Whether each kept input block had any sound.
    x_live: Vec<bool>,
    head: usize,
    /// The FFT's working arrays (`2B` each), kept between blocks.
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Convolver {
    pub(super) fn new(response: Arc<Response>) -> Self {
        let (block, parts) = (response.block, response.parts);
        Self {
            x_re: vec![0f32; parts * block],
            x_im: vec![0f32; parts * block],
            x_live: vec![false; parts],
            head: 0,
            re: vec![0f32; 2 * block],
            im: vec![0f32; 2 * block],
            response,
        }
    }

    #[cfg(test)]
    pub(super) fn parts(&self) -> usize {
        self.response.parts
    }

    /// One block: `B` input samples in, `B` output samples out, times `gain`.
    pub(super) fn process(&mut self, input: &[f32], output: &mut [f32], gain: f32) {
        self.process_with(input, output, gain, enginehook_simd::float::float_kernels());
    }

    pub(super) fn process_with(&mut self, input: &[f32], output: &mut [f32], gain: f32, kernels: FloatKernels) {
        let Self { response, x_re, x_im, x_live, head, re, im } = self;
        let (b, parts) = (response.block, response.parts);
        let n = 2 * b;
        let fft = fft(n);
        *head = (*head + 1) % parts;
        let slot = *head * b;
        let mut live = false;
        for (r, &v) in re[..b].iter_mut().zip(input) {
            *r = if v.is_finite() { v } else { 0.0 };
            live |= *r != 0.0;
        }
        x_live[*head] = live;
        if live {
            re[b..].fill(0.0);
            im.fill(0.0);
            fft.run_with(re, im, false, kernels);
            x_re[slot..slot + b].copy_from_slice(&re[..b]);
            x_im[slot..slot + b].copy_from_slice(&im[..b]);
        }
        // Sum over k of X[t-k] * H[k], skipping the silent pairs.
        re[..b].fill(0.0);
        im[..b].fill(0.0);
        let mut any = false;
        for k in 0..parts {
            let x = (*head + parts - k) % parts;
            if !x_live[x] || !response.live[k] {
                continue;
            }
            any = true;
            let (x, h) = (x * b, k * b);
            let (xr, xi) = (&x_re[x..x + b], &x_im[x..x + b]);
            let (hr, hi) = (&response.h_re[h..h + b], &response.h_im[h..h + b]);
            (kernels.complex_mac)(&mut re[..b], &mut im[..b], xr, xi, hr, hi);
        }
        let out = output.len().min(b);
        if !any {
            output[..out].fill(0.0);
            return;
        }
        // The spectrum of a real signal: the upper half is the conjugate of the lower
        // (the Nyquist bin stays 0).
        re[b] = 0.0;
        im[b] = 0.0;
        for bin in 1..b {
            re[n - bin] = re[bin];
            im[n - bin] = -im[bin];
        }
        im[0] = 0.0;
        fft.run_with(re, im, true, kernels);
        let scale = gain / n as f32;
        (kernels.scale)(&mut output[..out], &re[b..b + out], scale);
    }
}

/// Builds a response in the hardware layout from time-domain samples, as
/// the title's responses were found to be laid out.
#[cfg(test)]
pub(super) fn layout(ir: &[f32], block: usize) -> Vec<f32> {
    let n = 2 * block;
    // One span more than the response has blocks: its first half holds the last block.
    let blocks = ir.len().div_ceil(block) + 1;
    let mut out = vec![0f32; (blocks + 1) * n];
    for k in 0..blocks {
        let mut re = vec![0f32; n];
        let mut im = vec![0f32; n];
        for (i, r) in re.iter_mut().enumerate() {
            let t = (k * block + i) as isize - block as isize;
            if t >= 0 && (t as usize) < ir.len() {
                *r = ir[t as usize];
            }
        }
        fft(n).run_with(&mut re, &mut im, false, enginehook_simd::float::float_kernels());
        for bin in 0..block {
            out[k * n + 2 * bin] = re[bin];
            out[k * n + 2 * bin + 1] = if bin == 0 { 0.0 } else { im[bin] };
        }
    }
    out[blocks * n] = f32::from_bits(TRAILER);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const B: usize = 1024;

    fn convolver(ir: &[f32], block: usize) -> Convolver {
        Convolver::new(Response::new(&layout(ir, block), block).unwrap())
    }

    /// The convolution over several blocks matches the textbook sum, for
    /// both block sizes.
    #[test]
    fn matches_a_direct_convolution_across_blocks() {
        for block in BLOCKS {
            let ir: Vec<f32> =
                (0..2500).map(|i| ((i * 37 % 101) as f32 - 50.0) / 400.0 * (-(i as f32) / 900.0).exp()).collect();
            let mut c = convolver(&ir, block);
            let input: Vec<f32> = (0..block * 5).map(|i| ((i * 13 % 29) as f32 - 14.0) / 20.0).collect();
            let mut got = vec![0f32; block * 5];
            for (i, o) in input.chunks(block).zip(got.chunks_mut(block)) {
                c.process(i, o, 1.0);
            }
            for n in 0..block * 5 {
                let want: f32 = (0..=n).filter(|&m| n - m < ir.len()).map(|m| input[m] * ir[n - m]).sum();
                assert!((got[n] - want).abs() < 2e-3, "block {block}, sample {n}: {} vs {want}", got[n]);
            }
        }
    }

    #[test]
    fn the_vector_kernels_give_the_scalar_output_to_the_bit() {
        let Some(vector) = enginehook_simd::float::vector_kernels() else { return };
        let scalar = enginehook_simd::float::SCALAR;
        let n = 2 * B;
        for inverse in [false, true] {
            let mut re: Vec<f32> = (0..n).map(|i| ((i * 7919 % 257) as f32 - 128.0) / 37.0).collect();
            let mut im: Vec<f32> =
                (0..n).map(|i| if i % 97 == 3 { f32::MIN_POSITIVE / 8.0 } else { (i % 13) as f32 * 0.25 }).collect();
            let (mut re2, mut im2) = (re.clone(), im.clone());
            fft(n).run_with(&mut re, &mut im, inverse, scalar);
            fft(n).run_with(&mut re2, &mut im2, inverse, vector);
            assert!(re.iter().zip(&re2).chain(im.iter().zip(&im2)).all(|(a, b)| a.to_bits() == b.to_bits()), "inverse {inverse}");
        }
        let ir: Vec<f32> = (0..3100).map(|i| ((i * 53 % 89) as f32 - 44.0) / 300.0).collect();
        let (mut a, mut b) = (convolver(&ir, B), convolver(&ir, B));
        for block in 0..8 {
            let input: Vec<f32> = (0..B)
                .map(|i| match block {
                    2 => 0.0,
                    5 if i == 17 => f32::NAN,
                    _ => ((i * 31 + block * 7) % 61) as f32 / 30.0 - 1.0,
                })
                .collect();
            let (mut out_a, mut out_b) = (vec![0f32; B], vec![0f32; B]);
            a.process_with(&input, &mut out_a, 0.75, scalar);
            b.process_with(&input, &mut out_b, 0.75, vector);
            assert!(out_a.iter().zip(&out_b).all(|(x, y)| x.to_bits() == y.to_bits()), "block {block}");
        }
    }

    /// Once every kept input block is silent, the output is silence.
    #[test]
    fn silent_history_gives_silence() {
        let mut c = convolver(&[1.0, 0.5], B);
        let mut out = vec![1f32; B];
        for _ in 0..4 {
            c.process(&[0.0; B], &mut out, 1.0);
        }
        assert!(out.iter().all(|&v| v == 0.0));
    }

    /// One click, then silence: the tail still comes out block after block,
    /// from the partitions the click covers, and nothing after it.
    #[test]
    fn skipping_silent_partitions_keeps_the_tail() {
        let ir: Vec<f32> = (0..3 * B).map(|i| if i % 700 == 5 { 0.25 } else { 0.0 }).collect();
        let mut c = convolver(&ir, B);
        let mut input = vec![0f32; B];
        input[3] = 1.0;
        let mut out = vec![0f32; B];
        for t in 0..6 {
            c.process(&input, &mut out, 1.0);
            for (i, &got) in out.iter().enumerate() {
                let at = (t * B + i) as isize - 3;
                let want = if at >= 0 && (at as usize) < ir.len() { ir[at as usize] } else { 0.0 };
                assert!((got - want).abs() < 2e-3, "block {t}, sample {i}: {got} vs {want}");
            }
            input.fill(0.0);
        }
    }

    #[test]
    #[ignore = "benchmark"]
    fn block_time_scalar_against_vector() {
        let Some(vector) = enginehook_simd::float::vector_kernels() else { return };
        let scalar = enginehook_simd::float::SCALAR;
        let mut seed = 0x2545_f491u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 - 0.5
        };
        let input: Vec<f32> = (0..B * 16).map(|_| noise()).collect();
        // Responses of the sizes the title's were seen at.
        for samples in [B / 2, 45 * B, 186 * B] {
            let ir: Vec<f32> = (0..samples).map(|_| noise() * 0.01).collect();
            let time = |kernels: FloatKernels| {
                let mut c = convolver(&ir, B);
                let mut out = vec![0f32; B];
                let mut rounds: Vec<f64> = (0..15)
                    .map(|_| {
                        let start = std::time::Instant::now();
                        for i in 0..400 {
                            let at = (i % 16) * B;
                            c.process_with(std::hint::black_box(&input[at..at + B]), &mut out, 0.75, kernels);
                        }
                        std::hint::black_box(&out);
                        start.elapsed().as_secs_f64() * 1e6 / 400.0
                    })
                    .collect();
                rounds.sort_by(f64::total_cmp);
                (c.parts(), rounds[rounds.len() / 2])
            };
            let (parts, before) = time(scalar);
            let (_, after) = time(vector);
            println!("{parts:>3} response blocks: scalar {before:6.1} us, vector {after:6.1} us a block ({:.2}x)", before / after);
        }
    }
}
