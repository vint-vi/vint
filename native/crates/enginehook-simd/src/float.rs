use std::sync::OnceLock;

use crate::features::cpu;

pub type ComplexMac = fn(yr: &mut [f32], yi: &mut [f32], xr: &[f32], xi: &[f32], hr: &[f32], hi: &[f32]);

pub type Butterflies = fn(ar: &mut [f32], ai: &mut [f32], br: &mut [f32], bi: &mut [f32], wr: &[f32], wi: &[f32]);

pub type Scale = fn(out: &mut [f32], input: &[f32], factor: f32);

#[derive(Clone, Copy)]
pub struct FloatKernels {
    pub complex_mac: ComplexMac,
    pub butterflies: Butterflies,
    pub scale: Scale,
    pub vector: bool,
}

/// The AVX kernels on a processor with AVX2, the scalar ones otherwise.
pub fn float_kernels() -> FloatKernels {
    static KERNELS: OnceLock<FloatKernels> = OnceLock::new();
    *KERNELS.get_or_init(|| {
        let cpu = cpu();
        tracing::info!(cpu = %cpu.names(), vector = cpu.avx2, "SIMD kernels");
        #[cfg(target_arch = "x86_64")]
        if cpu.avx2 {
            return AVX;
        }
        SCALAR
    })
}

pub const SCALAR: FloatKernels =
    FloatKernels { complex_mac: scalar::complex_mac, butterflies: scalar::butterflies, scale: scalar::scale, vector: false };

#[cfg(target_arch = "x86_64")]
const AVX: FloatKernels = FloatKernels { complex_mac: avx::complex_mac, butterflies: avx::butterflies, scale: avx::scale, vector: true };

#[doc(hidden)]
pub fn vector_kernels() -> Option<FloatKernels> {
    #[cfg(target_arch = "x86_64")]
    if cpu().avx {
        return Some(AVX);
    }
    None
}

pub mod scalar {
    pub fn complex_mac(yr: &mut [f32], yi: &mut [f32], xr: &[f32], xi: &[f32], hr: &[f32], hi: &[f32]) {
        let n = yr.len();
        assert!(yi.len() == n && xr.len() == n && xi.len() == n && hr.len() == n && hi.len() == n);
        for bin in 0..n {
            yr[bin] += xr[bin] * hr[bin] - xi[bin] * hi[bin];
            yi[bin] += xr[bin] * hi[bin] + xi[bin] * hr[bin];
        }
    }

    pub fn butterflies(ar: &mut [f32], ai: &mut [f32], br: &mut [f32], bi: &mut [f32], wr: &[f32], wi: &[f32]) {
        let n = ar.len();
        assert!(ai.len() == n && br.len() == n && bi.len() == n && wr.len() == n && wi.len() == n);
        for k in 0..n {
            let (tr, ti) = (br[k] * wr[k] - bi[k] * wi[k], br[k] * wi[k] + bi[k] * wr[k]);
            br[k] = ar[k] - tr;
            bi[k] = ai[k] - ti;
            ar[k] += tr;
            ai[k] += ti;
        }
    }

