use super::*;

#[derive(Default)]
pub(super) struct Bits {
    pub(super) lo: u64,
    pub(super) hi: u64,
    pub(super) at: u32,
}

impl Bits {
    #[inline(always)]
    pub(super) fn put(&mut self, value: u64, n: u32) {
        if n > 0 {
            let masked = value & ((1u64 << n) - 1);
            self.put_unmasked(masked, n);
        }
    }

    #[inline(always)]
    pub(super) fn put_unmasked(&mut self, value: u64, n: u32) {
        let at = self.at;
        if at < 64 {
            self.lo |= value << at;
            self.hi |= (value >> 1) >> (63 - at);
        } else if at < 128 {
            self.hi |= value << (at - 64);
        }
        self.at = at + n;
    }

    #[inline(always)]
    pub(super) fn write_to(&self, out: &mut [u8]) {
        out[..8].copy_from_slice(&self.lo.to_le_bytes());
        out[8..16].copy_from_slice(&self.hi.to_le_bytes());
    }

    #[cfg(test)]
    pub(super) fn to_le_bytes(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        self.write_to(&mut out);
        out
    }
}

#[inline(always)]
pub(super) fn decode_index_set(
    bytes: [u8; 8],
    bits: u8,
    ref_ix: &[i16; 16],
    ref_bits: u8,
    dst: &mut [i16; 16],
) {
    let sh = 16 - u32::from(bits);
    let mut raw = [0i16; 16];
    for k in 0..6 {
        let [e, o] = NIBBLES[usize::from(bytes[k])];
        raw[2 * k] = i16::from(o);
        raw[2 * k + 1] = i16::from(e);
    }
    for k in 6..8 {
        let [e, o] = NIBBLES[usize::from(bytes[k])];
        raw[2 * k] = i16::from(e);
        raw[2 * k + 1] = i16::from(o);
    }
    if ref_bits == 0 || ref_bits > 16 {
        for p in 0..16 {
            dst[p] = ((raw[p] as u16) << sh) as i16 >> sh;
        }
    } else if ref_bits == bits {
        for p in 0..16 {
            let sum = (raw[p] as u16).wrapping_add(ref_ix[p] as u16) << sh;
            dst[p] = (sum as i16) >> sh;
        }
    } else {
        let ref_sh = 16 - u32::from(ref_bits);
        for p in 0..16 {
            let sum = ((raw[p] as u16) << sh).wrapping_add((ref_ix[p] as u16) << ref_sh);
            dst[p] = (sum as i16) >> sh;
        }
    }
}

pub(super) const ANCHOR2: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8,
    2, 2, 8, 8, 2, 2, 15, 15, 6, 8, 2, 8, 15, 15, 2, 8, 2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2,
    2, 15, 15, 15, 15, 15, 2, 2, 15,
];
pub(super) const ANCHOR3A: [u8; 64] = [
    3, 3, 15, 15, 8, 3, 15, 15, 8, 8, 6, 6, 6, 5, 3, 3, 3, 3, 8, 15, 3, 3, 6, 10, 5, 8, 8, 6, 8, 5,
    15, 15, 8, 15, 3, 5, 6, 10, 8, 15, 15, 3, 15, 5, 15, 15, 15, 15, 3, 15, 5, 5, 5, 8, 5, 10, 5,
    10, 8, 13, 15, 12, 3, 3,
];
pub(super) const ANCHOR3B: [u8; 64] = [
    15, 8, 8, 3, 15, 15, 3, 8, 15, 15, 15, 15, 15, 15, 15, 8, 15, 8, 15, 3, 15, 8, 15, 8, 3, 15, 6,
    10, 15, 15, 10, 8, 15, 3, 15, 10, 10, 8, 9, 10, 6, 15, 8, 15, 3, 6, 6, 8, 15, 3, 15, 15, 15,
    15, 15, 15, 15, 15, 15, 15, 3, 15, 15, 8,
];

pub(super) const BC7_BITS: [[u8; 4]; 8] = [
    [4, 4, 4, 0],
    [6, 6, 6, 0],
    [5, 5, 5, 0],
    [7, 7, 7, 0],
    [5, 5, 5, 6],
    [7, 7, 7, 8],
    [7, 7, 7, 7],
    [5, 5, 5, 5],
];
pub(super) const BC7_INDEX: [[u8; 2]; 8] = [
    [3, 0],
    [3, 0],
    [2, 0],
    [2, 0],
    [3, 2],
    [2, 2],
    [4, 0],
    [2, 0],
];

pub(super) const fn pbits(mode: u16) -> bool {
    matches!(mode, 0 | 1 | 3 | 6 | 7)
}

pub(super) const fn rotation(ctrl: u16) -> usize {
    if matches!(ctrl & 7, 4 | 5) {
        ((ctrl >> 3) & 3) as usize
    } else {
        0
    }
}

