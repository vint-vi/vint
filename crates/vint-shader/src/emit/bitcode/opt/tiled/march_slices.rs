//! Preserve the two classified volume writes in lane and slice order.
//! Each loop runs a pair of stores before testing z and its independent
//! safety counter. Issue up to four such pairs per back edge, reusing the
//! same immutable table decodes. Never transfer a tied winner to another
//! lane or assume the computed z is in the texture.

use super::{
    Bin, Cast, DEAD, FIXED, FOLD, Module, Op, REUSE, Term, V, for_each_operand, pred,
    rows::{self, Check},
};
use crate::emit::{self, by_hash, lower, shader::Shader};
use std::sync::OnceLock;

const REQUIRED: u32 = DEAD | FOLD | REUSE | FIXED;
const WIDTH: u32 = 4;
const LIMIT: u32 = 4096;

// Mode 5 only gained visibility of its existing helper and this key call.
// Keep its original source key. Every other byte still contributes to it.
pub(super) fn depth_key(source: &str) -> blake3::Hash {
    let source = source
        .replacen("pub(super) fn share_depth(", "fn share_depth(", 1)
        .replacen(
            "super::march_slices::depth_key(include_str!(\"march_depth.rs\"))",
            "blake3::hash(include_bytes!(\"march_depth.rs\"))",
            1,
        );
    blake3::hash(source.as_bytes())
}

fn enabled(hash: u64, passes: u32, value: &str, amd: bool, rdna: bool) -> bool {
    matches!(hash, 0x915e_d81e_a580_a276 | 0x87df_9971_1607_dd60)
        && value == "6"
        && passes & REQUIRED == REQUIRED
        && amd
        && rdna
}

fn selected(hash: u64) -> bool {
    static MODE: OnceLock<String> = OnceLock::new();
    cfg!(test)
        && matches!(hash, 0x915e_d81e_a580_a276 | 0x87df_9971_1607_dd60)
        && enabled(
            hash,
            emit::shader_opt(),
            MODE.get_or_init(|| std::env::var("VINT_NATIVE_MARCH").unwrap_or_default()),
            emit::host_is_amd_vendor(),
            lower::tiled_rdna(),
        )
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(13);
    f.u8(6);
    rows::feed(f);
    for source in [
        include_bytes!("march_depth.rs").as_slice(),
        include_bytes!("march_slices.rs").as_slice(),
    ] {
        f.list(blake3::hash(source).as_bytes(), |f, &b| f.u8(b));
    }
    true
}

#[derive(Debug)]
struct Slice {
    head: usize,
    latch: usize,
    exit: usize,
    count: V,
    z: V,
    end: V,
    next: V,
    guard: V,
    stores: [u32; 2],
    threshold: Option<V>,
}

