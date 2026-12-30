//! Hand-vectorised FFT stages. They perform the very IEEE operations of the
//! portable `butterfly_block`, in the same order and without fused
//! multiply-add, so the result is bit for bit the portable one.

use std::arch::x86_64::*;

use super::{Rotations, first_stages, pre_rotate};

/// Pre-rotation and FFT of `imdct`: gathered pre-rotation, the two shortest
/// stages fused on shuffles, then the stage of length 8 (four lanes) and the
/// longer ones (eight lanes). Falls back to the plain code for fewer than 8
/// points.
///
/// # Safety
/// The CPU must support AVX2; `re` and `im` must have the same length.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn transform(rot: &Rotations, input: &[f32], re: &mut [f32], im: &mut [f32]) {
    let m = re.len().min(im.len());
    if m < 8 {
        pre_rotate(rot, input, re, im);
        if first_stages(re, im) == 2 && m == 2 {
            let (tr, ti) = (re[1], im[1]);
            (re[1], im[1]) = (re[0] - tr, im[0] - ti);
            (re[0], im[0]) = (re[0] + tr, im[0] + ti);
        }
        return;
    }
    let (re, im) = (&mut re[..m], &mut im[..m]);
    // SAFETY: m is a multiple of 8; the tables hold m entries and the
    // gathered indices lie inside `input` (2k and n-1-2k for k < m).
    unsafe {
        gather_pre_rotate(rot, input, re, im);
        radix4(re, im);
        stage4(re, im, &rot.twiddle_re[3..7], &rot.twiddle_im[3..7]);
    }
    let mut len = 16;
    while len <= m {
        let half = len / 2;
        let (wr, wi) = (&rot.twiddle_re[half - 1..][..half], &rot.twiddle_im[half - 1..][..half]);
        // SAFETY: len is a power of two >= 16 dividing m; half is a multiple of 8.
        unsafe { stage8(re, im, wr, wi, len) };
        len <<= 1;
    }
}

/// `pre_rotate` with the two input reads of eight points done by gathers.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn gather_pre_rotate(rot: &Rotations, input: &[f32], re: &mut [f32], im: &mut [f32]) {
    debug_assert!(re.len().is_multiple_of(8) && im.len() == re.len() && rot.from_even.len() == re.len());
    // SAFETY: eight entries per step stay inside the m-entry tables and slices.
    unsafe {
        for at in (0..re.len()).step_by(8) {
            let even = _mm256_loadu_si256(rot.from_even.as_ptr().add(at).cast());
            let odd = _mm256_loadu_si256(rot.from_odd.as_ptr().add(at).cast());
            let a = _mm256_i32gather_ps::<4>(input.as_ptr(), even);
            let b = _mm256_i32gather_ps::<4>(input.as_ptr(), odd);
            let c = _mm256_loadu_ps(rot.pre_re.as_ptr().add(at));
            let s = _mm256_loadu_ps(rot.pre_im.as_ptr().add(at));
            _mm256_storeu_ps(re.as_mut_ptr().add(at), _mm256_sub_ps(_mm256_mul_ps(a, c), _mm256_mul_ps(b, s)));
            _mm256_storeu_ps(im.as_mut_ptr().add(at), _mm256_add_ps(_mm256_mul_ps(a, s), _mm256_mul_ps(b, c)));
        }
    }
}

/// The two shortest stages (rotations 1 and -i) on two groups of four points
/// per register, in-lane shuffles only. Same operations as `first_stages`.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn radix4(re: &mut [f32], im: &mut [f32]) {
    debug_assert!(re.len().is_multiple_of(8) && im.len() == re.len());
    // SAFETY: eight points per step stay inside the slices.
    unsafe {
        for at in (0..re.len()).step_by(8) {
            let (pr, pi) = (re.as_mut_ptr().add(at), im.as_mut_ptr().add(at));
            // Length-2 stage: [x0, x1, x2, x3] -> [x0+x1, x0-x1, x2+x3, x2-x3].
            let pairs = |v: __m256| {
                let swapped = _mm256_permute_ps::<0b10_11_00_01>(v);
                _mm256_blend_ps::<0b1010_1010>(_mm256_add_ps(v, swapped), _mm256_sub_ps(swapped, v))
            };
            let (tr, ti) = (pairs(_mm256_loadu_ps(pr)), pairs(_mm256_loadu_ps(pi)));
            // Length-4 stage; b1 * (-i) = (b1i, -b1r). Lanes are [a0, a1, b0, b1].
            let low = |v: __m256| _mm256_permute_ps::<0b01_00_01_00>(v);
            let (r2, r3) = (_mm256_permute_ps::<0xAA>(tr), _mm256_permute_ps::<0xFF>(tr));
            let (i2, i3) = (_mm256_permute_ps::<0xAA>(ti), _mm256_permute_ps::<0xFF>(ti));
            let (p, q) = (low(tr), _mm256_blend_ps::<0b1010_1010>(r2, i3));
            _mm256_storeu_ps(pr, _mm256_blend_ps::<0b1100_1100>(_mm256_add_ps(p, q), _mm256_sub_ps(p, q)));
            let (p, q) = (low(ti), _mm256_blend_ps::<0b1010_1010>(i2, r3));
            _mm256_storeu_ps(pi, _mm256_blend_ps::<0b0110_0110>(_mm256_add_ps(p, q), _mm256_sub_ps(p, q)));
        }
    }
}

