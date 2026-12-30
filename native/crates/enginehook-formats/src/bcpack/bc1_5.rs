use super::*;

#[inline(never)]
pub(super) fn decode_bc1(src: &[u8], dst: &mut [u8], t: &Tables) -> Result<(), Error> {
    let mut lanes = [Lane::new(dst.len() / 8); 12];
    let mut src_pos = 0usize;
    let mut strip_buf = [[0u8; 12]; STRIP];
    let mut history = [Bc1Entry::default(); HISTORY];
    let zero = Bc1Entry::default();
    let dict = &t.bc1;
    let rank1 = &t.rank1_quad;
    let mut block_base = 0usize;

    for out_strip in dst.chunks_mut(STRIP * 8) {
        let n = out_strip.len() / 8;
        let recs = &mut strip_buf[..n];
        lanes_strip::<12, 1, 12>(t, &BC1_WIDTHS, &mut lanes, src, &mut src_pos, recs)?;
        for (k, (s, out)) in recs.iter().zip(out_strip.chunks_exact_mut(8)).enumerate() {
            let i = block_base + k;
            let (ep_ref, ix_ref) = references_unpaired(s);
            let er = &pick(i, ep_ref, &history, dict, &zero).ep;
            let ir = pick(i, ix_ref, &history, dict, &zero).ix;
            let ep = [
                er[0].wrapping_add(zz_u8(s[2])) & 0x1f,
                er[1].wrapping_add(zz_u8(s[3])) & 0x3f,
                er[2].wrapping_add(zz_u8(s[4])) & 0x1f,
                er[3].wrapping_add(zz_u8(s[5])) & 0x1f,
                er[4].wrapping_add(zz_u8(s[6])) & 0x3f,
                er[5].wrapping_add(zz_u8(s[7])) & 0x1f,
            ];
            let ix = swar_add2(ir, quads_packed(rank1, s[8], s[9], s[10], s[11]));
            history[i & (HISTORY - 1)] = Bc1Entry { ep, ix };
            write_bc1_color(&ep, ix, out);
        }
        block_base += n;
    }
    Ok(())
}

#[inline(never)]
pub(super) fn decode_bc2(src: &[u8], dst: &mut [u8], t: &Tables) -> Result<(), Error> {
    let mut lanes = [Lane::new(dst.len() / 16 * 2); 15];
    let mut src_pos = 0;
    let mut strip_buf = [[0u8; 30]; STRIP];
    let zero = ([0u8; 16], [0u8; 6], [0u8; 16]);
    let mut history = [zero; HISTORY];
    let mut block_base = 0;
    for out_strip in dst.chunks_mut(STRIP * 16) {
        let n = out_strip.len() / 16;
        let recs = &mut strip_buf[..n];
        lanes_strip::<15, 2, 30>(t, &BC2_WIDTHS, &mut lanes, src, &mut src_pos, recs)?;
        for (k, (s, out)) in recs.iter().zip(out_strip.chunks_exact_mut(16)).enumerate() {
            let i = block_base + k;
            let (er, xr) = references_paired(s);
            let ep = *pick(i, er, &history, &bc2_tables::DICTIONARY, &zero);
            let ix = *pick(i, xr, &history, &bc2_tables::DICTIONARY, &zero);
            let mut state = zero;
            let mut alpha = 0u64;
            for p in 0..16 {
                state.0[p] = ep.0[p].wrapping_add(zz_u8(s[4 + p])) & 15;
                alpha |= u64::from(state.0[p] ^ 8) << (4 * p);
            }
            for c in 0..3 {
                let bits = if c == 1 { 6 } else { 5 };
                for e in 0..2 {
                    let p = 3 * e + c;
                    state.1[p] = ep.1[p].wrapping_add(zz_u8(s[20 + 2 * c + e])) & ((1 << bits) - 1);
                }
            }
            for q in 0..4 {
                let base = (q >> 1) * 8 + (q & 1) * 2;
                for (k, offset) in [0, 1, 4, 5].into_iter().enumerate() {
                    let p = base + offset;
                    state.2[p] = ix.2[p].wrapping_add(bc2_tables::RANK[usize::from(s[26 + q])][k]) & 3;
                }
            }
            out[..8].copy_from_slice(&alpha.to_le_bytes());
            write_bc1_color(&state.1, pack_ix2(&state.2), &mut out[8..]);
            history[i & (HISTORY - 1)] = state;
        }
        block_base += n;
    }
    Ok(())
}