impl Check<'_> {
    fn add_one(&self, x: V, y: V) -> bool {
        matches!(self.op(x), Some(&Op::Bin(Bin::Add,a,b))
            if (a == y && self.k(b) == Some(1)) || (b == y && self.k(a) == Some(1)))
    }

    // Both handles come from the same immutable table, B12 then B11.
    // The table result is uniform over the wave even after lanes leave.
    fn volume_handle(&self, h: V, slot: u32) -> Option<()> {
        let raw = self.annotated(h, &[4100, 1033])?;
        let &[idx, sampler, varying] = self.call(raw, "dx.op.createHandleFromHeap", 218)? else {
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
        (self.table_word(value, 1, 32)? == (1, slot * 32)).then_some(())
    }

    fn slice_loop(&self, head: usize, preds: &[Vec<usize>]) -> Option<Slice> {
        let m = self.0;
        let h = &m.blocks[head];
        let Term::CondBr(guard, exit, latch) = h.term? else {
            return None;
        };
        if h.phis.len() != 2
            || !m.blocks[exit].phis.is_empty()
            || !matches!(m.term(latch), Some(Term::Br(b)) if b == head)
            || !m.blocks[latch].phis.is_empty()
            || preds[latch] != [head]
        {
            return None;
        }
        let &[increment] = m.blocks[latch].body.as_slice() else {
            return None;
        };
        let &Op::Bin(Bin::Or, finished, capped) = self.op(guard)? else {
            return None;
        };
        let &Op::Cmp(pred::IUGE, count, cap) = self.op(capped)? else {
            return None;
        };
        let &Op::Cmp(pred::EQ, left, right) = self.op(finished)? else {
            return None;
        };
        let incoming = |v: V| {
            let Op::Phi(p) = self.op(v)? else { return None };
            let [(a, b), (c, d)] = *p.as_slice() else {
                return None;
            };
            if b == latch && d != latch {
                Some((c, a))
            } else if d == latch && b != latch {
                Some((a, c))
            } else {
                None
            }
        };
        let z = V::Inst(*h.phis.iter().find(|&&i| V::Inst(i) != count)?);
        let (_, next) = incoming(z)?;
        let (initial, advance) = incoming(count)?;
        if !h.phis.iter().any(|&i| V::Inst(i) == count)
            || self.k(initial)? != 0
            || self.k(cap)? != LIMIT
            || !self.add_one(next, z)
            || advance != V::Inst(increment)
            || !self.add_one(advance, count)
        {
            return None;
        }
        let end = if left == next {
            right
        } else if right == next {
            left
        } else {
            return None;
        };
        let local = |v: V| matches!(v, V::Inst(i) if h.body.contains(&i) || h.phis.contains(&i));
        if local(end) {
            return None;
        }

        // Apart from the two stores, allow only arithmetic and the table
        // lookup operations. No atomics, barriers or reads of the volumes.
        let mut stores = Vec::new();
        for &i in &h.body {
            match &m.insts[i as usize].op {
                Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) => {}
                Op::Call(f, _) => match m.funcs[*f as usize].name.as_str() {
                    "dx.op.textureStore.f32" => stores.push(i),
                    "dx.op.rawBufferLoad.f32"
                    | "dx.op.waveReadLaneFirst.f32"
                    | "dx.op.binary.i32"
                    | "dx.op.annotateHandle"
                    | "dx.op.createHandleFromHeap" => {}
                    _ => return None,
                },
                _ => return None,
            }
        }
        let stores: [u32; 2] = stores.try_into().ok()?;
        let mut threshold = None;
        let mut xy = None;
        for (k, &store) in stores.iter().enumerate() {
            let &[handle, x, y, slice, r, g, b, a, mask] =
                self.call(V::Inst(store), "dx.op.textureStore.f32", 67)?
            else {
                return None;
            };
            self.volume_handle(handle, 12 - k as u32)?;
            if slice != z
                || xy.replace((x, y)).is_some_and(|p| p != (x, y))
                || [x, y].into_iter().any(local)
                || m.int_k(mask)? != (8, 15)
            {
                return None;
            }
            // RGB is either already computed, or bitcast from such a word.
            for v in [r, g, b] {
                if local(v) && !matches!(self.op(v), Some(&Op::Cast(Cast::Bitcast, v)) if !local(v))
                {
                    return None;
                }
            }
            if local(a) {
                if k != 1 {
                    return None;
                }
                let &Op::Cast(Cast::Bitcast, alpha) = self.op(a)? else {
                    return None;
                };
                let &Op::Select(test, zero, one) = self.op(alpha)? else {
                    return None;
                };
                let &Op::Cmp(pred::SGT, z0, t) = self.op(test)? else {
                    return None;
                };
                if z0 != z || local(t) || self.k(zero)? != 0 || self.k(one)? != 1f32.to_bits() {
                    return None;
                }
                threshold = Some(t);
            }
        }
        // The added exits need no result phis. Reject a later use of a
        // final iteration's values even when it is dominated by the head.
        for (b, block) in m.blocks.iter().enumerate() {
            if b == head || b == latch {
                continue;
            }
            let mut escapes = matches!(block.term, Some(Term::CondBr(c,..)) if local(c));
            for &i in block.phis.iter().chain(&block.body) {
                for_each_operand(&m.insts[i as usize].op, |v| escapes |= local(v));
            }
            if escapes {
                return None;
            }
        }
        Some(Slice {
            head,
            latch,
            exit,
            count,
            z,
            end,
            next,
            guard,
            stores,
            threshold,
        })
    }
}

impl Shader {
    pub(in crate::emit) fn march_slices(&mut self, passes: u32) {
        if passes & REQUIRED == REQUIRED && selected(by_hash::current_hash()) && self.share_depth()
        {
            self.m.unroll_slices();
        }
    }
}

impl Module {
    fn unroll_slices(&mut self) -> bool {
        let (_, preds, _) = self.analyze();
        let matched: Vec<_> = (0..self.blocks.len())
            .filter_map(|b| Check(self).slice_loop(b, &preds))
            .collect();
        if matched.len() != 2
            || matched.iter().filter(|s| s.threshold.is_none()).count() != 1
            || !matched
                .iter()
                .any(|s| s.threshold.is_some() && Check(self).k(s.end) == Some(68))
        {
            return false;
        }
        for slice in matched {
            self.expand_slices(slice);
        }
        true
    }