pub(super) fn bc7_precision(ctrl: u16) -> [u8; 4] {
    let (mode, rot) = (ctrl & 7, rotation(ctrl));
    let mut p = BC7_BITS[usize::from(mode)];
    if rot != 0 {
        p.swap(3, rot - 1);
    } else if pbits(mode) {
        p[0] += 1;
    }
    p
}

#[inline(always)]
pub(super) fn zz_u16(v: u8) -> u16 {
    u16::from(v >> 1) ^ u16::from(v & 1).wrapping_neg()
}

thread_local! {
    static BC7_HISTORY: std::cell::RefCell<Box<[(Bc7Ep, Bc7Ix); HISTORY]>> =
        std::cell::RefCell::new(alloc_boxed_array());
}

#[inline(never)]
pub(super) fn decode_bc7(src: &[u8], dst: &mut [u8], t: &Tables) -> Result<(), Error> {
    BC7_HISTORY.with_borrow_mut(|history| {
        let history: &mut [(Bc7Ep, Bc7Ix); HISTORY] = history;
        decode_bc7_with(src, dst, t, history)
    })
}

#[inline(always)]
pub(super) fn decode_bc7_with(
    src: &[u8],
    dst: &mut [u8],
    t: &Tables,
    history: &mut [(Bc7Ep, Bc7Ix); HISTORY],
) -> Result<(), Error> {
    let mut lanes = [Lane::new(dst.len() / 16 * 2); 16];
    let mut src_pos = 0usize;
    let mut strip_buf = [[0u8; 32]; STRIP];
    let zero = (Bc7Ep::default(), Bc7Ix::default());
    let dict = &t.bc7;
    let ctrl7_meta = &t.ctrl7_meta;
    let mut block_base = 0usize;

    for out_strip in dst.chunks_mut(STRIP * 16) {
        let n = out_strip.len() / 16;
        let recs = &mut strip_buf[..n];
        lanes_strip::<16, 2, 32>(t, &BC7_WIDTHS, &mut lanes, src, &mut src_pos, recs)?;
        for (k, (s, block)) in recs.iter().zip(out_strip.chunks_exact_mut(16)).enumerate() {
            let i = block_base + k;
            let (ep_ref, ix_ref) = references_paired(s);
            let meta = &ctrl7_meta[usize::from(s[31] & 15) << 5 | usize::from(s[30] & 31)];
            if meta.ctrl == 0 {
                return Err(Error("unused BC7 control code"));
            }
            let subsets = usize::from(meta.subsets);
            let prec = meta.prec;
            let columns = usize::from(meta.columns);
            let r = &pick(i, ep_ref, history, dict, &zero).0;
            let mut ep = Bc7Ep {
                ctrl: meta.ctrl,
                rows: [[0; 8]; 3],
            };
            let common = subsets.min(usize::from((r.ctrl & 0xff) >> 6));

            match subsets {
                1 => {
                    for c in 0..columns {
                        let p = prec[c / 2];
                        if p == 0 {
                            continue;
                        }
                        let sh = 16 - u32::from(p);
                        let mask = 0xffffu16 << sh;
                        ep.rows[0][c] = (r.rows[0][c] & mask).wrapping_add(zz_u16(s[4 + c]) << sh);
                    }
                }
                2 => {
                    let r1 = usize::from(common >= 2);
                    for c in 0..columns {
                        let p = prec[c / 2];
                        if p == 0 {
                            continue;
                        }
                        let sh = 16 - u32::from(p);
                        let mask = 0xffffu16 << sh;
                        ep.rows[0][c] = (r.rows[0][c] & mask).wrapping_add(zz_u16(s[4 + c]) << sh);
                        ep.rows[1][c] =
                            (r.rows[r1][c] & mask).wrapping_add(zz_u16(s[12 + c]) << sh);
                    }
                }
                3 => {
                    let r1 = usize::from(common >= 2);
                    let r2 = if common >= 3 { 2 } else { 0 };
                    let s0 = [s[4], s[5], s[6], s[7], s[8], s[9], 0, 0];
                    let s1 = [s[12], s[13], s[14], s[15], s[16], s[17], 0, 0];
                    let s2 = [s[20], s[21], s[10], s[11], s[18], s[19], 0, 0];
                    for c in 0..columns {
                        let p = prec[c / 2];
                        if p == 0 {
                            continue;
                        }
                        let sh = 16 - u32::from(p);
                        let mask = 0xffffu16 << sh;
                        ep.rows[0][c] = (r.rows[0][c] & mask).wrapping_add(zz_u16(s0[c]) << sh);
                        ep.rows[1][c] = (r.rows[r1][c] & mask).wrapping_add(zz_u16(s1[c]) << sh);
                        ep.rows[2][c] = (r.rows[r2][c] & mask).wrapping_add(zz_u16(s2[c]) << sh);
                    }
                }
                _ => {}
            }

            let bits = meta.idx_bits;
            let rx = &pick(i, ix_ref, history, dict, &zero).1;
            let mut ix = Bc7Ix {
                bits,
                ix: [[0; 16]; 2],
            };
            if bits[0] != 0 {
                decode_index_set(
                    [s[22], s[23], s[24], s[25], s[26], s[27], s[28], s[29]],
                    bits[0],
                    &rx.ix[0],
                    rx.bits[0],
                    &mut ix.ix[0],
                );
            }
            if bits[1] != 0 {
                decode_index_set(
                    [s[12], s[13], s[14], s[15], s[16], s[17], s[20], s[21]],
                    bits[1],
                    &rx.ix[1],
                    rx.bits[1],
                    &mut ix.ix[1],
                );
            }
            let dst_slot = &mut history[i & (HISTORY - 1)];
            dst_slot.0.ctrl = ep.ctrl;
            match subsets {
                0 => dst_slot.0.rows[0] = [0; 8],
                1 => dst_slot.0.rows[0] = ep.rows[0],
                2 => {
                    dst_slot.0.rows[0] = ep.rows[0];
                    dst_slot.0.rows[1] = ep.rows[1];
                }
                _ => dst_slot.0.rows = ep.rows,
            }
            dst_slot.1.bits = ix.bits;
            if bits[0] != 0 {
                dst_slot.1.ix[0] = ix.ix[0];
            }
            if bits[1] != 0 {
                dst_slot.1.ix[1] = ix.ix[1];
            }
            bc7_pack(&ep, &ix, meta, block);
        }
        block_base += n;
    }
    Ok(())
}

