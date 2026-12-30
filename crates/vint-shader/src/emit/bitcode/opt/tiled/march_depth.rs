//! Share the nine B5 depth reads in the classified march's entry block.
//! The original center read also supplies the subsample ID and stays in
//! place. Nothing after the first divergent branch changes.

use super::{
    Attr, Bin, Cast, Const, DEAD, FIXED, FOLD, Op, REUSE, V, pred,
    rows::{self, Check},
};
use crate::emit::{self, by_hash, lower, shader::Shader};
use std::sync::OnceLock;

const CLASS_3: u64 = 0x915e_d81e_a580_a276;
const CLASS_19: u64 = 0x87df_9971_1607_dd60;
const REQUIRED: u32 = DEAD | FOLD | REUSE | FIXED;

fn selected(hash: u64) -> bool {
    if !cfg!(test) || !matches!(hash, CLASS_3 | CLASS_19) {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_MARCH").is_some_and(|v| v == "5"))
        && emit::shader_opt() & REQUIRED == REQUIRED
        && emit::host_is_amd_vendor()
        && lower::tiled_rdna()
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(13);
    f.u8(5);
    rows::feed(f);
    f.list(
        super::march_slices::depth_key(include_str!("march_depth.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

struct Tile {
    handle: V,
    lane: V,
    cell: [V; 2],
    center: V,
}

impl Check<'_> {
    // B5 is a uniform, read-only Texture2D. Retain the bounded handle and
    // the exact integer Load semantics, including reads outside the view.
    fn b5(&self, handle: V) -> Option<()> {
        let id = self.annotated(handle, &[2, 1033])?;
        let &[idx, sampler, varying] = self.call(id, "dx.op.createHandleFromHeap", 218)? else {
            return None;
        };
        if self.0.int_k(sampler)? != (1, 0) || self.0.int_k(varying)? != (1, 0) {
            return None;
        }
        let (word, _) = self.min(idx)?;
        let &Op::Cast(Cast::Bitcast, wave) = self.op(word)? else {
            return None;
        };
        let &[value] = self.call(wave, "dx.op.waveReadLaneFirst.f32", 118)? else {
            return None;
        };
        (self.table_word(value, 1, 32)? == (1, 5 * 32)).then_some(())
    }

    fn depth_sample(&self, v: V) -> Option<(V, [V; 2])> {
        let &Op::Extract(agg, 1) = self.op(v)? else {
            return None;
        };
        let &[h, mip, x, y, z, a, b, c] = self.call(agg, "dx.op.textureLoad.f32", 66)? else {
            return None;
        };
        let V::Const(u) = z else { return None };
        (self.k(mip)? == 0
            && [a, b, c] == [z; 3]
            && matches!(self.0.consts[u as usize].1, Const::Undef))
        .then_some((h, [x, y]))
    }

    // Both coordinates must describe the same 8x4 wave. The aligned high
    // part of the logical thread index drops out of both remainders.
    fn depth_lane(&self, [x, y]: [V; 2]) -> Option<V> {
        let &Op::Bin(Bin::Add, tx, ix) = self.op(x)? else {
            return None;
        };
        let &Op::Bin(Bin::Add, ty, iy) = self.op(y)? else {
            return None;
        };
        let tx = self.bin(tx, Bin::And, 2040)?;
        let word = self.bin(tx, Bin::Shl, 3)?;
        self.call(word, "dx.op.waveReadLaneFirst.i32", 118)?;
        let ty = self.bin(ty, Bin::Shl, 2)?;
        let &[width, offset, src] = self.call(ty, "dx.op.tertiary.i32", 52)? else {
            return None;
        };
        let logical = self.bin(ix, Bin::URem, 8)?;
        let row = self.bin(iy, Bin::URem, 4)?;
        if self.k(width)? != 8
            || self.k(offset)? != 8
            || src != word
            || self.bin(row, Bin::UDiv, 8)? != logical
        {
            return None;
        }
        let &Op::Bin(Bin::Add, base, lane) = self.op(logical)? else {
            return None;
        };
        self.bin(base, Bin::And, !31)?;
        self.call(lane, "dx.op.waveGetLaneIndex", 111)?;
        Some(lane)
    }

    // Recognise 3 * floor(pixel / 3), with the original unsigned high
    // multiply and trailing shift. Reuse the original cell coordinates.
    fn depth_cell(&self, origin: V, pixel: V) -> Option<V> {
        let &Op::Bin(Bin::Add, twice, cell) = self.op(origin)? else {
            return None;
        };
        if self.bin(twice, Bin::Shl, 1)? != cell {
            return None;
        }
        let high = self.bin(cell, Bin::LShr, 1)?;
        let &Op::Cast(Cast::Trunc, upper) = self.op(high)? else {
            return None;
        };
        let &Op::Bin(Bin::LShr, product, bits) = self.op(upper)? else {
            return None;
        };
        let &Op::Bin(Bin::Mul, k, wide) = self.op(product)? else {
            return None;
        };
        let &Op::Cast(Cast::ZExt, original) = self.op(wide)? else {
            return None;
        };
        (self.0.int_k(bits)? == (64, 32)
            && self.0.int_k(k)? == (64, 0xaaaa_aaab)
            && original == pixel)
            .then_some(cell)
    }

    fn depth_tile(&self, test: V, uses: &[u8]) -> Option<Tile> {
        let &Op::Cmp(pred::OEQ, center, mut value) = self.op(test)? else {
            return None;
        };
        let (handle, pos) = self.depth_sample(center)?;
        self.b5(handle)?;
        let lane = self.depth_lane(pos)?;
        let mut coords = [[pos[0]; 2]; 9];
        for xy in coords.iter_mut().rev() {
            let V::Inst(i) = value else { return None };
            if uses[i as usize] != 1 {
                return None;
            }
            let &[previous, sample] = self.call(value, "dx.op.binary.f32", 35)? else {
                return None;
            };
            let (h, coord) = self.depth_sample(sample)?;
            if h != handle {
                return None;
            }
            *xy = coord;
            value = previous;
        }
        if self.0.float_bits(value)? != 0 {
            return None;
        }
        let mut cell = pos;
        for axis in 0..2 {
            let origin = coords[0][axis];
            cell[axis] = self.depth_cell(origin, pos[axis])?;
            for (n, xy) in coords.iter().enumerate() {
                let delta = if axis == 0 { n % 3 } else { n / 3 };
                if delta == 0 {
                    if xy[axis] != origin {
                        return None;
                    }
                } else {
                    let &Op::Bin(Bin::Add, k, base) = self.op(xy[axis])? else {
                        return None;
                    };
                    if base != origin || self.k(k)? != delta as u32 {
                        return None;
                    }
                }
            }
        }
        Some(Tile {
            handle,
            lane,
            cell,
            center,
        })
    }
}

impl Shader {
    pub(in crate::emit) fn march_depth(&mut self, passes: u32) {
        if passes & REQUIRED == REQUIRED && selected(by_hash::current_hash()) {
            self.share_depth();
        }
    }

    pub(super) fn share_depth(&mut self) -> bool {
        if self.entry != 0
            || self.threads != Some([8, 4, 1])
            || self.host_threads() != Some([32, 1, 1])
            || self.wave_size != Some(32)
            || self.mesh.is_some()
            || self.pixel
        {
            return false;
        }
        let check = Check(&self.m);
        let effects = self.m.effects();
        let uses = check.uses();
        // No preceding control flow or effects. Every wave read below is
        // executed by all 32 lanes and references an active lane.
        let Some((at, cmp, tile)) = self.m.blocks[0]
            .body
            .iter()
            .enumerate()
            .take_while(|&(_, &i)| !self.m.has_effect(&effects, i))
            .find_map(|(n, &i)| Some((n, i, check.depth_tile(V::Inst(i), &uses)?)))
        else {
            return false;
        };
        let tail = self.m.blocks[0].body.split_off(at);
        let max = self.depth_max(&tile);
        self.m.insts[cmp as usize].op = Op::Cmp(pred::OEQ, tile.center, max);
        self.m.blocks[0].body.extend(tail);
        self.m.optimise(DEAD);
        true
    }

    fn depth_max(&mut self, tile: &Tile) -> V {
        let [cx, cy] = tile.cell;
        let lane = tile.lane;
        let [one, two, three, four, seven] = [1, 2, 3, 4, 7].map(|n| self.m.i32(n));
        let first = |s: &mut Self, v| {
            s.op(
                0,
                "waveReadLaneFirst.i32",
                Attr::NoUnwind,
                s.t.i32,
                118,
                &[v],
            )
        };
        let read = |s: &mut Self, v, i| {
            s.op(
                0,
                "waveReadLaneAt.i32",
                Attr::NoUnwind,
                s.t.i32,
                117,
                &[v, i],
            )
        };
        let x0 = first(self, cx);
        let y0 = first(self, cy);
        let last = read(self, cx, seven);
        // Eight columns touch three or four aligned 3x3 cells, four rows
        // always touch two. Assign four lanes per cell and repeat the last
        // column when the fourth one is absent.
        let col = self.m.bin(0, Bin::LShr, lane, two);
        let col = self.m.bin(0, Bin::And, col, three);
        let row = self.m.bin(0, Bin::LShr, lane, four);
        let x = self.m.bin(0, Bin::Add, x0, col);
        let x = self.op(0, "binary.i32", Attr::ReadNone, self.t.i32, 40, &[x, last]);
        let y = self.m.bin(0, Bin::Add, y0, row);
        let x = self.m.bin(0, Bin::Mul, x, three);
        let y = self.m.bin(0, Bin::Mul, y, three);
        let i = self.m.bin(0, Bin::And, lane, one);
        let j = self.m.bin(0, Bin::LShr, lane, one);
        let j = self.m.bin(0, Bin::And, j, one);
        let odd = self.m.cmp(0, pred::EQ, j, one);
        let right = self.m.select(0, odd, i, two);
        let bottom = self.m.select(0, odd, two, i);
        // Top-left 2x2, right and bottom edges, then the common corner.
        let values = [(i, j), (right, bottom), (two, two)].map(|(dx, dy)| {
            let sx = self.m.bin(0, Bin::Add, x, dx);
            let sy = self.m.bin(0, Bin::Add, y, dy);
            self.depth_read(tile.handle, sx, sy)
        });
        // With a +0 seed a single NaN is ignored and two NaNs never
        // reach FMax together. Only equality consumes the result, so the
        // sign of a tied zero is immaterial. Keep every tied winner.
        let mut depth = self.m.f32(0);
        for val in values {
            depth = self.op(
                0,
                "binary.f32",
                Attr::ReadNone,
                self.t.f32,
                35,
                &[depth, val],
            );
        }
        let exchange = |s: &mut Self, v, other| {
            let bits = s.m.cast(0, Cast::Bitcast, v, s.t.i32);
            let bits = read(s, bits, other);
            s.m.cast(0, Cast::Bitcast, bits, s.t.f32)
        };
        for delta in [one, two] {
            let other = self.m.bin(0, Bin::Xor, lane, delta);
            let v = exchange(self, depth, other);
            depth = self.op(0, "binary.f32", Attr::ReadNone, self.t.f32, 35, &[depth, v]);
        }
        let col = self.m.bin(0, Bin::Sub, cx, x0);
        let row = self.m.bin(0, Bin::Sub, cy, y0);
        let col = self.m.bin(0, Bin::Shl, col, two);
        let row = self.m.bin(0, Bin::Shl, row, four);
        let owner = self.m.bin(0, Bin::Or, col, row);
        exchange(self, depth, owner)
    }

    fn depth_read(&mut self, handle: V, x: V, y: V) -> V {
        let zero = self.m.i32(0);
        let u = self.m.undef(self.t.i32);
        let sample = self.op(
            0,
            "textureLoad.f32",
            Attr::ReadOnly,
            self.t.res_ret,
            66,
            &[handle, zero, x, y, u, u, u, u],
        );
        self.m.extract(0, sample, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::bitcode::{Term, opt::SLOT_TABLES};
    use std::collections::BTreeSet;
    use crate::maps::HashMap;

    fn fixture(change: &str) -> Shader {
        let mut s = Shader::new(false);
        s.threads = Some([8, 4, 1]);
        s.wave_size = Some(32);
        let [
            zero,
            one,
            two,
            three,
            four,
            five,
            eight,
            mask,
            row_mask,
            slot,
            limit,
        ] = [0, 1, 2, 3, 4, 5, 8, !31, 2040, 5 * 32, 999999].map(|n| s.m.i32(n));
        let no = s.m.bool(false);
        let cbv = s.m.i8(2);
        let bind = s.m.aggregate(s.t.bind, &[zero, zero, zero, cbv]);
        let id = s.op(
            0,
            "createHandleFromBinding",
            Attr::ReadNone,
            s.t.handle,
            217,
            &[bind, zero, no],
        );
        let user = s.annotate(0, id, 13, 32);
        let data = s.op(
            0,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            s.t.cbuf_ret,
            59,
            &[user, one],
        );
        let base = s.m.extract(0, data, u32::from(change != "table"));
        let addr = s.m.bin(0, Bin::Add, base, slot);
        let addr = s.m.bin(0, Bin::LShr, addr, five);
        let addr = s.m.bin(0, Bin::Shl, addr, two);
        let table = s.root_srv_handle(SLOT_TABLES);
        let u = s.m.undef(s.t.i32);
        let single = s.m.i8(1);
        let load = s.op(
            0,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &[table, addr, u, single, four],
        );
        let value = s.m.extract(0, load, 0);
        let value = s.op(
            0,
            "waveReadLaneFirst.f32",
            Attr::NoUnwind,
            s.t.f32,
            118,
            &[value],
        );
        let index = s.m.cast(0, Cast::Bitcast, value, s.t.i32);
        let index = s.op(
            0,
            "binary.i32",
            Attr::ReadNone,
            s.t.i32,
            40,
            &[index, limit],
        );
        let varying = s.m.bool(change == "varying");
        let id = s.op(
            0,
            "createHandleFromHeap",
            Attr::ReadNone,
            s.t.handle,
            218,
            &[index, no, varying],
        );
        let h = s.annotate(0, id, 2, 1033);
        let tid = s.op(
            0,
            "flattenedThreadIdInGroup.i32",
            Attr::ReadNone,
            s.t.i32,
            96,
            &[],
        );
        let word = s.op(
            0,
            "waveReadLaneFirst.i32",
            Attr::NoUnwind,
            s.t.i32,
            118,
            &[tid],
        );
        let lane = s.op(0, "waveGetLaneIndex", Attr::ReadOnly, s.t.i32, 111, &[]);
        let hi = s.m.bin(0, Bin::And, word, mask);
        let thread = s.m.bin(0, Bin::Add, hi, lane);
        let ix = s.m.bin(
            0,
            Bin::URem,
            thread,
            if change == "stride" { four } else { eight },
        );
        let iy = s.m.bin(0, Bin::UDiv, thread, eight);
        let iy = s.m.bin(0, Bin::URem, iy, four);
        let tx = s.m.bin(0, Bin::Shl, word, three);
        let tx = s.m.bin(0, Bin::And, tx, row_mask);
        let ty = s.op(
            0,
            "tertiary.i32",
            Attr::ReadNone,
            s.t.i32,
            52,
            &[eight, eight, word],
        );
        let ty = s.m.bin(0, Bin::Shl, ty, two);
        let x = s.m.bin(0, Bin::Add, tx, ix);
        let y = s.m.bin(0, Bin::Add, ty, iy);
        let center = s.depth_read(h, x, y);
        let ty = s.m.int(64);
        let magic = s.m.int_const(
            ty,
            if change == "magic" {
                0xaaaa_aaaa
            } else {
                0xaaaa_aaab
            },
        );
        let bits = s.m.int_const(ty, 32);
        let [x, y] = [x, y].map(|coord| {
            let v = s.m.cast(0, Cast::ZExt, coord, ty);
            let v = s.m.bin(0, Bin::Mul, magic, v);
            let v = s.m.bin(0, Bin::LShr, v, bits);
            let v = s.m.cast(0, Cast::Trunc, v, s.t.i32);
            let cell = s.m.bin(0, Bin::LShr, v, one);
            let twice = s.m.bin(0, Bin::Shl, cell, one);
            s.m.bin(0, Bin::Add, twice, cell)
        });
        let mut result = s.m.f32(u32::from(change == "seed"));
        for n in 0..9 {
            let dx = s.m.i32(n % 3);
            let dy = s.m.i32(if change == "offset" && n == 8 {
                1
            } else {
                n / 3
            });
            let px = if n % 3 == 0 {
                x
            } else {
                s.m.bin(0, Bin::Add, dx, x)
            };
            let py = if n / 3 == 0 {
                y
            } else {
                s.m.bin(0, Bin::Add, dy, y)
            };
            let depth = s.depth_read(h, px, py);
            result = s.op(
                0,
                "binary.f32",
                Attr::ReadNone,
                s.t.f32,
                35,
                &[result, depth],
            );
        }
        if change == "store" {
            let g = s.m.global("side", s.t.i32, 3);
            s.m.store(0, g, word);
        }
        let pred = if change == "compare" {
            pred::OGE
        } else {
            pred::OEQ
        };
        let test = s.m.cmp(0, pred, center, result);
        let t = s.m.new_block();
        let f = s.m.new_block();
        s.m.terminate(0, Term::CondBr(test, t, f));
        s.m.terminate(t, Term::Ret);
        s.m.terminate(f, Term::Ret);
        s.m.optimise(REQUIRED);
        s
    }

    #[test]
    fn march_depth_needs_the_exact_wave_and_depth_test() {
        let mut s = fixture("");
        s.wave_size = None;
        assert!(!s.share_depth());
        s.wave_size = Some(32);
        s.threads = Some([64, 1, 1]);
        assert!(!s.share_depth());
        s.threads = Some([8, 4, 1]);
        assert!(s.share_depth());
        assert!(!s.share_depth());
        let check = Check(&s.m);
        let reads = s.m.blocks[0]
            .body
            .iter()
            .filter(|&&i| check.depth_sample(V::Inst(i)).is_some())
            .count();
        assert_eq!(reads, 4);
        for change in [
            "table", "varying", "stride", "magic", "seed", "offset", "store", "compare",
        ] {
            assert!(!fixture(change).share_depth(), "{change}");
        }
        assert!(!selected(CLASS_19 ^ 1));
        assert!(!selected(CLASS_3 ^ 1));
    }

    // Exercise the emitted operations with 32 explicit lanes, checking the
    // union of all accessed texels as well as every winner. Include ties,
    // NaNs, signed zeros, out-of-range zero loads and the largest tile IDs.
    #[test]
    fn march_depth_has_the_same_samples_and_tied_winners() {
        let mut s = Shader::new(false);
        let h = s.root_srv_handle(SLOT_TABLES);
        let [lane, cx, cy] = ["lane", "cx", "cy"].map(|name| {
            let g = s.m.global(name, s.t.i32, 3);
            s.m.load(0, g)
        });
        let start = s.m.blocks[0].body.len();
        let out = s.depth_max(&Tile {
            handle: h,
            lane,
            cell: [cx, cy],
            center: lane,
        });
        let check = Check(&s.m);
        for tile_x in [0, 1, 2, 239, 254, 255] {
            for tile_y in [0, 1, 2, 253, 254, 255] {
                for seed in 0..8u32 {
                    let sample = |x: u32, y: u32| {
                        if seed == 0 && (x >= 1920 || y >= 1020) {
                            return 0.0;
                        }
                        let key = (x + 17 * y).wrapping_mul(0x9e37_79b9).rotate_left(seed);
                        match (key >> 29, seed) {
                            (_, 1) | (0, _) => f32::NAN,
                            (_, 2) | (1, _) => -0.0,
                            (_, 3) | (2, _) => 0.0,
                            (_, 4) | (3, _) => -1.0,
                            (4, 5) => f32::INFINITY,
                            _ => (key % 7) as f32,
                        }
                    };
                    let pixel = |lane: u32| (8 * tile_x + lane % 8, 4 * tile_y + lane / 8);
                    let lanes: [u32; 32] = std::array::from_fn(|n| n as u32);
                    let mut data = HashMap::from_iter([
                        (lane, lanes),
                        (cx, lanes.map(|l| pixel(l).0 / 3)),
                        (cy, lanes.map(|l| pixel(l).1 / 3)),
                    ]);
                    let mut touched = BTreeSet::new();
                    for &i in &s.m.blocks[0].body[start..] {
                        let v = V::Inst(i);
                        let op = check.op(v).unwrap();
                        if check.call(v, "dx.op.textureLoad.f32", 66).is_some() {
                            continue;
                        }
                        let at = |x, l: usize| {
                            check
                                .k(x)
                                .or_else(|| s.m.float_bits(x))
                                .unwrap_or_else(|| data[&x][l])
                        };
                        let vals = std::array::from_fn(|l| {
                            let get = |x| at(x, l);
                            match *op {
                                Op::Bin(op, a, b) => match op {
                                    Bin::Add => get(a) + get(b),
                                    Bin::Sub => get(a) - get(b),
                                    Bin::Mul => get(a) * get(b),
                                    Bin::Xor => get(a) ^ get(b),
                                    Bin::Or => get(a) | get(b),
                                    Bin::And => get(a) & get(b),
                                    Bin::Shl => get(a) << get(b),
                                    Bin::LShr => get(a) >> get(b),
                                    _ => panic!("unexpected bin {op:?}"),
                                },
                                Op::Cmp(pred::EQ, a, b) => u32::from(get(a) == get(b)),
                                Op::Select(flag, a, b) => get(if get(flag) != 0 { a } else { b }),
                                Op::Cast(Cast::Bitcast, a) => get(a),
                                Op::Extract(..) => {
                                    let (handle, [x, y]) = check.depth_sample(v).unwrap();
                                    assert_eq!(handle, h);
                                    touched.insert((get(x), get(y)));
                                    sample(get(x), get(y)).to_bits()
                                }
                                Op::Call(_, ref args) => match get(args[0]) {
                                    35 => f32::from_bits(get(args[1]))
                                        .max(f32::from_bits(get(args[2])))
                                        .to_bits(),
                                    40 => get(args[1]).min(get(args[2])),
                                    117 => at(args[1], get(args[2]) as usize),
                                    118 => at(args[1], 0),
                                    op => panic!("unexpected call {op}"),
                                },
                                _ => panic!("unexpected op {op:?}"),
                            }
                        });
                        data.insert(v, vals);
                    }
                    let mut expected = BTreeSet::new();
                    for l in lanes {
                        let (x, y) = pixel(l);
                        let mut winner = 0.0f32;
                        for n in 0..9 {
                            let a = x / 3 * 3 + n % 3;
                            let b = y / 3 * 3 + n / 3;
                            expected.insert((a, b));
                            winner = winner.max(sample(a, b));
                        }
                        let center = sample(x, y);
                        assert_eq!(
                            center == winner,
                            center == f32::from_bits(data[&out][l as usize])
                        );
                    }
                    assert_eq!(expected, touched);
                }
            }
        }
    }
}
