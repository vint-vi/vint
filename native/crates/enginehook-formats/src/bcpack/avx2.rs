// VINT, 2026-12-30. AVX2 BCPack lane scheduler.
//! The lane schedule in AVX2: every lane advances together, one round per
//! loop pass.
//!
//! A round grants up to eight input bytes, publishes waiting symbols, refills
//! low states and decodes one symbol per lane. Lanes stall independently, so
//! the branches of the scalar round are close to random; here they are masks.
//! At nearly every moment some lane is between fragments or draining its last
//! ones. A draining lane still decodes in the vectors, and only the lanes that
//! change phase this round go through [`Lane::step_slow`], so the others
//! never wait for them.
//!
//! The bucket search compares the slot with all bucket bounds of the lane's
//! model, which sit in columns filled when the lane reads a header. It needs
//! no gathers.
//!
//! The scalar scheduler takes over for the last symbols, where it checks the
//! output budget and the terminal states.

use super::{Error, LOW, Lane, ModelTable, NONE, ROUND_BYTES, Tables};
use std::arch::x86_64::*;
use std::sync::OnceLock;

/// Lanes in the vectors. Formats with 12 leave the last four idle.
const WIDE: usize = 16;
/// Bounds between a model's buckets.
const BOUNDS: usize = super::BUCKETS - 1;

pub(super) fn enabled() -> bool {
    #[cfg(test)]
    if tests::SCALAR.get() {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::is_x86_feature_detected!("avx2")
            && std::is_x86_feature_detected!("popcnt")
            && std::env::var_os("ENGINEHOOK_BCPACK_SCALAR").is_none_or(|v| v != "1")
    })
}

/// For a mask of eight lanes, each lane's rank among the set ones, or `0x80`.
const RANKS: [u64; 256] = {
    let mut t = [0u64; 256];
    let mut m = 0;
    while m < 256 {
        let mut rank = 0;
        let mut j = 0;
        while j < 8 {
            let v = if m >> j & 1 != 0 {
                rank += 1;
                rank - 1
            } else {
                0x80
            };
            t[m] |= v << (8 * j);
            j += 1;
        }
        m += 1;
    }
    t
};

/// Column of lane `j`: the order in which `packus_epi32` leaves two vectors
/// of eight, which `unpack{lo,hi}_epi16` undoes.
const fn column(j: usize) -> usize {
    [0, 1, 2, 3, 8, 9, 10, 11, 4, 5, 6, 7, 12, 13, 14, 15][j]
}

#[repr(C, align(32))]
struct Columns([[u16; WIDE]; BOUNDS]);

/// The lanes' models by bucket. Bounds are biased for signed comparison.
struct Models {
    last: Columns,
    start: Columns,
    freq: Columns,
    freq0: [u16; WIDE],
}

impl Models {
    fn set(&mut self, j: usize, model: &ModelTable) {
        let c = column(j);
        self.freq0[c] = model.buckets[0].eff_freq;
        for b in 0..BOUNDS {
            self.last.0[b][c] = model.buckets[b].last_slot ^ 0x8000;
            self.start.0[b][c] = model.buckets[b + 1].eff_start;
            self.freq.0[b][c] = model.buckets[b + 1].eff_freq;
        }
    }
}

/// For each lane, the byte mask that selects it alone.
const ONLY: [[u8; WIDE]; WIDE] = {
    let mut t = [[0; WIDE]; WIDE];
    let mut j = 0;
    while j < WIDE {
        t[j][j] = 0xff;
        j += 1;
    }
    t
};

const fn mask(on: bool) -> u8 {
    if on { 0xff } else { 0 }
}