#[inline(always)]
pub(super) fn bc7_pack_indices(w: &mut Bits, ix: &[i16; 16], bits: u32, anchor_mask: u16) {
    let mask_full = (1u64 << bits) - 1;
    let mask_short = mask_full >> 1;
    if w.at >= 64 && w.at + 15 * bits < 128 {
        let mut hi = w.hi;
        let mut shift = w.at - 64;
        for p in 0..16usize {
            let short = (anchor_mask >> p) & 1;
            let n = bits - u32::from(short);
            let mask = if short != 0 { mask_short } else { mask_full };
            hi |= (u64::from(ix[p] as u16) & mask) << shift;
            shift += n;
        }
        w.hi = hi;
        w.at = shift + 64;
    } else {
        for p in 0..16usize {
            let short = (anchor_mask >> p) & 1;
            let n = bits - u32::from(short);
            let mask = if short != 0 { mask_short } else { mask_full };
            w.put_unmasked(u64::from(ix[p] as u16) & mask, n);
        }
    }
}

#[inline(always)]
pub(super) fn bc7_pack(ep: &Bc7Ep, ix: &Bc7Ix, meta: &Ctrl7Meta, out: &mut [u8]) {
    let subsets = usize::from(meta.subsets);
    let mut w = Bits {
        lo: u64::from(meta.header_bits),
        hi: 0,
        at: u32::from(meta.header_len),
    };
    for &ch_u8 in &meta.order {
        let ch = usize::from(ch_u8);
        let p = u32::from(meta.prec[ch]);
        if p == 0 {
            continue;
        }
        let drop = u32::from(ch == 0 && meta.has_pbits);
        let shift = 16 - p + drop;
        let n = p - drop;
        let col = 2 * ch;
        for row in 0..subsets {
            w.put_unmasked(u64::from(ep.rows[row][col] >> shift), n);
            w.put_unmasked(u64::from(ep.rows[row][col + 1] >> shift), n);
        }
    }
    if meta.mode == 1 {
        let sh0 = 16 - u32::from(meta.prec[0]);
        for row in 0..subsets {
            w.put_unmasked(u64::from((ep.rows[row][0] >> sh0) & 1), 1);
        }
    } else if meta.has_pbits {
        let sh0 = 16 - u32::from(meta.prec[0]);
        for row in 0..subsets {
            w.put_unmasked(u64::from((ep.rows[row][0] >> sh0) & 1), 1);
            w.put_unmasked(u64::from((ep.rows[row][1] >> sh0) & 1), 1);
        }
    }
    let anchor_mask = meta.anchor_mask;
    match meta.mode {
        4 => {
            bc7_pack_indices(&mut w, &ix.ix[1], u32::from(ix.bits[1]), anchor_mask);
            bc7_pack_indices(&mut w, &ix.ix[0], u32::from(ix.bits[0]), anchor_mask);
        }
        5 => {
            bc7_pack_indices(&mut w, &ix.ix[0], u32::from(ix.bits[0]), anchor_mask);
            bc7_pack_indices(&mut w, &ix.ix[1], u32::from(ix.bits[1]), anchor_mask);
        }
        _ => {
            bc7_pack_indices(&mut w, &ix.ix[0], u32::from(ix.bits[0]), anchor_mask);
        }
    }
    w.write_to(out);
}
