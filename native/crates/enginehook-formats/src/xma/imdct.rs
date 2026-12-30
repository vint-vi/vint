//! The synthesis kernels: inverse MDCT, taper overlap-add and conversion to
//! 16-bit PCM.
//!
//! Everything runs in `f32`. Each kernel is written once as an
//! `#[inline(always)]` body and instantiated twice: for the baseline target
//! and with AVX2 enabled (`#[target_feature]`), where the FFT stages are
//! hand-vectorised. `Kernel::detect` picks the instance once per decoder with
//! `is_x86_feature_detected!`; CPUs without AVX2 keep the portable instance.
//! No instance uses fused multiply-add or reassociation, so all of them
//! produce the very same bits.

use std::sync::OnceLock;

use super::*;

#[cfg(target_arch = "x86_64")]
mod avx2;

/// Which instance of the kernels a decoder runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kernel {
    /// Baseline instruction set of the build target.
    Portable,
    /// Same operations compiled with AVX2 enabled; only built after detection.
    #[cfg(target_arch = "x86_64")]
    Avx2,
    /// The original `f64` transform, kept to judge the `f32` one.
    #[cfg(test)]
    Reference,
}

impl Kernel {
    pub(super) fn detect() -> Kernel {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            return Kernel::Avx2;
        }
        Kernel::Portable
    }

    /// Half-length inverse MDCT as FFmpeg defines it (`av_tx` MDCT, inverse):
    /// `n` coefficients to the middle `n` samples of the 2n-sample taper span,
    /// negated and scaled by `scale`. Computed as a DCT-IV through an
    /// n/2-point complex FFT.
    ///
    /// The rotations come from [`Rotations`], built once per subframe size, so
    /// a subframe costs no sines or cosines and no allocation.
    pub(super) fn imdct(self, input: &[f32], out: &mut [f32], scale: f32) {
        #[cfg(test)]
        if self == Kernel::Reference {
            return super::tests::reference::imdct_half(input, out, scale);
        }
        let n = input.len();
        let m = n / 2;
        let built;
        let rot = match rotations().get(log2(n).wrapping_sub(7) as usize) {
            Some(r) if r.pre_re.len() == m => r,
            // Sizes the decoder never uses (tests): tables on the spot.
            _ => {
                built = Rotations::new(n);
                &built
            }
        };
        let mut stack = [0f32; FRAME_SAMPLES];
        let mut heap = Vec::new();
        let (re, im) = if m <= stack.len() / 2 {
            stack.split_at_mut(m)
        } else {
            heap.resize(2 * m, 0f32);
            heap.split_at_mut(m)
        };
        let im = &mut im[..m];
        match self {
            Kernel::Portable => {
                pre_rotate(rot, input, re, im);
                fft(rot, re, im);
                post_rotate(rot, out, scale, re, im);
            }
            #[cfg(target_arch = "x86_64")]
            // SAFETY: `Avx2` is only produced after `is_x86_feature_detected!`.
            Kernel::Avx2 => unsafe { imdct_avx2(rot, input, out, scale, re, im) },
            #[cfg(test)]
            Kernel::Reference => unreachable!(),
        }
    }

    /// Overlap-add of two adjacent blocks in place, see [`overlap_body`].
    pub(super) fn overlap(self, block: &mut [f32], taper: &[f32]) {
        match self {
            Kernel::Portable => overlap_body(block, taper),
            #[cfg(target_arch = "x86_64")]
            // SAFETY: see `imdct`.
            Kernel::Avx2 => unsafe { overlap_avx2(block, taper) },
            #[cfg(test)]
            Kernel::Reference => overlap_body(block, taper),
        }
    }

    /// Converts one channel to 16-bit samples, one per `dst` slot.
    pub(super) fn pcm_mono(self, src: &[f32], dst: &mut [i16]) {
        match self {
            Kernel::Portable => pcm_mono_body(src, dst),
            #[cfg(target_arch = "x86_64")]
            // SAFETY: see `imdct`.
            Kernel::Avx2 => unsafe { pcm_mono_avx2(src, dst) },
            #[cfg(test)]
            Kernel::Reference => {
                for (d, &s) in dst.iter_mut().zip(src) {
                    *d = super::tests::reference::to_i16(s);
                }
            }
        }
    }

    /// Converts two channels to interleaved 16-bit samples.
    pub(super) fn pcm_stereo(self, left: &[f32], right: &[f32], dst: &mut [i16]) {
        match self {
            Kernel::Portable => pcm_stereo_body(left, right, dst),
            #[cfg(target_arch = "x86_64")]
            // SAFETY: see `imdct`.
            Kernel::Avx2 => unsafe { pcm_stereo_avx2(left, right, dst) },
            #[cfg(test)]
            Kernel::Reference => {
                for ((d, &l), &r) in dst.chunks_exact_mut(2).zip(left).zip(right) {
                    d[0] = super::tests::reference::to_i16(l);
                    d[1] = super::tests::reference::to_i16(r);
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn imdct_avx2(rot: &Rotations, input: &[f32], out: &mut [f32], scale: f32, re: &mut [f32], im: &mut [f32]) {
    // SAFETY: this function itself requires AVX2.
    unsafe { avx2::transform(rot, input, re, im) };
    post_rotate(rot, out, scale, re, im);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn overlap_avx2(block: &mut [f32], taper: &[f32]) {
    if block.len().is_multiple_of(16) && taper.len() >= block.len() {
        // SAFETY: this function itself requires AVX2; lengths checked above.
        unsafe { avx2::overlap(block, taper) }
    } else {
        overlap_body(block, taper)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn pcm_mono_avx2(src: &[f32], dst: &mut [i16]) {
    pcm_mono_body(src, dst)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn pcm_stereo_avx2(left: &[f32], right: &[f32], dst: &mut [i16]) {
    pcm_stereo_body(left, right, dst)
}

/// Everything the transform needs for one size `n` that does not depend on
/// the coefficients: the pre-rotation `exp(-i*pi*k/n)` and post-rotation
/// `exp(-i*pi*(4k+1)/4n)` of each of the n/2 FFT points, the FFT's
/// bit-reversed order and the butterfly rotations of every stage. Computed in
/// `f64` and rounded once to `f32`.
pub(super) struct Rotations {
    /// Pre-rotation of the point that lands at each FFT position (the
    /// rotations are stored in position order, not in input order).
    pub(super) pre_re: Vec<f32>,
    pub(super) pre_im: Vec<f32>,
    /// Input indices `2k` and `n-1-2k` of the point at each FFT position.
    pub(super) from_even: Vec<i32>,
    pub(super) from_odd: Vec<i32>,
    pub(super) post_re: Vec<f32>,
    pub(super) post_im: Vec<f32>,
    /// Where the bit-reversal permutation puts each point.
    #[cfg(test)]
    pub(super) reversed: Vec<u16>,
    /// The butterfly rotations of every stage, the stage of length `len`
    /// starting at `len / 2 - 1`.
    pub(super) twiddle_re: Vec<f32>,
    pub(super) twiddle_im: Vec<f32>,
}

impl Rotations {
    pub(super) fn new(n: usize) -> Rotations {
        let m = n / 2;
        let angles = |num: fn(usize) -> usize, den: usize| -> (Vec<f32>, Vec<f32>) {
            (0..m)
                .map(|k| {
                    let (s, c) = (-std::f64::consts::PI * num(k) as f64 / den as f64).sin_cos();
                    (c as f32, s as f32)
                })
                .unzip()
        };
        let (pre_k_re, pre_k_im) = angles(|k| k, n);
        let (post_re, post_im) = angles(|k| 4 * k + 1, 4 * n);
        // The swaps of the in-place bit-reversal, applied to the identity.
        let mut reversed: Vec<u16> = (0..m as u16).collect();
        let mut j = 0;
        for i in 1..m {
            let mut bit = m >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                reversed.swap(i, j);
            }
        }
        let at = |table: &[f32]| -> Vec<f32> { reversed.iter().map(|&k| table[k as usize]).collect() };
        let (pre_re, pre_im) = (at(&pre_k_re), at(&pre_k_im));
        let from_even = reversed.iter().map(|&k| 2 * i32::from(k)).collect();
        let from_odd = reversed.iter().map(|&k| n as i32 - 1 - 2 * i32::from(k)).collect();
        let mut twiddle_re = Vec::with_capacity(m.saturating_sub(1));
        let mut twiddle_im = Vec::with_capacity(m.saturating_sub(1));
        let mut len = 2;
        while len <= m {
            for k in 0..len / 2 {
                let (s, c) = (-2.0 * std::f64::consts::PI * k as f64 / len as f64).sin_cos();
                twiddle_re.push(c as f32);
                twiddle_im.push(s as f32);
            }
            len <<= 1;
        }
        Rotations {
            pre_re,
            pre_im,
            from_even,
            from_odd,
            post_re,
            post_im,
            #[cfg(test)]
            reversed,
            twiddle_re,
            twiddle_im,
        }
    }
}

/// [`Rotations`] for subframes of 128, 256 and 512 samples.
pub(super) fn rotations() -> &'static [Rotations; 3] {
    static ROTATIONS: OnceLock<[Rotations; 3]> = OnceLock::new();
    ROTATIONS.get_or_init(|| [Rotations::new(128), Rotations::new(256), Rotations::new(512)])
}

/// Pre-rotation of every point, in the order the FFT's bit-reversed input
/// permutation wants them.
#[inline(always)]
fn pre_rotate(rot: &Rotations, input: &[f32], re: &mut [f32], im: &mut [f32]) {
    let from = rot.from_even.iter().zip(&rot.from_odd);
    let coef = rot.pre_re.iter().zip(&rot.pre_im);
    for (((re, im), (&e, &o)), (&c, &s)) in re.iter_mut().zip(im.iter_mut()).zip(from).zip(coef) {
        let (a, b) = (input[e as usize], input[o as usize]);
        *re = a * c - b * s;
        *im = a * s + b * c;
    }
}

/// Post-rotation into the output. DCT-IV: c[2k] = Re, c[n-1-2k] = -Im; output
/// j is c[n-1-j]. Even outputs ascend and odd ones descend, so each gets its
/// own pass.
#[inline(always)]
fn post_rotate(rot: &Rotations, out: &mut [f32], scale: f32, re: &[f32], im: &[f32]) {
    let post = rot.post_re.iter().zip(&rot.post_im);
    for (pair, ((&re, &im), (&c, &s))) in out.chunks_exact_mut(2).zip(re.iter().zip(im.iter()).zip(post)) {
        pair[0] = -(re * s + im * c) * scale;
    }
    let post = rot.post_re.iter().zip(&rot.post_im);
    for (pair, ((&re, &im), (&c, &s))) in out.chunks_exact_mut(2).rev().zip(re.iter().zip(im.iter()).zip(post)) {
        pair[1] = (re * c - im * s) * scale;
    }
}

/// In-place radix-2 forward DFT (`exp(-2*pi*i*nk/N)`) on points already in
/// bit-reversed order, for any power-of-two length.
#[inline(always)]
fn fft(rot: &Rotations, re: &mut [f32], im: &mut [f32]) {
    let m = re.len().min(im.len());
    let mut len = first_stages(re, im);
    while len <= m {
        let half = len / 2;
        let wr = &rot.twiddle_re[half - 1..][..half];
        let wi = &rot.twiddle_im[half - 1..][..half];
        for (re, im) in re[..m].chunks_exact_mut(len).zip(im[..m].chunks_exact_mut(len)) {
            let (are, bre) = re.split_at_mut(half);
            let (aim, bim) = im.split_at_mut(half);
            butterfly_block(are, aim, bre, bim, wr, wi);
        }
        len <<= 1;
    }
}

/// The two shortest stages fused (their rotations are 1 and -i). Returns the
/// length of the first stage left to do: 8 after both, 2 for fewer than four
/// points.
#[inline(always)]
fn first_stages(re: &mut [f32], im: &mut [f32]) -> usize {
    let m = re.len().min(im.len());
    if m < 4 {
        return 2;
    }
    for (r, i) in re[..m].chunks_exact_mut(4).zip(im[..m].chunks_exact_mut(4)) {
        let (a0r, a0i, a1r, a1i) = (r[0] + r[1], i[0] + i[1], r[0] - r[1], i[0] - i[1]);
        let (b0r, b0i, b1r, b1i) = (r[2] + r[3], i[2] + i[3], r[2] - r[3], i[2] - i[3]);
        // b1 * (-i) = (b1i, -b1r)
        (r[0], i[0]) = (a0r + b0r, a0i + b0i);
        (r[2], i[2]) = (a0r - b0r, a0i - b0i);
        (r[1], i[1]) = (a1r + b1i, a1i - b1r);
        (r[3], i[3]) = (a1r - b1i, a1i + b1r);
    }
    8
}

/// One block of butterflies: `a + w*b` into `a`, `a - w*b` into `b`.
#[inline(always)]
fn butterfly_block(are: &mut [f32], aim: &mut [f32], bre: &mut [f32], bim: &mut [f32], wr: &[f32], wi: &[f32]) {
    let lanes = are.iter_mut().zip(aim).zip(bre.iter_mut().zip(bim)).zip(wr.iter().zip(wi));
    for (((ar, ai), (br, bi)), (&cr, &ci)) in lanes {
        let (tr, ti) = (*br * cr - *bi * ci, *br * ci + *bi * cr);
        (*br, *bi) = (*ar - tr, *ai - ti);
        (*ar, *ai) = (*ar + tr, *ai + ti);
    }
}

/// FFmpeg's `vector_fmul_window` in place: the first half of `block` holds
/// the previous block's tail, the second half the current block's head.
#[inline(always)]
fn overlap_body(block: &mut [f32], taper: &[f32]) {
    let len = block.len() / 2;
    let (lo, hi) = block.split_at_mut(len);
    let (rising, falling) = taper[..2 * len].split_at(len);
    // Walking the second half backwards pairs sample k with its counterpart in the other half.
    let pairs = lo.iter_mut().zip(hi.iter_mut().rev());
    for ((s0, s1), (&wi, &wj)) in pairs.zip(rising.iter().zip(falling.iter().rev())) {
        let (a, b) = (*s0, *s1);
        *s0 = a * wj - b * wi;
        *s1 = a * wi + b * wj;
    }
}

/// `v` as 16 bits: scaled, clamped and rounded to nearest, ties to even.
/// The rounding is the addition of 1.5 * 2^23, exact for the clamped range and
/// vectorisable on any target; a NaN becomes 0 like in a float-to-int cast.
#[inline(always)]
pub(super) fn to_i16(v: f32) -> i16 {
    const MAGIC: f32 = 12_582_912.0;
    let x = (v * 32768.0).clamp(-32768.0, 32767.0);
    let x = if x.is_nan() { 0.0 } else { x };
    // The sum's low mantissa bits hold the rounded integer in two's complement.
    (x + MAGIC).to_bits() as u16 as i16
}

#[inline(always)]
fn pcm_mono_body(src: &[f32], dst: &mut [i16]) {
    for (d, &s) in dst.iter_mut().zip(src) {
        *d = to_i16(s);
    }
}

#[inline(always)]
fn pcm_stereo_body(left: &[f32], right: &[f32], dst: &mut [i16]) {
    for ((d, &l), &r) in dst.chunks_exact_mut(2).zip(left).zip(right) {
        d[0] = to_i16(l);
        d[1] = to_i16(r);
    }
}

/// Sine tapers for blocks of 128, 256 and 512 samples, indexed by
/// `log2(len) - 7`.
pub(super) fn tapers() -> &'static [Vec<f32>; 3] {
    static TAPERS: OnceLock<[Vec<f32>; 3]> = OnceLock::new();
    TAPERS.get_or_init(|| [rising_sine(128), rising_sine(256), rising_sine(512)])
}

/// `ff_sine_windows`: the rising half of a sine taper of length `n`.
pub(super) fn rising_sine(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| ((i as f64 + 0.5) * std::f64::consts::PI / (2.0 * n as f64)).sin() as f32)
        .collect()
}

pub(super) const QUANT_MIN: i32 = -64;
pub(super) const QUANT_LEN: usize = 320;

/// `10^(exp/20)` for the quantiser exponents a subframe can produce.
pub(super) fn quant_table() -> &'static [f32; QUANT_LEN] {
    static QUANT: OnceLock<[f32; QUANT_LEN]> = OnceLock::new();
    QUANT.get_or_init(|| std::array::from_fn(|i| 10f32.powf((i as i32 + QUANT_MIN) as f32 / 20.0)))
}