/// Runs rounds until `records` is full (`true`), or until the last symbols of
/// the stream, which are the scalar scheduler's (`false`). `pos`, `slots` and
/// `idle` are its variables.
///
/// # Safety
///
/// The processor must have AVX2 and POPCNT ([`enabled`]).
#[target_feature(enable = "avx2,popcnt")]
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn strip<const LANES: usize, const PER: usize, const STRIDE: usize>(
    t: &Tables,
    widths: &[u8; LANES],
    lanes: &mut [Lane; LANES],
    src: &[u8],
    src_pos: &mut usize,
    records: &mut [[u8; STRIDE]],
    pos: &mut usize,
    slots: &mut u32,
    idle: &mut u32,
) -> Result<bool, Error> {
    const { assert!(LANES <= WIDE && LANES >= 8 && STRIDE == LANES * PER) };
    let symbols = records.len() * PER;
    // Symbols each lane has yet to publish. The slots are empty on entry.
    let budget = lanes[0].remaining + usize::from(lanes[0].out >= 0);
    // A lane is at most two symbols ahead of `pos`, so below this bound none
    // runs out of symbols.
    let end = symbols.min(budget.saturating_sub(2));
    if end == 0 {
        return Ok(false);
    }

    let mut models = Models {
        last: Columns([[0; WIDE]; BOUNDS]),
        start: Columns([[0; WIDE]; BOUNDS]),
        freq: Columns([[0; WIDE]; BOUNDS]),
        freq0: [0; WIDE],
    };
    // Lanes reading headers, reading payload, and draining after one.
    let mut header = [0u8; WIDE];
    let mut payload = [0u8; WIDE];
    let mut drain = [0u8; WIDE];
    let mut x = [0u32; WIDE];
    let mut left = [0u32; WIDE];
    let mut latch = [0u8; WIDE];
    let mut out = [0u8; WIDE];
    let mut empty = [0u8; WIDE];
    let mut full = [0u8; WIDE];
    let mut exists = [0u8; WIDE];
    for (j, lane) in lanes.iter().enumerate() {
        models.set(j, &t.models[usize::from(lane.model)]);
        header[j] = mask(lane.phase < 3);
        payload[j] = mask(lane.phase == 3);
        drain[j] = mask(lane.phase == 4);
        x[j] = lane.x;
        left[j] = lane.left;
        latch[j] = lane.latch as u8;
        out[j] = lane.out as u8;
        empty[j] = mask(lane.latch < 0);
        full[j] = mask(lane.out >= 0);
        exists[j] = 0xff;
    }
    // SAFETY (all loads and stores in this function): each names a whole
    // array of the vector's size, or a slice checked for it just before.
    let load = |a: &[u8; WIDE]| unsafe { _mm_loadu_si128(a.as_ptr().cast()) };
    let store = |a: &mut [u8; WIDE], v| unsafe { _mm_storeu_si128(a.as_mut_ptr().cast(), v) };
    let load2 = |a: &[u32; WIDE]| unsafe {
        (
            _mm256_loadu_si256(a.as_ptr().cast()),
            _mm256_loadu_si256(a.as_ptr().add(8).cast()),
        )
    };
    let store2 = |a: &mut [u32; WIDE], v: (__m256i, __m256i)| unsafe {
        _mm256_storeu_si256(a.as_mut_ptr().cast(), v.0);
        _mm256_storeu_si256(a.as_mut_ptr().add(8).cast(), v.1);
    };
    let row16 = |a: &[u16; WIDE]| unsafe { _mm256_loadu_si256(a.as_ptr().cast()) };

    let all = (1u32 << LANES) - 1;
    let vexists = load(&exists);
    let mut vheader = load(&header);
    let mut vpayload = load(&payload);
    let mut vdrain = load(&drain);
    let mut vx = load2(&x);
    let mut vleft = load2(&left);
    let mut vlatch = load(&latch);
    let mut vout = load(&out);
    let mut vempty = load(&empty);
    let mut vfull = load(&full);
    let mut vslots = _mm_setzero_si128();
    let mut row = _mm_setzero_si128();
    let mut previous = _mm_setzero_si128();
    let mut at = 0usize;
    let mut from = *src_pos;
    let mut quiet = *idle;

    let zero = _mm256_setzero_si256();
    let bases = _mm256_broadcastsi128_si256(_mm_setr_epi8(
        0, 1, 2, 4, 8, 16, 32, 64, -128, 0, 0, 0, 0, 0, 0, 0,
    ));

    while at < end {
        // Grant input in lane order. A lane whose symbol has no free slot
        // stalls, and so does one that finds the round's bytes gone.
        let blocked = _mm_and_si128(vfull, vslots);
        let input = _mm_or_si128(vheader, vpayload);
        let need = _mm_andnot_si128(blocked, _mm_and_si128(vempty, input));
        let needs = _mm_movemask_epi8(need) as u32;
        let rest = src.len() - from;
        let bytes = if rest >= ROUND_BYTES {
            // SAFETY: eight bytes are there.
            unsafe { _mm_loadl_epi64(src.as_ptr().add(from).cast()) }
        } else {
            let mut tail = [0u8; ROUND_BYTES];
            tail[..rest].copy_from_slice(&src[from..]);
            _mm_cvtsi64_si128(i64::from_le_bytes(tail))
        };
        let grant = rest.min(ROUND_BYTES) as u32;
        let first = (needs & 0xff).count_ones();
        let ranks = _mm_add_epi8(
            _mm_set_epi64x(
                RANKS[(needs >> 8) as usize & 0xff] as i64,
                RANKS[(needs & 0xff) as usize] as i64,
            ),
            _mm_set_epi64x(i64::from(first) * 0x0101_0101_0101_0101, 0),
        );
        // Lanes that need nothing have a negative rank.
        let granted = _mm_and_si128(need, _mm_cmpgt_epi8(_mm_set1_epi8(grant as i8), ranks));
        vlatch = _mm_blendv_epi8(vlatch, _mm_shuffle_epi8(bytes, ranks), granted);
        vempty = _mm_andnot_si128(granted, vempty);
        let taken = needs.count_ones().min(grant);
        from += taken as usize;
        let stalled = _mm_or_si128(blocked, _mm_andnot_si128(granted, need));
        let run = _mm_andnot_si128(stalled, vexists);

        // Publish.
        let publish = _mm_and_si128(run, vfull);
        row = _mm_blendv_epi8(row, vout, publish);
        vslots = _mm_or_si128(vslots, publish);
        vfull = _mm_andnot_si128(publish, vfull);
        let mut progress = taken != 0 || _mm_movemask_epi8(publish) != 0;

        // Refill the low states of payload lanes, one byte each.
        // Scalar code takes the last byte of a payload.
        let two = _mm256_set1_epi32(2);
        let last = _mm_and_si128(
            vpayload,
            narrow(
                _mm256_cmpgt_epi32(two, vleft.0),
                _mm256_cmpgt_epi32(two, vleft.1),
            ),
        );
        let special = _mm_or_si128(vheader, last);
        let common = _mm_andnot_si128(special, run);
        let ready = _mm_andnot_si128(_mm_or_si128(vempty, vdrain), common);
        let refill = |x: __m256i, ready: __m128i, latch: __m128i| {
            let low = _mm256_cmpeq_epi32(_mm256_srli_epi32::<24>(x), zero);
            let on = _mm256_and_si256(low, _mm256_cvtepi8_epi32(ready));
            let next = _mm256_or_si256(_mm256_slli_epi32::<8>(x), _mm256_cvtepu8_epi32(latch));
            (_mm256_blendv_epi8(x, next, on), on)
        };
        let (xa, ra) = refill(vx.0, ready, vlatch);
        let (xb, rb) = refill(
            vx.1,
            _mm_srli_si128::<8>(ready),
            _mm_srli_si128::<8>(vlatch),
        );
        vleft = (_mm256_add_epi32(vleft.0, ra), _mm256_add_epi32(vleft.1, rb));

        // States above LOW decode.
        let above = |x| {
            let floor = _mm256_set1_epi32(LOW as i32 + 1);
            _mm256_cmpeq_epi32(_mm256_max_epu32(x, floor), x)
        };
        let ga = above(xa);
        let gb = above(xb);
        vempty = _mm_or_si128(vempty, narrow(ra, rb));
        let high = narrow(ga, gb);
        let active = _mm_and_si128(common, high);

        // The bucket of each slot, in column order.
        let halves = _mm256_set1_epi32(0xffff);
        let slot = _mm256_packus_epi32(_mm256_and_si256(xa, halves), _mm256_and_si256(xb, halves));
        let biased = _mm256_xor_si256(slot, _mm256_set1_epi16(i16::MIN));
        let mut start = _mm256_set1_epi16(1);
        let mut freq = row16(&models.freq0);
        let mut bucket = zero;
        for b in 0..BOUNDS {
            let past = _mm256_cmpgt_epi16(biased, row16(&models.last.0[b]));
            start = _mm256_blendv_epi8(start, row16(&models.start.0[b]), past);
            freq = _mm256_blendv_epi8(freq, row16(&models.freq.0[b]), past);
            bucket = _mm256_sub_epi16(bucket, past);
        }
        // Idle lanes have no model. Their results are masked away but the
        // vector divide still runs there. Live frequencies are positive.
        freq = _mm256_max_epu16(freq, _mm256_set1_epi16(1));
        // Slot 0 is unused in every model.
        let unused = narrow_columns(_mm256_cmpeq_epi16(slot, zero));
        if _mm_testz_si128(unused, active) == 0 {
            return Err(Error("unused rANS slot"));
        }

        // The quotient is below 128 and the operands below 2^16, so single
        // precision divides exactly enough to truncate.
        let offset = _mm256_sub_epi16(slot, start);
        let decode = |x: __m256i, offset: __m256i, freq: __m256i| {
            let q = _mm256_cvttps_epi32(_mm256_div_ps(
                _mm256_cvtepi32_ps(offset),
                _mm256_cvtepi32_ps(freq),
            ));
            let next = _mm256_add_epi32(
                _mm256_mullo_epi32(_mm256_sub_epi32(_mm256_srli_epi32::<16>(x), q), freq),
                offset,
            );
            (q, next)
        };
        let (qa, na) = decode(
            xa,
            _mm256_unpacklo_epi16(offset, zero),
            _mm256_unpacklo_epi16(freq, zero),
        );
        let (qb, nb) = decode(
            xb,
            _mm256_unpackhi_epi16(offset, zero),
            _mm256_unpackhi_epi16(freq, zero),
        );
        // Bucket numbers have a zero high byte, which picks base 0.
        let base = _mm256_shuffle_epi8(bases, bucket);
        let symbol = _mm256_add_epi8(_mm256_packus_epi32(qa, qb), base);
        vout = _mm_blendv_epi8(vout, narrow_columns(symbol), active);
        vfull = _mm_or_si128(vfull, active);
        vx = (
            _mm256_blendv_epi8(xa, na, _mm256_cvtepi8_epi32(active)),
            _mm256_blendv_epi8(xb, nb, _mm256_cvtepi8_epi32(_mm_srli_si128::<8>(active))),
        );

        // Lanes between fragments.
        let slow = _mm_and_si128(run, _mm_or_si128(special, _mm_andnot_si128(high, vdrain)));
        let mut slow = _mm_movemask_epi8(slow) as u32;
        if slow != 0 {
            store2(&mut x, vx);
            store2(&mut left, vleft);
            store(&mut latch, vlatch);
            store(&mut empty, vempty);
            while slow != 0 {
                let j = slow.trailing_zeros() as usize;
                slow &= slow - 1;
                let lane = &mut lanes[j];
                let phase = lane.phase;
                lane.x = x[j];
                lane.left = left[j];
                lane.latch = if empty[j] != 0 { NONE } else { latch[j].into() };
                // It ran, so its symbol was published.
                lane.out = NONE;
                // Not zero: see `end`. The count is restored on return.
                lane.remaining = 2;
                lane.step_slow(widths[j], t)?;
                if phase == 0 && lane.phase == 1 {
                    models.set(j, &t.models[usize::from(lane.model)]);
                }

                // Blend this lane back: wide loads of the arrays would wait
                // for its narrow stores.
                let only = load(&ONLY[j]);
                let put = |v, on| {
                    if on {
                        _mm_or_si128(v, only)
                    } else {
                        _mm_andnot_si128(only, v)
                    }
                };
                vempty = put(vempty, lane.latch < 0);
                vfull = put(vfull, lane.out >= 0);
                vout = _mm_blendv_epi8(vout, _mm_set1_epi8(lane.out as i8), only);
                if phase >= 1 {
                    let wide = (
                        _mm256_cvtepi8_epi32(only),
                        _mm256_cvtepi8_epi32(_mm_srli_si128::<8>(only)),
                    );
                    let put = |v: (__m256i, __m256i), value: u32| {
                        let value = _mm256_set1_epi32(value as i32);
                        (
                            _mm256_blendv_epi8(v.0, value, wide.0),
                            _mm256_blendv_epi8(v.1, value, wide.1),
                        )
                    };
                    vx = put(vx, lane.x);
                    vleft = put(vleft, lane.left);
                }
                if lane.phase != phase {
                    progress = true;
                    vheader = put(vheader, lane.phase < 3);
                    vpayload = put(vpayload, lane.phase == 3);
                    vdrain = put(vdrain, lane.phase == 4);
                }
            }
        }

        if _mm_movemask_epi8(vslots) as u32 == all {
            vslots = _mm_setzero_si128();
            if PER == 1 {
                let mut line = [0u8; WIDE];
                store(&mut line, row);
                records[at].copy_from_slice(&line[..STRIDE]);
            } else if at % 2 == 1 {
                let mut line = [[0u8; WIDE]; 2];
                store(&mut line[0], _mm_unpacklo_epi8(previous, row));
                store(&mut line[1], _mm_unpackhi_epi8(previous, row));
                records[at / 2].copy_from_slice(&line.as_flattened()[..STRIDE]);
            }
            previous = row;
            at += 1;
        }
        quiet = if progress { 0 } else { quiet + 1 };
        if quiet > 64 {
            return Err(Error("the stream ends early or is corrupt"));
        }
    }

    // Hand the state back.
    store2(&mut x, vx);
    store2(&mut left, vleft);
    store(&mut latch, vlatch);
    store(&mut out, vout);
    store(&mut empty, vempty);
    store(&mut full, vfull);
    let filled = _mm_movemask_epi8(vslots) as u32;
    for (j, lane) in lanes.iter_mut().enumerate() {
        lane.x = x[j];
        lane.left = left[j];
        lane.latch = if empty[j] != 0 { NONE } else { latch[j].into() };
        lane.out = if full[j] != 0 { out[j].into() } else { NONE };
        let published = at + (filled >> j & 1) as usize;
        lane.remaining = budget - published - usize::from(full[j] != 0);
    }
    if at < symbols {
        let mut lines = [[0u8; WIDE]; 2];
        store(&mut lines[0], previous);
        store(&mut lines[1], row);
        for j in 0..LANES {
            if PER == 2 && at % 2 == 1 {
                records[at / 2][2 * j] = lines[0][j];
            }
            if filled >> j & 1 != 0 {
                records[at / PER][j * PER + at % PER] = lines[1][j];
            }
        }
    }
    *src_pos = from;
    *pos = at;
    *slots = filled;
    *idle = quiet;
    Ok(at == symbols)
}

