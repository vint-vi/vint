//! Short forms for frequently repeated shader operations. No fast-math
//! flags, changes to the execution mask, or assumptions about finite inputs.

use super::{Bin, Cast, Lower, V, flags, pred};

const HALF_MIN_NORMAL: u32 = 0x3880_0000;
const HALF_REBASE: u32 = 0x3800_0000;
const RNE_BIAS: u32 = 0xfff_u32.wrapping_sub(HALF_REBASE);
const HALF_GRID: u32 = 0x3f00_0000;
const SCALE: u32 = 0x4b80_0000;

fn clamp_indices(args: [Option<u32>; 3]) -> Option<(usize, usize)> {
    let mut bounds = args.into_iter().enumerate().filter_map(|(i, bits)| {
        let x = f32::from_bits(bits?);
        (x.is_normal() || x == 0.0).then_some((i, x))
    });
    let (i, a) = bounds.next()?;
    let (j, b) = bounds.next()?;
    // A clamp with both bounds zero can lose the sign chosen by the
    // three-operand expression. Keep the full form for equal bounds.
    if a == b {
        return None;
    }
    Some(if a < b { (i, j) } else { (j, i) })
}

impl Lower<'_> {
    /// Two finite bounds turn the median into a clamp. Do the lower
    /// bound first so FMax(NaN, lo) gives lo, the minimum of the numbers.
    /// Require RDNA's signed-zero ordering and skip subnormal bounds.
    pub(super) fn constant_clamp(&mut self, args: [V; 3]) -> Option<V> {
        let (lo, hi) = clamp_indices(args.map(|v| self.s.m.float_bits(v)))?;
        let lower = self.binary(35, args[3 - lo - hi], args[lo]);
        Some(self.binary(36, lower, args[hi]))
    }

    /// Convert nonnegative magnitudes, then put the original sign back.
    /// A normal half retains the top 10 fraction bits. For nearest-even,
    /// add half a step minus one plus the retained low bit. The carry
    /// naturally increments the exponent, including at 65520.
    pub(super) fn compact_half(&mut self, f: V, rtz: bool) -> V {
        let c = self.cur;
        let x = self.as_int(f);
        let k = |l: &mut Self, v| l.s.m.i32(v);
        let (shift, high, sign_mask, abs_mask) = (
            k(self, 13),
            k(self, 16),
            k(self, 0x8000),
            k(self, 0x7fff_ffff),
        );
        let high_bits = self.s.m.bin(c, Bin::LShr, x, high);
        let sign = self.s.m.bin(c, Bin::And, high_bits, sign_mask);
        let bits = self.s.m.bin(c, Bin::And, x, abs_mask);
        let magnitude = self.as_float(bits);
        let min = k(self, HALF_MIN_NORMAL);
        let small = self.s.m.cmp(c, pred::IULT, bits, min);
        let (normal, denormal, special) = if rtz {
            let bias = k(self, HALF_REBASE);
            let n = self.s.m.bin(c, Bin::Sub, bits, bias);
            let n = self.s.m.bin(c, Bin::LShr, n, shift);
            let max = k(self, 0x7bff);
            let n = self.s.op(
                c,
                "binary.i32",
                super::Attr::ReadNone,
                self.s.t.i32,
                40,
                &[n, max],
            );

            // 2^24 scales a subnormal half into [0,1024). Discard all
            // other inputs before FpToUi, including signalling NaNs.
            let zero = self.s.m.f32(0);
            let bounded = self.s.m.select(c, small, magnitude, zero);
            let scale = self.s.m.f32(SCALE);
            let units = self.s.m.bin(c, Bin::Mul, bounded, scale);
            let d = self.s.m.cast(c, Cast::FpToUi, units, self.s.t.i32);

            // Infinity stays infinity, NaNs keep the high payload and
            // are quieted just as in the integer fallback.
            let inf = k(self, 0x7f80_0000);
            let half_inf = k(self, 0x7c00);
            let nan = self.s.m.cmp(c, pred::IUGT, bits, inf);
            let payload = self.s.m.bin(c, Bin::LShr, bits, shift);
            let mask = k(self, 0x3ff);
            let payload = self.s.m.bin(c, Bin::And, payload, mask);
            let quiet = k(self, 0x7e00);
            let payload = self.s.m.bin(c, Bin::Or, payload, quiet);
            (n, d, self.s.m.select(c, nan, payload, half_inf))
        } else {
            let one = k(self, 1);
            let top = self.s.m.bin(c, Bin::LShr, bits, shift);
            let odd = self.s.m.bin(c, Bin::And, top, one);
            let bias = k(self, RNE_BIAS);
            let n = self.s.m.bin(c, Bin::Add, bits, bias);
            let n = self.s.m.bin(c, Bin::Add, n, odd);
            let n = self.s.m.bin(c, Bin::LShr, n, shift);
            let max = k(self, 0x7c00);
            let n = self.s.op(
                c,
                "binary.i32",
                super::Attr::ReadNone,
                self.s.t.i32,
                40,
                &[n, max],
            );

            // In [0.5, 1) an f32 step is exactly 2^-24. The add does
            // the single rounding to the half subnormal grid, including
            // the tie between the largest subnormal and smallest normal.
            let half = self.s.m.f32(HALF_GRID);
            let sum = self.s.m.bin(c, Bin::Add, magnitude, half);
            let sum = self.as_int(sum);
            let base = k(self, HALF_GRID);
            let d = self.s.m.bin(c, Bin::Sub, sum, base);

            // Keep the original native conversion for infinity and NaN,
            // including its choice of NaN payload on this device.
            self.s.flags |= flags::NATIVE_16BIT;
            let (ty, i16t) = (self.s.m.half(), self.s.m.int(16));
            let h = self.s.m.cast(c, Cast::FpTrunc, magnitude, ty);
            let hb = self.s.m.cast(c, Cast::Bitcast, h, i16t);
            (n, d, self.s.m.cast(c, Cast::ZExt, hb, self.s.t.i32))
        };
        let finite = self.s.m.select(c, small, denormal, normal);
        let infinity = k(self, 0x7f80_0000);
        let exceptional = self.s.m.cmp(c, pred::IUGE, bits, infinity);
        let result = self.s.m.select(c, exceptional, special, finite);
        self.s.m.bin(c, Bin::Or, result, sign)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_requires_distinct_finite_normal_or_zero_bounds() {
        let one = Some(1.0f32.to_bits());
        let zero = Some(0);
        assert_eq!(clamp_indices([one, None, zero]), Some((2, 0)));
        assert_eq!(clamp_indices([None, zero, one]), Some((1, 2)));
        for other in [
            None,
            Some(1),
            Some(f32::INFINITY.to_bits()),
            Some(f32::NAN.to_bits()),
            one,
        ] {
            assert_eq!(clamp_indices([one, None, other]), None);
        }
        assert_eq!(clamp_indices([zero, Some((-0.0f32).to_bits()), None]), None);
    }

    /// Host evaluation of the finite magnitude expressions in compact_half.
    fn narrow(f: f32, rtz: bool) -> u32 {
        let b = f.to_bits() & 0x7fff_ffff;
        let h = match (b < HALF_MIN_NORMAL, rtz) {
            (true, true) => (f.abs() * f32::from_bits(SCALE)) as u32,
            (true, false) => (f.abs() + f32::from_bits(HALF_GRID)).to_bits() - HALF_GRID,
            (false, true) => ((b - HALF_REBASE) >> 13).min(0x7bff),
            (false, false) => ((b.wrapping_add(RNE_BIAS) + ((b >> 13) & 1)) >> 13).min(0x7c00),
        };
        h | (f.to_bits() >> 16 & 0x8000)
    }

    #[test]
    fn half_rounding_on_both_sides_of_every_finite_boundary() {
        // Construct the exact representable interval in multiples of the
        // half unit, independently of the f32 bit bias in the emitter.
        for h in 0..0x7c00u32 {
            let exp = (h >> 10) as i32;
            let step = 2f32.powi(exp.max(1) - 25);
            let lo = step * ((h & 1023) + if exp == 0 { 0 } else { 1024 }) as f32;
            let mid = lo + step / 2.0;
            for (x, nearest, trunc) in [
                (lo, h, h),
                (lo.next_up(), h, h),
                (mid.next_down(), h, h),
                (mid, h + (h & 1), h),
                (mid.next_up(), h + 1, h),
                ((lo + step).next_down(), h + 1, h),
            ] {
                for (v, sign) in [(x, 0), (-x, 0x8000)] {
                    assert_eq!(narrow(v, true), sign | trunc);
                    assert_eq!(narrow(v, false), sign | nearest);
                }
            }
        }
        assert_eq!(narrow(f32::MAX, false), 0x7c00);
        assert_eq!(narrow(-f32::MAX, true), 0xfbff);
    }
}
