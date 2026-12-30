//! Bulk reads of write-combined memory (D3D12 upload heaps): one copy with
//! streaming loads (`movntdqa`) into cached memory, instead of scalar loads
//! that each pull an uncached line.
//!
//! Write-combined memory is uncached for CPU reads: plain loads and `memcpy`
//! run at a fraction of a GB/s, while `movntdqa` fills a streaming load
//! buffer one 64-byte line at a time and serves the rest of the line from it.
//! On write-back (cached) memory `movntdqa` behaves as an ordinary load, so
//! the kernel is correct for any memory; it only pays off on write-combined.

#[cfg(test)]
mod tests;

/// The instruction set a copy uses, chosen once from the CPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    /// 32-byte `vmovntdqa` (AVX2).
    Avx2,
    /// 16-byte `movntdqa` (SSE4.1).
    Sse41,
    /// `ptr::copy_nonoverlapping` (no streaming load on this CPU).
    Plain,
}

impl Kernel {
    /// The best kernel this CPU runs.
    pub fn chosen() -> Kernel {
        let cpu = crate::cpu();
        if cpu.avx2 {
            Kernel::Avx2
        } else if cpu.sse41 {
            Kernel::Sse41
        } else {
            Kernel::Plain
        }
    }

    /// Every kernel this CPU runs, best first (tests compare them).
    pub fn available() -> Vec<Kernel> {
        let cpu = crate::cpu();
        let mut all = Vec::new();
        if cpu.avx2 {
            all.push(Kernel::Avx2);
        }
        if cpu.sse41 {
            all.push(Kernel::Sse41);
        }
        all.push(Kernel::Plain);
        all
    }

    /// The alignment of the blocks the kernel loads (1: no blocks).
    pub const fn block(self) -> usize {
        match self {
            Kernel::Avx2 => 32,
            Kernel::Sse41 => 16,
            Kernel::Plain => 1,
        }
    }
}

/// Copies `dst.len()` bytes from `src` into `dst` with the CPU's best
/// streaming load ([`Kernel::chosen`]).
///
/// # Safety
///
/// `[src, src + dst.len())` is readable and nothing writes it during the
/// copy. The kernel loads whole aligned blocks (32 bytes with AVX2), so the
/// aligned block around the first and the last byte must be readable too:
/// always so for memory mapped by pages (an aligned block never crosses a
/// page), which every D3D12 mapping and `VirtualAlloc` range is.
pub unsafe fn copy_uncached(dst: &mut [u8], src: *const u8) {
    unsafe { copy_uncached_with(Kernel::chosen(), dst, src) }
}

/// [`copy_uncached`] with a given kernel, which this CPU must run.
///
/// # Safety
///
/// As [`copy_uncached`]; `kernel` is one of [`Kernel::available`].
pub unsafe fn copy_uncached_with(kernel: Kernel, dst: &mut [u8], src: *const u8) {
    let len = dst.len();
    if len == 0 {
        return;
    }
    let dst = dst.as_mut_ptr();
    match kernel {
        #[cfg(target_arch = "x86_64")]
        Kernel::Avx2 => unsafe { x86::copy_avx2(dst, src, len) },
        #[cfg(target_arch = "x86_64")]
        Kernel::Sse41 => unsafe { x86::copy_sse41(dst, src, len) },
        _ => unsafe { std::ptr::copy_nonoverlapping(src, dst, len) },
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::{
        __m128i, __m256i, _mm_mfence, _mm_storeu_si128, _mm_stream_load_si128, _mm256_storeu_si256,
        _mm256_stream_load_si256,
    };
    use std::ptr::copy_nonoverlapping;

    /// The part of the aligned block at `block` that lies in
    /// `[start, end)`, through a stack copy (first and last block).
    macro_rules! partial {
        ($load:ident, $store:ident, $ty:ty, $width:expr, $block:expr, $start:expr, $end:expr, $dst:expr) => {{
            let mut tmp = [0u8; $width];
            $store(tmp.as_mut_ptr().cast::<$ty>(), $load($block as *const $ty));
            let from = $start.max($block);
            let to = $end.min($block + $width);
            copy_nonoverlapping(tmp.as_ptr().add(from - $block), $dst.add(from - $start), to - from);
        }};
    }

    /// `len > 0`. `mfence` first: a streaming load may otherwise be served
    /// from a streaming load buffer filled before the title's last write.
    #[target_feature(enable = "avx2")]
    pub(super) unsafe fn copy_avx2(dst: *mut u8, src: *const u8, len: usize) {
        unsafe {
            _mm_mfence();
            let start = src as usize;
            let end = start + len;
            let mut block = start & !31;
            if block != start || end - block < 32 {
                partial!(_mm256_stream_load_si256, _mm256_storeu_si256, __m256i, 32, block, start, end, dst);
                block += 32;
            }
            // Two lines per round: four loads in flight.
            while block + 128 <= end {
                let p = block as *const __m256i;
                let (a, b, c, d) = (
                    _mm256_stream_load_si256(p),
                    _mm256_stream_load_si256(p.add(1)),
                    _mm256_stream_load_si256(p.add(2)),
                    _mm256_stream_load_si256(p.add(3)),
                );
                let o = dst.add(block - start).cast::<__m256i>();
                _mm256_storeu_si256(o, a);
                _mm256_storeu_si256(o.add(1), b);
                _mm256_storeu_si256(o.add(2), c);
                _mm256_storeu_si256(o.add(3), d);
                block += 128;
            }
            while block + 32 <= end {
                let v = _mm256_stream_load_si256(block as *const __m256i);
                _mm256_storeu_si256(dst.add(block - start).cast::<__m256i>(), v);
                block += 32;
            }
            if block < end {
                partial!(_mm256_stream_load_si256, _mm256_storeu_si256, __m256i, 32, block, start, end, dst);
            }
        }
    }

    /// As [`copy_avx2`] with 16-byte loads.
    #[target_feature(enable = "sse4.1")]
    pub(super) unsafe fn copy_sse41(dst: *mut u8, src: *const u8, len: usize) {
        unsafe {
            _mm_mfence();
            let start = src as usize;
            let end = start + len;
            let mut block = start & !15;
            if block != start || end - block < 16 {
                partial!(_mm_stream_load_si128, _mm_storeu_si128, __m128i, 16, block, start, end, dst);
                block += 16;
            }
            // One line per round: four loads in flight.
            while block + 64 <= end {
                let p = block as *const __m128i;
                let (a, b, c, d) = (
                    _mm_stream_load_si128(p),
                    _mm_stream_load_si128(p.add(1)),
                    _mm_stream_load_si128(p.add(2)),
                    _mm_stream_load_si128(p.add(3)),
                );
                let o = dst.add(block - start).cast::<__m128i>();
                _mm_storeu_si128(o, a);
                _mm_storeu_si128(o.add(1), b);
                _mm_storeu_si128(o.add(2), c);
                _mm_storeu_si128(o.add(3), d);
                block += 64;
            }
            while block + 16 <= end {
                let v = _mm_stream_load_si128(block as *const __m128i);
                _mm_storeu_si128(dst.add(block - start).cast::<__m128i>(), v);
                block += 16;
            }
            if block < end {
                partial!(_mm_stream_load_si128, _mm_storeu_si128, __m128i, 16, block, start, end, dst);
            }
        }
    }
}
