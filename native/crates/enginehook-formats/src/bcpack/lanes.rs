// VINT, 2026-12-30. AVX2 BCPack lane scheduler.
use super::*;

pub(super) const BC1_WIDTHS: [u8; 12] = [7, 7, 4, 5, 4, 4, 5, 4, 7, 7, 7, 7];
pub(super) const BC2_WIDTHS: [u8; 15] = [3, 3, 3, 3, 3, 3, 3, 3, 3, 3, 4, 5, 4, 7, 7];
pub(super) const BC3_WIDTHS: [u8; 12] = [3, 3, 7, 5, 5, 5, 5, 4, 5, 4, 7, 7];
pub(super) const BC4_WIDTHS: [u8; 12] = [7, 7, 7, 7, 5, 5, 5, 5, 5, 5, 5, 5];
pub(super) const BC5_WIDTHS: [u8; 12] = [3, 3, 7, 7, 5, 5, 5, 5, 5, 5, 5, 5];
pub(super) const BC6_WIDTHS: [u8; 16] = [3, 3, 7, 7, 7, 4, 4, 4, 5, 5, 5, 7, 7, 7, 7, 4];
pub(super) const BC7_WIDTHS: [u8; 16] = [3, 3, 7, 7, 7, 7, 7, 6, 6, 4, 5, 7, 7, 7, 7, 4];

#[derive(Clone, Copy)]
pub(super) struct Lane {
    pub(super) phase: u8,
    pub(super) model: u8,
    pub(super) x: u32,
    pub(super) left: u32,
    pub(super) remaining: usize,
    pub(super) reset: bool,
    pub(super) long: bool,
    pub(super) zeros: u8,
    pub(super) latch: i16,
    pub(super) out: i16,
}

impl Lane {
    pub(super) const fn new(target: usize) -> Self {
        Self {
            phase: 0,
            model: 0,
            x: 0,
            left: 0,
            remaining: target,
            reset: false,
            long: false,
            zeros: 0,
            latch: NONE,
            out: NONE,
        }
    }

    #[inline(always)]
    pub(super) fn decode_symbol(model: &ModelTable, x: u32) -> (u8, u32) {
        let slot16 = x as u16;
        let mut b = usize::from(model.slot_hi[(slot16 >> 8) as usize]) & 15;
        while model.buckets[b].last_slot < slot16 {
            b = (b + 1) & 15;
        }
        let entry = &model.buckets[b];
        let offset = u32::from(slot16).wrapping_sub(u32::from(entry.eff_start));
        let q = ((u64::from(offset) * entry.recip) >> 32) as u32;
        let sym = (u32::from(entry.base_sym) + q) as u8;
        let f = u32::from(entry.eff_freq);
        (
            sym,
            (x >> 16)
                .wrapping_sub(q)
                .wrapping_mul(f)
                .wrapping_add(offset),
        )
    }