/// Sixteen words in column order to bytes in lane order.
#[target_feature(enable = "avx2")]
fn narrow_columns(v: __m256i) -> __m128i {
    // Words of either 0..=255 or all ones: keep the low bytes.
    let v = _mm256_permute4x64_epi64::<0xd8>(_mm256_and_si256(v, _mm256_set1_epi16(0xff)));
    _mm_packus_epi16(_mm256_castsi256_si128(v), _mm256_extracti128_si256::<1>(v))
}

/// Two vectors of 32-bit masks to one of bytes, in lane order.
#[target_feature(enable = "avx2")]
fn narrow(a: __m256i, b: __m256i) -> __m128i {
    let v = _mm256_permute4x64_epi64::<0xd8>(_mm256_packs_epi32(a, b));
    _mm_packs_epi16(_mm256_castsi256_si128(v), _mm256_extracti128_si256::<1>(v))
}

#[cfg(test)]
mod tests {
    use super::super::{Tables, decode};
    use std::cell::Cell;

    thread_local! {
        /// Decode with the scalar scheduler on this thread.
        pub(super) static SCALAR: Cell<bool> = const { Cell::new(false) };
    }

    /// Any byte is a valid header or payload byte, so noise runs through many
    /// fragments, drains and stalls before a terminal or flush check stops it.
    #[test]
    fn rounds_match_the_scalar_scheduler_on_noise() {
        if !super::enabled() {
            return;
        }
        let tables = Tables::builtin().unwrap();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        let mut strips = 0;
        for round in 0..3000 {
            let bc = [1, 3, 4, 5, 6, 7][round % 6];
            let block = if matches!(bc, 1 | 4) { 8 } else { 16 };
            let len = block * (1 + next() % 1500);
            // Clear bits leave some streams mostly small bytes.
            let keep = [0xff, 0x2f, 0x0f][next() % 3];
            let mut src = vec![0u8; next() % (len * 2)];
            for b in &mut src {
                *b = next() as u8 & keep;
            }
            let run = |scalar| {
                SCALAR.set(scalar);
                let mut dst = vec![0xa5; len];
                let result = decode(bc, &src, &mut dst, &tables);
                SCALAR.set(false);
                (result.is_ok(), dst)
            };
            let (vector, scalar) = (run(false), run(true));
            assert_eq!(vector.0, scalar.0, "round {round}, BC{bc}");
            assert!(vector.1 == scalar.1, "round {round}, BC{bc}");
            strips += usize::from(scalar.1[0] != 0xa5 || scalar.1[1] != 0xa5);
        }
        assert!(strips > 100, "only {strips} streams got past a strip");
    }
}
