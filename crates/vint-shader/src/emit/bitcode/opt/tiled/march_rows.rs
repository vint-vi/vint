//! Guard contiguous constant reads in class 3 and 19 after ordinary cleanup.
//!
//! The source table word is allowed to be malformed. Preserve the original
//! wrapping add and unsigned minimum in the cold arm. In the hot arm a
//! uniform check proves that none of the six literal additions can wrap or
//! exceed the DXIL safety limit. Do not infer a resource's size from this
//! check. Both arms retain the exact same SRV, offsets, masks and alignment.

use super::{
    Bin, Cast, DEAD, FIXED, FOLD, FxHashMap, Module, Op, REUSE, Term, V, map_operands,
    rows::{self, Arms, Check},
};
use crate::emit::{self, by_hash, lower, shader::RAW_BYTE_LIMIT};
use std::sync::OnceLock;

const CLASS_3: u64 = 0x915e_d81e_a580_a276;
const CLASS_19: u64 = 0x87df_9971_1607_dd60;
const REQUIRED: u32 = DEAD | FOLD | REUSE | FIXED;
// Broadcast, cast, high-bit test, selects, bounded index and handle.
const DECODE: usize = 10;

fn selected(hash: u64) -> bool {
    if !cfg!(test) || !matches!(hash, CLASS_3 | CLASS_19) {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_MARCH").is_some_and(|v| v == "3"))
        && emit::shader_opt() & REQUIRED == REQUIRED
        && emit::host_is_amd_vendor()
        && lower::tiled_rdna()
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(13);
    f.u8(3);
    rows::feed(f);
    f.list(
        blake3::hash(include_bytes!("march_rows.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

struct Rows {
    block: usize,
    end: usize,
    base: V,
    max_offset: u32,
}

impl Check<'_> {
    fn rows(&self, block: usize, uses: &[u8]) -> Option<Rows> {
        let b = &self.0.blocks[block];
        let Term::Br(_) = b.term? else {
            return None;
        };
        let body = b.body.get(DECODE..)?;
        let &add = body.first()?;
        let base = self.bin(V::Inst(add), Bin::Add, 2384)?;
        let (handle, _) = self.raw(V::Inst(*body.get(2)?), 15)?;
        let (word, ordinary) = self.descriptor(base, handle)?;
        let &Op::Cast(Cast::Bitcast, wave) = self.op(word)? else {
            return None;
        };
        let &[value] = self.call(wave, "dx.op.waveReadLaneFirst.f32", 118)? else {
            return None;
        };
        if self.k(ordinary)? != 0 || self.table_word(value, 1, 32)? != (0, 101 * 32) {
            return None;
        }
        let mut remaining = body;
        let mut offset = 2384;
        for row in 0..6 {
            let &[add, cap, raw, ref rest @ ..] = remaining else {
                return None;
            };
            if row == 1 {
                let &Op::Bin(Bin::Add, _, k) = self.op(V::Inst(add))? else {
                    return None;
                };
                offset = self.k(k)?;
                if !matches!(offset, 2976 | 3088 | 3200 | 3312) {
                    return None;
                }
            } else if row > 1 {
                offset += 16;
            }
            // No uses outside this run except for scalar broadcasts.
            if self.bin(V::Inst(add), Bin::Add, offset)? != base
                || self.min(V::Inst(cap))? != (V::Inst(add), RAW_BYTE_LIMIT)
                || self.raw(V::Inst(raw), 15)? != (handle, V::Inst(cap))
                || uses[add as usize] != 1
                || uses[cap as usize] != 1
            {
                return None;
            }
            remaining = rest;
            let mut lanes = 0u8;
            while let &[extract, wave, ref tail @ ..] = remaining
                && let Op::Extract(source, lane @ 0..=3) = self.0.insts[extract as usize].op
                && source == V::Inst(raw)
            {
                if lanes & (1 << lane) != 0
                    || uses[extract as usize] != 1
                    || self.call(V::Inst(wave), "dx.op.waveReadLaneFirst.f32", 118)?
                        != [V::Inst(extract)]
                {
                    return None;
                }
                lanes |= 1 << lane;
                remaining = tail;
            }
            if !(3..=4).contains(&lanes.count_ones())
                || uses[raw as usize] != lanes.count_ones() as u8
            {
                return None;
            }
        }
        Some(Rows {
            block,
            end: b.body.len() - remaining.len(),
            base,
            max_offset: offset,
        })
    }
}

impl Module {
    pub(in crate::emit) fn march_rows(&mut self, passes: u32) {
        if passes & REQUIRED == REQUIRED && selected(by_hash::current_hash()) {
            self.guard_march_rows();
        }
    }

    fn guard_march_rows(&mut self) -> usize {
        // After DEAD, only retained instructions refer to current declarations.
        // Reject any writable buffers, barriers, non-uniform handles or
        // other side effects across the whole program.
        let effects = self.effects();
        let uses = Check(self).uses();
        for b in &self.blocks {
            for &i in b.phis.iter().chain(&b.body) {
                let op = &self.insts[i as usize].op;
                if let Op::Call(f, args) = op {
                    match self.funcs[*f as usize].name.as_str() {
                        "dx.op.createHandleFromHeap" => {
                            if !matches!(args.as_slice(), [_, _, _, flag] if self.int_k(*flag) == Some((1, 0)))
                            {
                                return 0;
                            }
                        }
                        "dx.op.textureStore.i32" | "dx.op.textureStore.f32" => continue,
                        _ => {}
                    }
                }
                if self.has_effect(&effects, i) {
                    return 0;
                }
            }
        }
        // One such run per block, immediately after its own descriptor
        // decode. This also prevents matching an already guarded cold arm.
        let runs: Vec<_> = (0..self.blocks.len())
            .filter_map(|b| Check(self).rows(b, &uses))
            .collect();
        let changed = runs.len();
        for rows in runs {
            self.guard_rows(rows);
        }
        changed
    }

    fn guard_rows(&mut self, rows: Rows) {
        let Rows {
            block,
            end,
            base,
            max_offset,
        } = rows;
        let Arms {
            fast,
            cold,
            join,
            body,
        } = self.row_arms(block, DECODE..end, base, max_offset, false);
        let mut repl = FxHashMap::default();
        for i in body {
            let inst = self.insts[i as usize].clone();
            let mut op = inst.op.clone();
            map_operands(&mut op, |v| repl.get(&v).copied().unwrap_or(v));
            // Remove exactly the checked UMin on the fast arm. Keep each
            // wave read with its source in both arms. Only scalars may
            // leave the matched region, so no resource phi is needed.
            if let Op::Call(f, args) = &op {
                match self.funcs[*f as usize].name.as_str() {
                    "dx.op.binary.i32" => {
                        self.blocks[cold].body.push(i);
                        repl.insert(V::Inst(i), args[1]);
                        continue;
                    }
                    "dx.op.waveReadLaneFirst.f32" => {
                        let a = self.push(fast, inst.ty, op);
                        let b = self.push(cold, inst.ty, inst.op);
                        self.insts[i as usize].op = Op::Phi(vec![(a, fast), (b, cold)]);
                        self.blocks[join].phis.push(i);
                        continue;
                    }
                    _ => {}
                }
            }
            self.blocks[cold].body.push(i);
            repl.insert(V::Inst(i), self.push(fast, inst.ty, op));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{
        bitcode::{Attr, pred},
        shader::{SLOT_TABLES, Shader},
    };

    fn raw(s: &mut Shader, b: usize, handle: V, addr: V, mask: u8) -> V {
        let args = [handle, addr, s.m.undef(s.t.i32), s.m.i8(mask), s.m.i32(4)];
        s.op(
            b,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &args,
        )
    }

    fn broadcast(s: &mut Shader, b: usize, load: V, lane: u32) -> V {
        let x = s.m.extract(b, load, lane);
        s.op(
            b,
            "waveReadLaneFirst.f32",
            Attr::NoUnwind,
            s.t.f32,
            118,
            &[x],
        )
    }

    fn fixture(change: &str, first: u32) -> (Shader, usize, usize, V) {
        let mut s = Shader::new(false);
        let entry = s.entry;
        let head = s.m.new_block();
        let b = s.m.new_block();
        let end = s.m.new_block();
        let zero = s.m.i32(0);
        let no = s.m.bool(false);
        let cbv = s.m.i8(2);
        let bind = s.m.aggregate(s.t.bind, &[zero, zero, zero, cbv]);
        let id = s.op(
            entry,
            "createHandleFromBinding",
            Attr::ReadNone,
            s.t.handle,
            217,
            &[bind, zero, no],
        );
        let user = s.annotate(entry, id, 13, 32);
        let row = s.m.i32(1);
        let words = s.op(
            entry,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            s.t.cbuf_ret,
            59,
            &[user, row],
        );
        let root = s.m.extract(entry, words, u32::from(change == "table"));
        let slot = s.m.i32(if change == "slot" { 100 * 32 } else { 101 * 32 });
        let addr = s.m.bin(entry, Bin::Add, root, slot);
        let five = s.m.i32(5);
        let two = s.m.i32(2);
        let addr = s.m.bin(entry, Bin::LShr, addr, five);
        let addr = s.m.bin(entry, Bin::Shl, addr, two);
        let table = s.root_srv_handle(if change == "root" {
            SLOT_TABLES - 1
        } else {
            SLOT_TABLES
        });
        let load = raw(&mut s, entry, table, addr, 1);
        let x = s.m.extract(entry, load, 0);
        s.m.terminate(entry, Term::Br(head));
        let phi = s.m.phi(head, s.t.i32);
        let test = s.m.cmp(head, pred::NE, phi, zero);
        s.m.terminate(head, Term::CondBr(test, b, end));
        let wave = s.op(
            b,
            "waveReadLaneFirst.f32",
            Attr::NoUnwind,
            s.t.f32,
            118,
            &[x],
        );
        let word = s.m.cast(b, Cast::Bitcast, wave, s.t.i32);
        let n = s.m.i32(31);
        let high = s.m.bin(b, Bin::LShr, word, n);
        let has = s.m.cmp(b, pred::NE, high, zero);
        let direct = s.m.i32(606783);
        let slot = s.m.select(b, has, direct, word);
        let four = s.m.i32(4);
        let shift = s.m.bin(b, Bin::Shl, word, four);
        let base = s.m.select(b, has, shift, zero);
        let last = s.m.i32(999999);
        let slot = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[slot, last]);
        let varying = s.m.bool(change == "varying");
        let id = s.op(
            b,
            "createHandleFromHeap",
            Attr::ReadNone,
            s.t.handle,
            218,
            &[slot, no, varying],
        );
        let srv = s.annotate(b, id, 11, 0);
        let mut result = Vec::new();
        let mut addresses = Vec::new();
        for i in 0..6 {
            let offset = if i == 0 { 2384 } else { first + 16 * (i - 1) };
            let k = s.m.i32(offset);
            let addr = s.m.bin(b, Bin::Add, base, k);
            addresses.push(addr);
            let mask = if change == "mask" && i == 4 { 7 } else { 15 };
            let load = raw(&mut s, b, srv, addr, mask);
            for lane in 0..4 {
                if (i == 3 && lane == 1)
                    || (mask == 7 && lane == 3)
                    || (first == 3312 && i > 0 && i != 3 && lane == 2)
                {
                    continue;
                }
                result.push(broadcast(&mut s, b, load, lane));
            }
            if i == 3 && change == "interleaved" {
                s.m.bin(b, Bin::Or, word, zero);
            }
        }
        if change == "cross" {
            s.m.bin(b, Bin::Or, addresses[3], zero);
        }
        if change == "mutable" {
            let ptr = s.m.global("mutable", s.t.i32, 3);
            s.m.store(b, ptr, word);
        }
        let mut acc = result[0];
        for &x in &result[1..] {
            acc = s.m.bin(b, Bin::Add, acc, x);
        }
        let next = s.m.cast(b, Cast::Bitcast, acc, s.t.i32);
        s.m.set_phi(phi, vec![(root, entry), (next, b)]);
        s.m.terminate(b, Term::Br(head));
        s.m.terminate(end, Term::Ret);
        (s, b, head, base)
    }

    #[test]
    fn hot_rows_are_bounded_and_fallback_keeps_wrapping_adds() {
        for first in [2976, 3088, 3200, 3312] {
            let (mut s, b, head, base) = fixture("", first);
            s.m.optimise(REQUIRED);
            let m = &mut s.m;
            assert_eq!(m.guard_march_rows(), 1);
            let Some(Term::CondBr(test, fast, cold)) = m.term(b) else {
                panic!()
            };
            let check = Check(m);
            let &Op::Cmp(pred::IULE, actual, limit) = check.op(test).unwrap() else {
                panic!()
            };
            assert_eq!(actual, base);
            let limit = check.k(limit).unwrap();
            assert_eq!(limit, RAW_BYTE_LIMIT - first - 64);
            let Some(Term::Br(join)) = m.term(fast) else {
                panic!()
            };
            assert!(matches!(m.term(cold), Some(Term::Br(t)) if t == join));
            assert_eq!(
                m.blocks[join].phis.len(),
                if first == 3312 { 19 } else { 23 }
            );
            assert!(matches!(m.term(join), Some(Term::Br(t)) if t == head));
            let phi = m.blocks[head].phis[0];
            let Op::Phi(inc) = &m.insts[phi as usize].op else {
                panic!()
            };
            assert!(inc.iter().any(|&(_, from)| from == join));
            assert!(inc.iter().all(|&(_, from)| from != b));
            for byte in [
                0,
                16,
                limit - 16,
                limit,
                limit + 16,
                RAW_BYTE_LIMIT,
                0x8000_0000,
                0xffff_f500,
                0xffff_fff0,
            ] {
                let arm = if byte <= limit { fast } else { cold };
                let mut addresses = Vec::new();
                for &i in &m.blocks[arm].body {
                    let Some((_, addr)) = check.raw(V::Inst(i), 15) else {
                        continue;
                    };
                    let (sum, cap) = if arm == cold {
                        check.min(addr).unwrap()
                    } else {
                        (addr, u32::MAX)
                    };
                    let &Op::Bin(Bin::Add, source, k) = check.op(sum).unwrap() else {
                        panic!()
                    };
                    assert_eq!(source, base);
                    addresses.push(byte.wrapping_add(check.k(k).unwrap()).min(cap));
                }
                let expected = [2384, first, first + 16, first + 32, first + 48, first + 64]
                    .map(|k| byte.wrapping_add(k).min(RAW_BYTE_LIMIT));
                assert_eq!(addresses, expected);
            }
            let serialized = m.write();
            assert_eq!(m.guard_march_rows(), 0);
            assert_eq!(m.write(), serialized);
        }
    }

    #[test]
    fn mismatched_rows_and_mutations_leave_the_module_unchanged() {
        for change in [
            "table",
            "slot",
            "root",
            "varying",
            "mask",
            "cross",
            "interleaved",
            "mutable",
            "offset",
        ] {
            let (mut s, _, _, _) = fixture(change, if change == "offset" { 3008 } else { 2976 });
            let before = s.m.write();
            assert_eq!(s.m.guard_march_rows(), 0, "{change}");
            assert_eq!(s.m.write(), before, "{change}");
        }
    }
}