    #[inline]
    pub(super) fn step_slow(&mut self, width: u8, t: &Tables) -> Result<(), Error> {
        if self.phase < 3 {
            if self.latch < 0 {
                return Ok(());
            }
            let b = self.latch as u8;
            self.latch = NONE;
            match self.phase {
                0 => {
                    let group = width
                        .checked_sub(b >> 6)
                        .filter(|&g| g < 8)
                        .ok_or(Error("invalid lane alphabet"))?;
                    self.model = group * 16 + (b & 15);
                    self.reset = b & 0x10 != 0;
                    self.long = b & 0x20 != 0;
                    self.zeros = 0;
                    self.left = 0;
                    self.phase = 1;
                }
                1 if self.long => {
                    self.left = b.into();
                    self.phase = 2;
                }
                1 => {
                    self.left = u32::from(b) + 1;
                    self.phase = 3;
                }
                _ => {
                    self.left = (u32::from(b) << 8 | self.left) + 257;
                    self.phase = 3;
                }
            }
            return Ok(());
        }
        if self.phase == 5 {
            return Ok(());
        }
        if self.phase == 3
            && self.x < LOW
            && self.left > 0
            && self.latch >= 0
        {
            self.x = self.x << 8 | self.latch as u32;
            self.latch = NONE;
            self.left -= 1;
        }
        if self.reset && self.left == 0 {
            while self.x != 0 && self.x < LOW && self.zeros < 2 {
                self.x <<= 8;
                self.zeros += 1;
            }
        }
        let before = self.x;
        if before > LOW && self.remaining > 0 {
            if before as u16 == 0 {
                return Err(Error("unused rANS slot"));
            }
            let (sym, next) = Self::decode_symbol(&t.models[usize::from(self.model)], before);
            self.x = next;
            self.out = i16::from(sym);
            self.remaining -= 1;
        }
        if self.phase == 3 && self.left == 0 {
            if self.remaining == 0 {
                self.phase = 5;
            } else if before == LOW {
                self.phase = 0;
                self.zeros = 0;
                if self.reset {
                    self.x = 0;
                }
            } else {
                self.phase = 4;
            }
        } else if self.phase == 4 && before <= LOW {
            if self.remaining == 0 {
                self.phase = 5;
            } else {
                if self.reset && before != LOW {
                    return Err(Error("invalid flushed fragment"));
                }
                self.phase = 0;
                self.zeros = 0;
                if self.reset {
                    self.x = 0;
                }
            }
        }
        Ok(())
    }
}