    pub fn scale(out: &mut [f32], input: &[f32], factor: f32) {
        assert_eq!(out.len(), input.len());
        for (o, &v) in out.iter_mut().zip(input) {
            *o = v * factor;
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod avx {
    use std::arch::x86_64::{
        _mm256_add_ps, _mm256_loadu_ps, _mm256_mul_ps, _mm256_set1_ps, _mm256_storeu_ps, _mm256_sub_ps,
    };

    const LANES: usize = 8;

    #[target_feature(enable = "avx")]
    unsafe fn complex_mac_avx(yr: &mut [f32], yi: &mut [f32], xr: &[f32], xi: &[f32], hr: &[f32], hi: &[f32], n: usize) {
        let whole = n / LANES * LANES;
        let mut k = 0;
        while k < whole {
            unsafe {
                let (vxr, vxi) = (_mm256_loadu_ps(xr.as_ptr().add(k)), _mm256_loadu_ps(xi.as_ptr().add(k)));
                let (vhr, vhi) = (_mm256_loadu_ps(hr.as_ptr().add(k)), _mm256_loadu_ps(hi.as_ptr().add(k)));
                let re = _mm256_sub_ps(_mm256_mul_ps(vxr, vhr), _mm256_mul_ps(vxi, vhi));
                let im = _mm256_add_ps(_mm256_mul_ps(vxr, vhi), _mm256_mul_ps(vxi, vhr));
                _mm256_storeu_ps(yr.as_mut_ptr().add(k), _mm256_add_ps(_mm256_loadu_ps(yr.as_ptr().add(k)), re));
                _mm256_storeu_ps(yi.as_mut_ptr().add(k), _mm256_add_ps(_mm256_loadu_ps(yi.as_ptr().add(k)), im));
            }
            k += LANES;
        }
        super::scalar::complex_mac(&mut yr[whole..n], &mut yi[whole..n], &xr[whole..n], &xi[whole..n], &hr[whole..n], &hi[whole..n]);
    }

    #[target_feature(enable = "avx")]
    unsafe fn butterflies_avx(ar: &mut [f32], ai: &mut [f32], br: &mut [f32], bi: &mut [f32], wr: &[f32], wi: &[f32], n: usize) {
        let whole = n / LANES * LANES;
        let mut k = 0;
        while k < whole {
            unsafe {
                let (vbr, vbi) = (_mm256_loadu_ps(br.as_ptr().add(k)), _mm256_loadu_ps(bi.as_ptr().add(k)));
                let (vwr, vwi) = (_mm256_loadu_ps(wr.as_ptr().add(k)), _mm256_loadu_ps(wi.as_ptr().add(k)));
                let tr = _mm256_sub_ps(_mm256_mul_ps(vbr, vwr), _mm256_mul_ps(vbi, vwi));
                let ti = _mm256_add_ps(_mm256_mul_ps(vbr, vwi), _mm256_mul_ps(vbi, vwr));
                let (var, vai) = (_mm256_loadu_ps(ar.as_ptr().add(k)), _mm256_loadu_ps(ai.as_ptr().add(k)));
                _mm256_storeu_ps(br.as_mut_ptr().add(k), _mm256_sub_ps(var, tr));
                _mm256_storeu_ps(bi.as_mut_ptr().add(k), _mm256_sub_ps(vai, ti));
                _mm256_storeu_ps(ar.as_mut_ptr().add(k), _mm256_add_ps(var, tr));
                _mm256_storeu_ps(ai.as_mut_ptr().add(k), _mm256_add_ps(vai, ti));
            }
            k += LANES;
        }
        super::scalar::butterflies(&mut ar[whole..n], &mut ai[whole..n], &mut br[whole..n], &mut bi[whole..n], &wr[whole..n], &wi[whole..n]);
    }

    #[target_feature(enable = "avx")]
    unsafe fn scale_avx(out: &mut [f32], input: &[f32], factor: f32, n: usize) {
        let whole = n / LANES * LANES;
        let f = _mm256_set1_ps(factor);
        let mut k = 0;
        while k < whole {
            unsafe { _mm256_storeu_ps(out.as_mut_ptr().add(k), _mm256_mul_ps(_mm256_loadu_ps(input.as_ptr().add(k)), f)) };
            k += LANES;
        }
        super::scalar::scale(&mut out[whole..n], &input[whole..n], factor);
    }

    pub(super) fn complex_mac(yr: &mut [f32], yi: &mut [f32], xr: &[f32], xi: &[f32], hr: &[f32], hi: &[f32]) {
        let n = yr.len();
        assert!(yi.len() == n && xr.len() == n && xi.len() == n && hr.len() == n && hi.len() == n);
        unsafe { complex_mac_avx(yr, yi, xr, xi, hr, hi, n) }
    }

    pub(super) fn butterflies(ar: &mut [f32], ai: &mut [f32], br: &mut [f32], bi: &mut [f32], wr: &[f32], wi: &[f32]) {
        let n = ar.len();
        assert!(ai.len() == n && br.len() == n && bi.len() == n && wr.len() == n && wi.len() == n);
        unsafe { butterflies_avx(ar, ai, br, bi, wr, wi, n) }
    }

    pub(super) fn scale(out: &mut [f32], input: &[f32], factor: f32) {
        let n = out.len();
        assert_eq!(input.len(), n);
        unsafe { scale_avx(out, input, factor, n) }
    }
}