#[inline(never)]
pub(super) fn decode_bc3(src: &[u8], dst: &mut [u8], t: &Tables) -> Result<(), Error> {
    let mut lanes = [Lane::new(dst.len() / 16 * 2); 12];
    let mut src_pos = 0usize;
    let mut strip_buf = [[0u8; 24]; STRIP];
    let mut history = [Bc3Entry::default(); HISTORY];
    let zero = Bc3Entry::default();
    let dict = &t.bc3;
    let rank3a = &t.rank3a_pair;
    let rank3c = &t.rank3c_quad;
    let mut block_base = 0usize;

    for out_strip in dst.chunks_mut(STRIP * 16) {
        let n = out_strip.len() / 16;
        let recs = &mut strip_buf[..n];
        lanes_strip::<12, 2, 24>(t, &BC3_WIDTHS, &mut lanes, src, &mut src_pos, recs)?;
        for (k, (s, out)) in recs.iter().zip(out_strip.chunks_exact_mut(16)).enumerate() {
            let i = block_base + k;
            let (ep_ref, ix_ref) = references_paired(s);
            let er = &pick(i, ep_ref, &history, dict, &zero).ep;
            let ir = pick(i, ix_ref, &history, dict, &zero);
            let ep = [
                er[0].wrapping_add(zz_u8(s[14])) & 0x1f,
                er[1].wrapping_add(zz_u8(s[16])) & 0x3f,
                er[2].wrapping_add(zz_u8(s[18])) & 0x1f,
                er[3].wrapping_add(zz_u8(s[15])) & 0x1f,
                er[4].wrapping_add(zz_u8(s[17])) & 0x3f,
                er[5].wrapping_add(zz_u8(s[19])) & 0x1f,
                er[6].wrapping_add(zz_u8(s[4])),
                er[7].wrapping_add(zz_u8(s[5])),
            ];
            let ix_a = swar_add3(ir.ix_a, pairs_packed(rank3a, &s[6..14]));
            let ix_c = swar_add2(ir.ix_c, quads_packed(rank3c, s[20], s[21], s[22], s[23]));
            history[i & (HISTORY - 1)] = Bc3Entry { ep, ix_a, ix_c };
            write_bc4_alpha(ep[6], ep[7], ix_a, &mut out[..8]);
            let ep_c = [ep[0], ep[1], ep[2], ep[3], ep[4], ep[5]];
            write_bc1_color(&ep_c, ix_c, &mut out[8..16]);
        }
        block_base += n;
    }
    Ok(())
}

#[inline(never)]
pub(super) fn decode_bc4(src: &[u8], dst: &mut [u8], t: &Tables) -> Result<(), Error> {
    let mut lanes = [Lane::new(dst.len() / 8); 12];
    let mut src_pos = 0usize;
    let mut strip_buf = [[0u8; 12]; STRIP];
    let mut history = [Bc4Entry::default(); HISTORY];
    let zero = Bc4Entry::default();
    let dict = &t.bc4;
    let rank4 = &t.rank4_pair;
    let mut block_base = 0usize;

    for out_strip in dst.chunks_mut(STRIP * 8) {
        let n = out_strip.len() / 8;
        let recs = &mut strip_buf[..n];
        lanes_strip::<12, 1, 12>(t, &BC4_WIDTHS, &mut lanes, src, &mut src_pos, recs)?;
        for (k, (s, out)) in recs.iter().zip(out_strip.chunks_exact_mut(8)).enumerate() {
            let i = block_base + k;
            let (ep_ref, ix_ref) = references_unpaired(s);
            let er = &pick(i, ep_ref, &history, dict, &zero).ep;
            let ir = pick(i, ix_ref, &history, dict, &zero).ix;
            let ep = [
                er[0].wrapping_add(zz_u8(s[2])),
                er[1].wrapping_add(zz_u8(s[3])),
            ];
            let ix = swar_add3(ir, pairs_packed(rank4, &s[4..12]));
            history[i & (HISTORY - 1)] = Bc4Entry { ep, ix };
            write_bc4_alpha(ep[0], ep[1], ix, out);
        }
        block_base += n;
    }
    Ok(())
}

#[inline(never)]
pub(super) fn decode_bc5(src: &[u8], dst: &mut [u8], t: &Tables) -> Result<(), Error> {
    let mut lanes = [Lane::new(dst.len() / 16 * 2); 12];
    let mut src_pos = 0usize;
    let mut strip_buf = [[0u8; 24]; STRIP];
    let mut history = [Bc5Entry::default(); HISTORY];
    let zero = Bc5Entry::default();
    let dict = &t.bc5;
    let rank5 = &t.rank5_pair;
    let mut block_base = 0usize;

    for out_strip in dst.chunks_mut(STRIP * 16) {
        let n = out_strip.len() / 16;
        let recs = &mut strip_buf[..n];
        lanes_strip::<12, 2, 24>(t, &BC5_WIDTHS, &mut lanes, src, &mut src_pos, recs)?;
        for (k, (s, out)) in recs.iter().zip(out_strip.chunks_exact_mut(16)).enumerate() {
            let i = block_base + k;
            let (ep_ref, ix_ref) = references_paired(s);
            let er = &pick(i, ep_ref, &history, dict, &zero).ep;
            let ir = pick(i, ix_ref, &history, dict, &zero);
            let ep = [
                er[0].wrapping_add(zz_u8(s[4])),
                er[1].wrapping_add(zz_u8(s[5])),
                er[2].wrapping_add(zz_u8(s[6])),
                er[3].wrapping_add(zz_u8(s[7])),
            ];
            let ix0 = swar_add3(ir.ix0, pairs_packed(rank5, &s[8..16]));
            let ix1 = swar_add3(ir.ix1, pairs_packed(rank5, &s[16..24]));
            history[i & (HISTORY - 1)] = Bc5Entry { ep, ix0, ix1 };
            write_bc4_alpha(ep[0], ep[1], ix0, &mut out[..8]);
            write_bc4_alpha(ep[2], ep[3], ix1, &mut out[8..16]);
        }
        block_base += n;
    }
    Ok(())
}