pub(super) fn lanes_strip<const LANES: usize, const PER: usize, const STRIDE: usize>(
    t: &Tables,
    widths: &[u8; LANES],
    lanes: &mut [Lane; LANES],
    src: &[u8],
    src_pos: &mut usize,
    records: &mut [[u8; STRIDE]],
) -> Result<(), Error> {
    debug_assert!(PER == 1 || PER == 2);
    debug_assert_eq!(STRIDE, LANES * PER);
    if records.is_empty() {
        return Ok(());
    }
    let symbols = records.len() * PER;
    let mut pos = 0;
    let final_strip = records.len() * PER
        == lanes[0].remaining + usize::from(lanes[0].out >= 0);
    let mut slots = 0u32;
    let mut idle = 0;
    #[cfg(target_arch = "x86_64")]
    if avx2::enabled() {
        // SAFETY: enabled() checks the processor.
        let full = unsafe {
            avx2::strip::<LANES, PER, STRIDE>(
                t, widths, lanes, src, src_pos, records, &mut pos, &mut slots, &mut idle,
            )
        }?;
        if full && !final_strip {
            return Ok(());
        }
    }
    loop {
        let mut rounds = u32::MAX as usize;
        for lane in lanes.iter() {
            if lane.phase != 3 {
                rounds = 0;
                break;
            }
            rounds = rounds.min(lane.left as usize).min(lane.remaining);
        }
        rounds = rounds.saturating_sub(1);
        while rounds > 0 && src.len() - *src_pos >= ROUND_BYTES {
            let mut taken = 0;
            let mut progress = false;
            for (j, lane) in lanes.iter_mut().enumerate() {
                let bit = 1u32 << j;
                let need = lane.latch < 0;
                if lane.out >= 0 && slots & bit != 0 || need && taken == ROUND_BYTES {
                    continue;
                }
                if need {
                    lane.latch = i16::from(src[*src_pos + taken]);
                    taken += 1;
                    progress = true;
                }
                if lane.out >= 0 {
                    records[pos / PER][j * PER + pos % PER] = lane.out as u8;
                    lane.out = NONE;
                    slots |= bit;
                    progress = true;
                }
                let mut x = lane.x;
                if x < LOW && lane.latch >= 0 {
                    x = (x << 8) | lane.latch as u32;
                    lane.latch = NONE;
                    lane.left -= 1;
                }
                if x > LOW {
                    if x as u16 == 0 {
                        return Err(Error("unused rANS slot"));
                    }
                    let (sym, next) = Lane::decode_symbol(&t.models[usize::from(lane.model)], x);
                    lane.x = next;
                    lane.out = i16::from(sym);
                    lane.remaining -= 1;
                } else {
                    lane.x = x;
                }
            }
            *src_pos += taken;
            if slots == (1 << LANES) - 1 {
                slots = 0;
                pos += 1;
                if !final_strip && pos == symbols {
                    return Ok(());
                }
            }
            idle = if progress { 0 } else { idle + 1 };
            if idle > 64 {
                return Err(Error("the stream ends early or is corrupt"));
            }
            rounds -= 1;
        }
        let mut taken = 0;
        let mut stalled = 0u32;
        let mut progress = false;
        for (j, lane) in lanes.iter_mut().enumerate() {
            let bit = 1u32 << j;
            let blocked = lane.out >= 0 && slots & bit != 0;
            let need = lane.latch < 0 && (lane.phase < 3 || lane.phase == 3 && lane.left > 0);
            if blocked || need && (taken == ROUND_BYTES || *src_pos == src.len()) {
                stalled |= bit;
                continue;
            }
            if need {
                lane.latch = i16::from(src[*src_pos]);
                *src_pos += 1;
                taken += 1;
                progress = true;
            }
            if lane.out >= 0 {
                if pos >= symbols {
                    return Err(Error("too many lane symbols"));
                }
                records[pos / PER][j * PER + pos % PER] = lane.out as u8;
                lane.out = NONE;
                slots |= bit;
                progress = true;
            }
        }
        let mut finished = true;
        for (j, (lane, &width)) in lanes.iter_mut().zip(widths).enumerate() {
            if stalled & (1 << j) == 0 {
                let phase = lane.phase;
                lane.step_slow(width, t)?;
                progress |= phase != lane.phase;
            }
            finished &= lane.phase == 5 && lane.out < 0;
        }
        if slots == (1 << LANES) - 1 {
            slots = 0;
            pos += 1;
        }
        if !final_strip && pos == symbols {
            return Ok(());
        }
        if finished {
            if pos != symbols || lanes.iter().any(|lane| {
                !matches!(lane.x, LOW | 0x10000 | 0x100) || lane.remaining != 0
            }) {
                return Err(Error("invalid lane terminal state"));
            }
            if src[*src_pos..].iter().any(|&b| b != 0) {
                return Err(Error("nonzero data after the stream"));
            }
            return Ok(());
        }
        idle = if progress { 0 } else { idle + 1 };
        if idle > 64 {
            return Err(Error("the stream ends early or is corrupt"));
        }
    }
}

#[inline(always)]
pub(super) fn interleave(a: u8, b: u8) -> u8 {
    SPREAD4[usize::from(a & 15)] | (SPREAD4[usize::from(b & 15)] << 1)
}

#[inline(always)]
pub(super) fn wide(a: u8, b: u8) -> u16 {
    SPREAD8[usize::from(a)] | (SPREAD8[usize::from(b)] << 1)
}

#[inline(always)]
pub(super) fn references_unpaired(s: &[u8]) -> (usize, usize) {
    let d = s[0];
    let ix = s[1];
    let delta = (d >> 1) ^ (d & 1).wrapping_neg();
    (usize::from(ix.wrapping_add(delta)), usize::from(ix))
}

#[inline(always)]
pub(super) fn references_paired(s: &[u8]) -> (usize, usize) {
    let d = interleave(s[0], s[1]);
    let ix = interleave(s[2], s[3]);
    let delta = (d >> 1) ^ (d & 1).wrapping_neg();
    (usize::from(ix.wrapping_add(delta)), usize::from(ix))
}