    fn expand_slices(&mut self, s: Slice) {
        // The head keeps both original tests, including count >= 4096.
        // With the latch now advancing by four from zero, any non-exiting
        // head has count <= 4092. The following three pairs therefore need
        // only the original z equality. Iteration 4096 still writes once.
        const {
            assert!(LIMIT.is_multiple_of(WIDTH));
        }
        let mut block = s.head;
        let mut stop = s.guard;
        let mut z = s.next;
        for offset in 2..=WIDTH {
            let work = self.new_block();
            self.terminate(block, Term::CondBr(stop, s.exit, work));
            for (k, i) in s.stores.into_iter().enumerate() {
                let mut store = self.insts[i as usize].clone();
                let Op::Call(_, args) = &mut store.op else {
                    unreachable!()
                };
                args[4] = z;
                if k == 1
                    && let Some(t) = s.threshold
                {
                    let test = self.cmp(work, pred::SGT, z, t);
                    let zero = self.i32(0);
                    let one = self.i32(1f32.to_bits());
                    let alpha = self.select(work, test, zero, one);
                    args[8] = self.cast(work, Cast::Bitcast, alpha, self.type_of(args[8]));
                }
                self.push(work, store.ty, store.op);
            }
            let delta = self.i32(offset);
            z = self.bin(work, Bin::Add, s.z, delta);
            stop = self.cmp(work, pred::EQ, z, s.end);
            block = work;
        }
        self.terminate(block, Term::CondBr(stop, s.exit, s.latch));
        let i = self.blocks[s.latch].body[0];
        let stride = self.i32(WIDTH);
        self.insts[i as usize].op = Op::Bin(Bin::Add, s.count, stride);
        let V::Inst(id) = s.z else { unreachable!() };
        let Op::Phi(p) = &mut self.insts[id as usize].op else {
            unreachable!()
        };
        for (v, b) in p {
            if *b == s.latch {
                *v = z;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{bitcode::Attr, shader::SLOT_TABLES};

    #[test]
    fn exact_shader_and_key() {
        for id in [0x915e_d81e_a580_a276, 0x87df_9971_1607_dd60] {
            assert!(enabled(id, REQUIRED, "6", true, true));
            for other in ["", "0", "1", "2", "3", "4", "5", "06", "7"] {
                assert!(!enabled(id, REQUIRED, other, true, true));
            }
            assert!(!enabled(id, REQUIRED & !DEAD, "6", true, true));
            assert!(!enabled(id, REQUIRED, "6", false, true));
            assert!(!enabled(id, REQUIRED, "6", true, false));
            assert!(!enabled(id ^ 1, REQUIRED, "6", true, true));
        }
        let source = include_str!("march_depth.rs");
        assert_ne!(
            depth_key(source),
            depth_key(&source.replace("share_depth();", "share_depth2();"))
        );
        assert_ne!(
            depth_key(source),
            depth_key(&source.replace("v == \"5\"", "v == \"6\""))
        );
    }

    fn fixture(change: &str, start: u32, end: u32) -> Shader {
        let mut s = Shader::new(false);
        let [
            zero,
            one,
            two,
            four,
            five,
            limit,
            threshold,
            zero_bits,
            one_bits,
        ] = [0, 1, 2, 4, 5, 999999, 15, 0, 1f32.to_bits()].map(|x| s.m.i32(x));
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
        let table = s.root_srv_handle(SLOT_TABLES);
        let undef = s.m.undef(s.t.i32);
        let single = s.m.i8(1);
        let mut entry = 0;
        for tail in [false, true] {
            let head = s.m.new_block();
            let latch = s.m.new_block();
            let exit = s.m.new_block();
            s.m.terminate(entry, Term::Br(head));
            let counter = s.m.phi(head, s.t.i32);
            let z = s.m.phi(head, s.t.i32);
            for slot in [12, 11] {
                let off = s.m.i32(32 * slot + u32::from(change == "offset") * 32);
                let addr = s.m.bin(head, Bin::Add, base, off);
                let addr = s.m.bin(head, Bin::LShr, addr, five);
                let addr = s.m.bin(head, Bin::Shl, addr, two);
                let load = s.op(
                    head,
                    "rawBufferLoad.f32",
                    Attr::ReadOnly,
                    s.t.res_ret,
                    139,
                    &[table, addr, undef, single, four],
                );
                let word = s.m.extract(head, load, 0);
                let wave = s.op(
                    head,
                    "waveReadLaneFirst.f32",
                    Attr::NoUnwind,
                    s.t.f32,
                    118,
                    &[word],
                );
                let idx = s.m.cast(head, Cast::Bitcast, wave, s.t.i32);
                let idx = s.op(
                    head,
                    "binary.i32",
                    Attr::ReadNone,
                    s.t.i32,
                    40,
                    &[idx, limit],
                );
                let varying = s.m.bool(change == "varying");
                let raw = s.op(
                    head,
                    "createHandleFromHeap",
                    Attr::ReadNone,
                    s.t.handle,
                    218,
                    &[idx, no, varying],
                );
                let h = s.annotate(head, raw, 4100, 1033);
                let color = s.m.f32(0);
                let alpha = if tail && slot == 11 {
                    let test = s.m.cmp(
                        head,
                        if change == "alpha" {
                            pred::SGE
                        } else {
                            pred::SGT
                        },
                        z,
                        threshold,
                    );
                    let value = s.m.select(head, test, zero_bits, one_bits);
                    s.m.cast(head, Cast::Bitcast, value, s.t.f32)
                } else {
                    color
                };
                let mask = s.m.i8(if change == "mask" { 7 } else { 15 });
                s.op(
                    head,
                    "textureStore.f32",
                    Attr::NoUnwind,
                    s.t.void,
                    67,
                    &[h, zero, one, z, color, color, color, alpha, mask],
                );
            }
            let cap = s.m.i32(if change == "cap" { 4095 } else { 4096 });
            let first = s.m.i32(start);
            let last = s.m.i32(if tail { 68 } else { end });
            let next = s.m.bin(head, Bin::Add, one, z);
            let finished = s.m.cmp(head, pred::EQ, next, last);
            let capped = s.m.cmp(head, pred::IUGE, counter, cap);
            let stop = s.m.bin(head, Bin::Or, finished, capped);
            s.m.terminate(head, Term::CondBr(stop, exit, latch));
            let next_count = s.m.bin(latch, Bin::Add, counter, one);
            s.m.terminate(latch, Term::Br(head));
            s.m.set_phi(
                counter,
                vec![
                    (if change == "seed" { one } else { zero }, entry),
                    (next_count, latch),
                ],
            );
            s.m.set_phi(z, vec![(first, entry), (next, latch)]);
            if change == "use" {
                s.m.bin(exit, Bin::Add, z, one);
            }
            entry = exit;
        }
        s.m.terminate(entry, Term::Ret);
        s
    }

    // Interpret the generated integer control flow, including both phis
    // and the per-slice alpha test. Handle decodes are checked separately.
    fn trace(m: &Module) -> Vec<(u32, u32)> {
        let mut last = usize::MAX;
        let mut b = 0;
        let mut writes = Vec::new();
        let mut regs = vec![0u32; m.insts.len()];
        for _ in 0..25000 {
            let block = &m.blocks[b];
            for &i in block.phis.iter().chain(&block.body) {
                let read = |v: V| {
                    if let V::Inst(k) = v {
                        regs[k as usize]
                    } else {
                        Check(m).k(v).unwrap_or_default()
                    }
                };
                regs[i as usize] = match &m.insts[i as usize].op {
                    Op::Phi(p) => read(p.iter().find(|q| q.1 == last).unwrap().0),
                    Op::Cmp(pred::IUGE, x, y) => u32::from(read(*x) >= read(*y)),
                    Op::Cmp(pred::EQ, x, y) => u32::from(read(*x) == read(*y)),
                    Op::Cmp(pred::SGT, x, y) => u32::from((read(*x) as i32) > (read(*y) as i32)),
                    Op::Bin(Bin::Add, x, y) => read(*x).wrapping_add(read(*y)),
                    Op::Bin(Bin::Or, x, y) => read(*x) | read(*y),
                    Op::Select(c, x, y) => {
                        if read(*c) != 0 {
                            read(*x)
                        } else {
                            read(*y)
                        }
                    }
                    Op::Cast(Cast::Bitcast, v) => read(*v),
                    Op::Call(f, args) if m.funcs[*f as usize].name == "dx.op.textureStore.f32" => {
                        writes.push((read(args[4]), read(args[8])));
                        0
                    }
                    _ => 0,
                };
            }
            last = b;
            match block.term.unwrap() {
                Term::Br(next) => b = next,
                Term::CondBr(V::Inst(id), t, f) => b = if regs[id as usize] != 0 { t } else { f },
                Term::Ret => return writes,
                _ => panic!("invalid branch"),
            }
        }
        panic!("loop failed to terminate")
    }

    #[test]
    fn preserves_pairs_at_every_exit_and_limit() {
        for (start, end) in [
            (0, 1),
            (15, 17),
            (14, 17),
            (12, 16),
            (11, 16),
            (67, 68),
            (0, 4095),
            (0, 4096),
            (0, 4097),
            (0, 4098),
            (0, u32::MAX),
            (u32::MAX - 2, 5),
        ] {
            let mut s = fixture("", start, end);
            let expected = trace(&s.m);
            let count = |end: u32| usize::try_from(end.wrapping_sub(start).min(4097)).unwrap();
            assert_eq!(expected.len(), 2 * (count(end) + count(68)));
            assert!(s.m.unroll_slices());
            let actual = trace(&s.m);
            assert_eq!(actual, expected);
            assert!(!s.m.unroll_slices());
        }
    }

    #[test]
    fn rejects_unproven_loops_and_changing_descriptors() {
        for change in [
            "cap", "seed", "table", "offset", "varying", "alpha", "mask", "use",
        ] {
            let mut s = fixture(change, 11, 24);
            assert!(!s.m.unroll_slices(), "{change}");
        }
    }
}
