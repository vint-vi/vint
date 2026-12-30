//! The two rasterisers one sample at a time, in plain `f32`: the reference
//! the wide form is compared with on any processor. Each line is one
//! operation of the title's rasteriser, with the same operands in the same
//! roles; `fused(a, b, c)` is one fused multiply-add, `a * b + c`.

use super::{ROW, Record, TILE};

/// One fused multiply-add.
#[inline(always)]
fn fused(a: f32, b: f32, c: f32) -> f32 {
    a.mul_add(b, c)
}

/// The processor's packed `max`: the second operand unless the first is
/// greater (so the second for a NaN on either side and for equal zeros).
#[inline(always)]
pub(super) fn max(first: f32, second: f32) -> f32 {
    if first > second { first } else { second }
}

/// The processor's packed `min`, with the same rule.
#[inline(always)]
fn min(first: f32, second: f32) -> f32 {
    if first < second { first } else { second }
}

/// The processor's truncating conversion: its "no value" word for a NaN or a
/// number outside a 32-bit integer.
#[inline(always)]
fn truncated(x: f32) -> i32 {
    if x >= -2_147_483_648.0 && x < 2_147_483_648.0 { x as i32 } else { i32::MIN }
}

/// `max(old, value)` where the three tests hold, `max(old, +0.0)` elsewhere.
#[inline(always)]
fn put(sample: &mut f32, inside: bool, value: f32) {
    *sample = max(*sample, if inside { value } else { 0.0 });
}

/// Where the small rasteriser's 4 x 4 block of a triangle starts in the
/// tile, in pixels, and the clamped corner it was taken from. The origin is
/// one of the driver's twelve fixed numbers, so the clamp keeps any bounds,
/// a NaN too, inside the tile.
#[inline(always)]
pub(super) fn corner(d: [f32; 4], origin: [f32; 2]) -> (usize, usize, f32, f32) {
    let [ox, oy] = origin;
    let fx = min(max(d[0], ox), ox + 28.0);
    let fy = min(max(d[2], oy), oy + 20.0);
    let (x, y) = (truncated(fx - ox), truncated(fy - oy));
    debug_assert!((0..=28).contains(&x) && (0..=20).contains(&y), "an origin that is no tile's: {origin:?}");
    (x as usize, y as usize, fx, fy)
}

/// The title's small rasteriser: each listed triangle into the 4 x 4 pixel
/// block at its clamped corner.
pub fn small(list: &[u16], records: &[Record], tile: &mut [f32; TILE], origin: [f32; 2]) {
    const S1: [f32; 4] = [0.0, 0.0, 0.5, 0.5];
    const S2: [f32; 4] = [0.0, 0.5, 0.0, 0.5];
    for &index in list {
        let Record { a, b, c, d } = records[usize::from(index)];
        let (x, y, fx, fy) = corner(d, origin);
        // Per term (three edges, depth) and sample: the sample's own offset.
        let e: [[f32; 4]; 4] = std::array::from_fn(|k| std::array::from_fn(|q| fused(-S2[q], c[k], S1[q] * b[k])));
        let base: [f32; 4] = std::array::from_fn(|k| fused(-c[k], fx, fused(b[k], fy, a[k])));
        // Row thresholds: -e, then (-B) - e, then one more -B a row.
        let mut row: [[f32; 4]; 4] = std::array::from_fn(|k| std::array::from_fn(|q| -e[k][q]));
        for r in 0..4 {
            if r == 1 {
                row = std::array::from_fn(|k| std::array::from_fn(|q| -b[k] - e[k][q]));
            } else if r > 1 {
                row = std::array::from_fn(|k| std::array::from_fn(|q| -b[k] + row[k][q]));
            }
            for p in 0..4 {
                let v: [f32; 4] = std::array::from_fn(|k| fused(-c[k], p as f32, base[k]));
                for q in 0..4 {
                    let inside = row[0][q] < v[0] && row[1][q] < v[1] && row[2][q] < v[2];
                    let value = if r == 0 { v[3] + e[3][q] } else { v[3] - row[3][q] };
                    put(&mut tile[(y + r) * ROW + (x + p) * 4 + q], inside, value);
                }
            }
        }
    }
}

/// The cells of the tile (bit `4 * row + column`, 8 x 6 pixels each) the
/// large rasteriser does for a triangle.
pub(super) fn cells(record: &Record, origin: [f32; 2]) -> u16 {
    let Record { a, b, c, d } = *record;
    let [ox, oy] = origin;
    // The corner of a cell each edge is tested at, and the edge's value there.
    let t: [f32; 3] = std::array::from_fn(|k| {
        let right = if c[k] < -c[k] { 8.0 } else { 0.0 };
        // Not "less than": a NaN takes the lower corner, as the title's test does.
        let down = if b[k] < -b[k] { 0.0 } else { 6.0 };
        fused(c[k], right, fused(-b[k], down, fused(-b[k], oy, c[k] * ox)))
    });
    let mut cells = 0;
    for j in 0..4 {
        let in_rows = d[2] < oy + 6.0 * (j + 1) as f32 && oy + 6.0 * (j as f32) < d[3];
        for i in 0..4 {
            let in_columns = d[0] < ox + 8.0 * (i + 1) as f32 && ox + 8.0 * (i as f32) < d[1];
            let edges = (0..3).all(|k| fused(6.0 * b[k], -(j as f32), t[k]) < fused(8.0 * i as f32, -c[k], a[k]));
            if in_rows && in_columns && edges {
                cells |= 1 << (4 * j + i);
            }
        }
    }
    cells
}

/// The title's large rasteriser: each listed triangle into the cells it
/// touches, 6 rows of 8 pixels a cell.
pub fn large(list: &[u16], records: &[Record], tile: &mut [f32; TILE], origin: [f32; 2]) {
    const SX: [f32; 4] = [0.0, 0.5, 0.0, 0.5];
    const SY: [f32; 4] = [-0.0, -0.0, -0.5, -0.5];
    let [ox, oy] = origin;
    for &index in list {
        let record = &records[usize::from(index)];
        let cells = cells(record, origin);
        if cells == 0 {
            continue;
        }
        let Record { a, b, c, .. } = *record;
        // Per term and sample, then one more -B a row.
        let mut rows = [[[0.0f32; 4]; 4]; 6];
        rows[0] = std::array::from_fn(|k| std::array::from_fn(|q| fused(SY[q] - oy, b[k], (ox + SX[q]) * c[k])));
        for r in 1..6 {
            rows[r] = std::array::from_fn(|k| std::array::from_fn(|q| rows[r - 1][k][q] + -b[k]));
        }
        for cell in (0..16).filter(|cell| cells & 1 << cell != 0) {
            let (i, j) = (cell % 4, cell / 4);
            let base: [f32; 4] = std::array::from_fn(|k| fused(-(8.0 * i as f32), c[k], fused(b[k], 6.0 * j as f32, a[k])));
            for (r, row) in rows.iter().enumerate() {
                for p in 0..8 {
                    let v: [f32; 4] = std::array::from_fn(|k| fused(-c[k], p as f32, base[k]));
                    for q in 0..4 {
                        let inside = row[0][q] < v[0] && row[1][q] < v[1] && row[2][q] < v[2];
                        put(&mut tile[(6 * j + r) * ROW + (8 * i + p) * 4 + q], inside, v[3] - row[3][q]);
                    }
                }
            }
        }
    }
}