#[inline(always)]
pub(super) fn pick<'a, T>(
    i: usize,
    r: usize,
    history: &'a [T; HISTORY],
    dictionary: &'a [T],
    zero: &'a T,
) -> &'a T {
    if r == 0 {
        zero
    } else if r <= i {
        &history[(i - r) & (HISTORY - 1)]
    } else {
        &dictionary[r - i - 1]
    }
}

#[inline(always)]
pub(super) fn zz_u8(v: u8) -> u8 {
    (v >> 1) ^ (v & 1).wrapping_neg()
}

#[inline(always)]
pub(super) fn swar_add2(a: u32, b: u32) -> u32 {
    let sum_lo = (a & 0x5555_5555) + (b & 0x5555_5555);
    let sum_hi = (a ^ b) & 0xaaaa_aaaa;
    sum_lo ^ sum_hi
}

#[inline(always)]
pub(super) fn swar_bc1_code(ix: u32) -> u32 {
    let lo = (ix >> 1) & 0x5555_5555;
    let hi = (ix ^ (ix << 1)) & 0xaaaa_aaaa;
    lo | hi
}

#[inline(always)]
pub(super) fn swar_add3(a: u64, b: u64) -> u64 {
    let sum_lo = (a & M3_LO2) + (b & M3_LO2);
    let sum_hi = (a ^ b) & M3_HI1;
    sum_lo ^ sum_hi
}

#[inline(always)]
pub(super) fn swar_bc4_code(ix: u64) -> u64 {
    let nz = (ix | (ix >> 1) | (ix >> 2)) & M3_LSB;
    let s7 = (ix & (ix >> 1) & (ix >> 2)) & M3_LSB;
    swar_add3(ix, nz + s7)
}

#[inline(always)]
pub(super) fn quads_packed(rank_quad: &[u16; 256], s0: u8, s1: u8, s2: u8, s3: u8) -> u32 {
    u32::from(rank_quad[usize::from(s0)])
        | (u32::from(rank_quad[usize::from(s1)]) << 4)
        | (u32::from(rank_quad[usize::from(s2)]) << 16)
        | (u32::from(rank_quad[usize::from(s3)]) << 20)
}

#[inline(always)]
pub(super) fn pairs_packed(rank_pair: &[u8; 64], s: &[u8]) -> u64 {
    u64::from(rank_pair[usize::from(s[0] & 63)])
        | (u64::from(rank_pair[usize::from(s[1] & 63)]) << 6)
        | (u64::from(rank_pair[usize::from(s[2] & 63)]) << 12)
        | (u64::from(rank_pair[usize::from(s[3] & 63)]) << 18)
        | (u64::from(rank_pair[usize::from(s[4] & 63)]) << 24)
        | (u64::from(rank_pair[usize::from(s[5] & 63)]) << 30)
        | (u64::from(rank_pair[usize::from(s[6] & 63)]) << 36)
        | (u64::from(rank_pair[usize::from(s[7] & 63)]) << 42)
}

#[inline(always)]
pub(super) fn write_bc1_color(ep: &[u8; 6], ix: u32, out: &mut [u8]) {
    let c0 = (u16::from(ep[0]) << 11) | (u16::from(ep[1]) << 5) | u16::from(ep[2]);
    let c1 = (u16::from(ep[3]) << 11) | (u16::from(ep[4]) << 5) | u16::from(ep[5]);
    let bits = swar_bc1_code(ix);
    let block = u64::from(c0) | (u64::from(c1) << 16) | (u64::from(bits) << 32);
    out[..8].copy_from_slice(&block.to_le_bytes());
}

#[inline(always)]
pub(super) fn write_bc4_alpha(e0: u8, e1: u8, ix: u64, out: &mut [u8]) {
    let bits = swar_bc4_code(ix);
    let block = u64::from(e0 ^ 0x80) | (u64::from(e1 ^ 0x80) << 8) | (bits << 16);
    out[..8].copy_from_slice(&block.to_le_bytes());
}