/// The stage of length 8: `half = 4`, one 128-bit butterfly per block.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn stage4(re: &mut [f32], im: &mut [f32], wr: &[f32], wi: &[f32]) {
    debug_assert!(re.len().is_multiple_of(8) && im.len() == re.len() && wr.len() == 4 && wi.len() == 4);
    // SAFETY (all pointer arithmetic below): blocks of 8 lie inside the slices.
    unsafe {
        let (cr, ci) = (_mm_loadu_ps(wr.as_ptr()), _mm_loadu_ps(wi.as_ptr()));
        for at in (0..re.len()).step_by(8) {
            let (pr, pi) = (re.as_mut_ptr().add(at), im.as_mut_ptr().add(at));
            let (ar, ai) = (_mm_loadu_ps(pr), _mm_loadu_ps(pi));
            let (br, bi) = (_mm_loadu_ps(pr.add(4)), _mm_loadu_ps(pi.add(4)));
            let tr = _mm_sub_ps(_mm_mul_ps(br, cr), _mm_mul_ps(bi, ci));
            let ti = _mm_add_ps(_mm_mul_ps(br, ci), _mm_mul_ps(bi, cr));
            _mm_storeu_ps(pr.add(4), _mm_sub_ps(ar, tr));
            _mm_storeu_ps(pi.add(4), _mm_sub_ps(ai, ti));
            _mm_storeu_ps(pr, _mm_add_ps(ar, tr));
            _mm_storeu_ps(pi, _mm_add_ps(ai, ti));
        }
    }
}

/// One stage of length `len >= 16`: eight butterflies per step.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn stage8(re: &mut [f32], im: &mut [f32], wr: &[f32], wi: &[f32], len: usize) {
    let half = len / 2;
    debug_assert!(len >= 16 && re.len().is_multiple_of(len) && im.len() == re.len() && wr.len() == half && wi.len() == half);
    // SAFETY (all pointer arithmetic below): `at + j + 8 <= at + half` and
    // `at + half + j + 8 <= at + len <= re.len()`; the twiddles hold `half`.
    unsafe {
        for at in (0..re.len()).step_by(len) {
            let (pr, pi) = (re.as_mut_ptr().add(at), im.as_mut_ptr().add(at));
            for j in (0..half).step_by(8) {
                let (cr, ci) = (_mm256_loadu_ps(wr.as_ptr().add(j)), _mm256_loadu_ps(wi.as_ptr().add(j)));
                let (ar, ai) = (_mm256_loadu_ps(pr.add(j)), _mm256_loadu_ps(pi.add(j)));
                let (br, bi) = (_mm256_loadu_ps(pr.add(half + j)), _mm256_loadu_ps(pi.add(half + j)));
                let tr = _mm256_sub_ps(_mm256_mul_ps(br, cr), _mm256_mul_ps(bi, ci));
                let ti = _mm256_add_ps(_mm256_mul_ps(br, ci), _mm256_mul_ps(bi, cr));
                _mm256_storeu_ps(pr.add(half + j), _mm256_sub_ps(ar, tr));
                _mm256_storeu_ps(pi.add(half + j), _mm256_sub_ps(ai, ti));
                _mm256_storeu_ps(pr.add(j), _mm256_add_ps(ar, tr));
                _mm256_storeu_ps(pi.add(j), _mm256_add_ps(ai, ti));
            }
        }
    }
}

/// `overlap_body` eight pairs at a time; the mirrored halves are read and
/// written reversed with one lane permutation.
///
/// # Safety
/// The CPU must support AVX2; `block.len()` must be a multiple of 16 and
/// `taper` at least as long as `block`.
#[target_feature(enable = "avx2")]
pub(super) unsafe fn overlap(block: &mut [f32], taper: &[f32]) {
    let len = block.len() / 2;
    debug_assert!(len.is_multiple_of(8) && taper.len() >= 2 * len);
    // SAFETY: for k < len in steps of 8, `k + 8 <= len` and `len - k - 8 >= 0`, so
    // every load and store stays inside the two halves and the taper's 2*len.
    unsafe {
        let reverse = _mm256_setr_epi32(7, 6, 5, 4, 3, 2, 1, 0);
        let lo = block.as_mut_ptr();
        let hi = lo.add(len);
        let (rising, falling) = (taper.as_ptr(), taper.as_ptr().add(len));
        for k in (0..len).step_by(8) {
            let back = len - k - 8;
            let s0 = _mm256_loadu_ps(lo.add(k));
            let s1 = _mm256_permutevar8x32_ps(_mm256_loadu_ps(hi.add(back)), reverse);
            let wi = _mm256_loadu_ps(rising.add(k));
            let wj = _mm256_permutevar8x32_ps(_mm256_loadu_ps(falling.add(back)), reverse);
            let first = _mm256_sub_ps(_mm256_mul_ps(s0, wj), _mm256_mul_ps(s1, wi));
            let second = _mm256_add_ps(_mm256_mul_ps(s0, wi), _mm256_mul_ps(s1, wj));
            _mm256_storeu_ps(lo.add(k), first);
            _mm256_storeu_ps(hi.add(back), _mm256_permutevar8x32_ps(second, reverse));
        }
    }
}
