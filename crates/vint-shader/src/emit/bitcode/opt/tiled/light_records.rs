//! Optional companion for the three tiled material pixel shaders. The caller
//! supplies the decoded light SRV and record count in unused PS b0.zw of
//! row 2. This translation must never occupy the ordinary program's key.
use super::{
    Bin, Cast, DEAD, Effect, FxHashMap, Module, Op, ROOT_CBV_SPACE, SLOT_SHIFTS, Term, V, effect,
    for_each_operand, map_operands, pred, rows::Check,
};
use crate::emit::{by_hash, shader::RAW_BYTE_LIMIT};
use std::cell::Cell;

thread_local! {
    static REQUEST: Cell<Option<(u64, bool)>> = const { Cell::new(None) };
}

/// Run one uncached translation. Return its result only when exactly one
/// matching pixel program consumed the companion interface on this thread.
pub fn with_light_records<R>(hash: u64, translate: impl FnOnce() -> R) -> Option<R> {
    if !matches!(
        hash,
        0x48e7_4d16_cbfa_45e3 | 0x21e7_1a82_55a2_3fba | 0xe3bc_c531_6b65_b7b0
    ) || REQUEST.get().is_some()
    {
        return None;
    }
    struct Scope;
    impl Drop for Scope {
        fn drop(&mut self) {
            REQUEST.set(None);
        }
    }
    let _scope = Scope;
    REQUEST.set(Some((hash, false)));
    let result = translate();
    (REQUEST.get() == Some((hash, true))).then_some(result)
}

impl Module {
    fn decode_lights(&mut self) -> bool {
        let Some(basis) = Check(self).light_plan() else {
            return false;
        };
        self.replace_basis(basis);
        true
    }

    pub(in crate::emit) fn light_records(&mut self, pixel: bool, passes: u32) {
        let Some((hash, matched)) = REQUEST.get() else {
            return;
        };
        let success = !matched
            && hash != 0
            && pixel
            && passes & DEAD != 0
            && hash == by_hash::current_hash()
            && self.decode_lights();
        REQUEST.set(Some((if success { hash } else { 0 }, success)));
    }
}

struct Basis {
    block: usize,
    index: V,
    user: V,
    raw_handle: V,
    // B.xyz, half0; A.xyz, half1; C.xyz. The original +24 dword remains
    // available to the independent per-lane tests of its upper bits.
    outputs: [V; 11],
}

impl Check<'_> {
    fn light_plan(&self) -> Option<Basis> {
        // The vertex user words live in a different root parameter. Require
        // just one pixel cbuffer row and no pre-existing reads of its zw.
        let insts = || {
            self.0
                .blocks
                .iter()
                .flat_map(|b| b.phis.iter().chain(&b.body))
        };
        let mut words = insts().filter_map(|&i| {
            let v = V::Inst(i);
            self.call(v, "dx.op.cbufferLoadLegacy.i32", 59).map(|_| v)
        });
        let user = words.next()?;
        if words.next().is_some() {
            return None;
        }
        for &i in insts() {
            let op = self.op(V::Inst(i))?;
            if !matches!(*op, Op::Extract(_, 0 | 1)) {
                let mut taken = false;
                for_each_operand(op, |v| taken |= v == user);
                if taken {
                    return None;
                }
            }
        }
        let mut runs = (0..self.0.blocks.len()).filter_map(|b| self.light_basis(b, user));
        let basis = runs.next()?;
        runs.next().is_none().then_some(basis)
    }

    fn light_bits(&self, value: V) -> Option<V> {
        match *self.op(value)? {
            Op::Cast(Cast::Bitcast, bits) => Some(bits),
            _ => None,
        }
    }

    fn light_pair(&self, value: V, kind: Bin) -> Option<(V, V)> {
        let &Op::Bin(op, x, y) = self.op(value)? else {
            return None;
        };
        (op == kind).then_some((x, y))
    }

    fn light_first(&self, value: V) -> Option<V> {
        let &[source] = self.call(value, "dx.op.waveReadLaneFirst.i32", 118)? else {
            return None;
        };
        Some(source)
    }

    // Verify the actual handle and the offset decoder independently. A
    // matching raw address without the A[27] binding is not sufficient.
    pub(super) fn light_binding(&self, handle: V, bias: V) -> Option<()> {
        let &Op::Select(shared, inline, ordinary) = self.op(bias)? else {
            return None;
        };
        let word = self.bin(inline, Bin::Shl, 4)?;
        let &Op::Cmp(pred::NE, high, zero) = self.op(shared)? else {
            return None;
        };
        if self.k(zero)? != 0
            || self.bin(high, Bin::LShr, 31)? != word
            || self.table_word(self.light_bits(word)?, 2, 48)? != (0, 27 * 32)
        {
            return None;
        }
        let id = self.annotated(handle, &[11, 0])?;
        let &[index, sampler, varying] = self.call(id, "dx.op.createHandleFromHeap", 218)? else {
            return None;
        };
        let (slot, limit) = self.min(index)?;
        let &Op::Select(test, direct, other) = self.op(self.light_first(slot).unwrap_or(slot))?
        else {
            return None;
        };
        if self.0.int_k(sampler) != Some((1, 0))
            || self.0.int_k(varying) != Some((1, 0))
            || limit != 999_999
            || test != shared
            || self.k(direct)? != 606_783
            || other != word
        {
            return None;
        }
        let &Op::Extract(raw, 0) = self.op(self.light_bits(ordinary)?)? else {
            return None;
        };
        let (shifts, at) = self.raw(raw, 1)?;
        self.root(shifts, &[11, 0], u32::from(SLOT_SHIFTS), ROOT_CBV_SPACE, 0)?;
        let bounded = self.bin(self.unclamped(at)?, Bin::Shl, 2)?;
        (self.min(bounded)? == (word, 2_097_151)).then_some(())
    }

    // Match one half of exactly the five packed dwords. Require the
    // original independent carry correction and raw UMin on every load.
    fn light_half(&self, value: V) -> Option<(usize, V, V, V)> {
        let &[input] = self.call(value, "dx.op.legacyF16ToF32", 131)? else {
            return None;
        };
        let part = self.bin(input, Bin::And, 65535)?;
        let high = self.bin(part, Bin::LShr, 16);
        let &Op::Extract(raw, 0) = self.op(self.light_bits(high.unwrap_or(part))?)? else {
            return None;
        };
        let (handle, address) = self.raw(raw, 1)?;
        let (guard, RAW_BYTE_LIMIT) = self.min(address)? else {
            return None;
        };
        let &Op::Select(carry, local, sum) = self.op(guard)? else {
            return None;
        };
        let (offset, bias) = self.light_pair(sum, Bin::Add)?;
        let &Op::Cmp(pred::IULT, left, right) = self.op(carry)? else {
            return None;
        };
        if (left, right, offset) != (sum, bias, local) {
            return None;
        }
        let (base, n) = self.light_pair(local, Bin::Add)?;
        let (row, offset) = if let Some(row) = self.bin(base, Bin::Add, 32) {
            (row, 32u32.checked_add(self.k(n)?)?)
        } else {
            (base, self.k(n)?)
        };
        let index = self.bin(row, Bin::Shl, 9)?;
        let slot = match (offset, high.is_some()) {
            (20, false) => 0,
            (20, true) => 1,
            (24, false) => 2,
            (32, false) => 3,
            (32, true) => 4,
            (36, false) => 5,
            (44, false) => 6,
            (44, true) => 7,
            _ => return None,
        };
        Some((slot, index, handle, bias))
    }

    fn light_product(&self, value: V) -> Option<(V, V)> {
        let &Op::Select(guard, zero, product) = self.op(value)? else {
            return None;
        };
        if self.0.float_bits(zero)? != 0 {
            return None;
        }
        let (x, y) = self.light_pair(product, Bin::Mul)?;
        let check = |cmp| match *self.op(cmp)? {
            Op::Cmp(pred::OEQ, input, z) if z == zero => Some(input),
            _ => None,
        };
        let pair = if let Some((a, b)) = self.light_pair(guard, Bin::Or) {
            (check(a)?, check(b)?)
        } else {
            // lower::legacy_mul on RDNA also spells the zero test as
            // min(abs(x),abs(y)) == +0. One NaN leaves the other magnitude,
            // two NaNs compare false. The original rounded product and the
            // explicit +0 arm must still be present.
            let &[a, b] = self.call(check(guard)?, "dx.op.binary.f32", 36)? else {
                return None;
            };
            let abs = |v| match self.call(v, "dx.op.unary.f32", 6)? {
                &[x] => Some(x),
                _ => None,
            };
            (abs(a)?, abs(b)?)
        };
        (pair == (x, y) || pair == (y, x)).then_some((x, y))
    }

    fn light_normal(&self, scale: V, axis: &[V]) -> Option<()> {
        let &[len] = self.call(scale, "dx.op.unary.f32", 25)? else {
            return None;
        };
        let (zz, xy) = self.light_pair(len, Bin::Add)?;
        let (yy, xx) = self.light_pair(xy, Bin::Add)?;
        for (square, &component) in [xx, yy, zz].into_iter().zip(axis) {
            if self.light_pair(square, Bin::Mul)? != (component, component) {
                return None;
            }
        }
        Some(())
    }

    fn light_cross(&self, term: V, values: &[Option<V>; 11]) -> Option<(usize, usize)> {
        let (a, b) = self.light_product(term)?;
        let left = self.light_bits(a)?;
        let right = self.light_bits(b)?;
        Some((
            values[4..7].iter().position(|&v| v == Some(left))?,
            values[..3].iter().position(|&v| v == Some(right))?,
        ))
    }

    fn light_outputs(&self, inputs: [V; 8], lanes: &[(V, V)]) -> Option<[V; 11]> {
        let mut values = [None; 11];
        let mut crosses = Vec::new();
        for &(output, value) in lanes {
            let slot = if value == inputs[6] {
                3
            } else if value == inputs[7] {
                7
            } else if let Some((x, scale)) = self.light_product(value) {
                let n = inputs[..6].iter().position(|&v| v == x)?;
                let start = n / 3 * 3;
                self.light_normal(scale, &inputs[start..start + 3])?;
                n + n / 3
            } else {
                crosses.push((output, self.light_pair(value, Bin::Sub)?));
                continue;
            };
            if values[slot].replace(output).is_some() {
                return None;
            }
        }
        for (output, (p, q)) in crosses {
            let (z, y) = self.light_cross(p, &values)?;
            if z != (y + 1) % 3
                || self.light_cross(q, &values)? != (y, z)
                || values[8 + (z + 1) % 3].replace(output).is_some()
            {
                return None;
            }
        }
        values
            .iter()
            .all(Option::is_some)
            .then(|| values.map(Option::unwrap))
    }

    fn light_basis(&self, block: usize, user: V) -> Option<Basis> {
        let body = &self.0.blocks[block].body;
        let mut inputs = [None; 8];
        let mut source = None;
        let mut lanes = Vec::new();
        for &i in body {
            let v = V::Inst(i);
            match self.op(v)? {
                Op::Call(f, _) if self.0.funcs[*f as usize].name == "dx.op.legacyF16ToF32" => {
                    let (n, index, handle, bias) = self.light_half(v)?;
                    let binding = (index, handle, bias);
                    if inputs[n].replace(v).is_some() || *source.get_or_insert(binding) != binding {
                        return None;
                    }
                }
                &Op::Select(helper, own, first) if self.light_first(first).is_some() => {
                    if !self.call(helper, "dx.op.isHelperLane.i1", 221)?.is_empty()
                        || self.light_first(first)? != own
                    {
                        return None;
                    }
                    lanes.push((v, self.light_bits(own)?));
                }
                Op::Call(f, _) if effect(&self.0.funcs[*f as usize]) == Effect::Writes => {
                    return None;
                }
                Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => return None,
                _ => {}
            }
        }
        if inputs.contains(&None) || lanes.len() != 11 {
            return None;
        }
        let (index, raw_handle, bias) = source?;
        self.light_binding(raw_handle, bias)?;
        // Both the index and the root words must already dominate the split.
        let (low, word) = self.light_pair(index, Bin::Add)?;
        self.call(low, "dx.op.unaryBits.i32", 32)?;
        self.bin(word, Bin::Shl, 5)?;
        if body.iter().any(|&i| [index, user].contains(&V::Inst(i))) {
            return None;
        }
        let outputs = self.light_outputs(inputs.map(Option::unwrap), &lanes)?;
        Some(Basis {
            block,
            index,
            user,
            raw_handle,
            outputs,
        })
    }
}

impl Module {
    // The matching block is straight-line, with no discard or write. All
    // eleven broadcasts therefore see the same active mask. Compute that
    // mask's first light index once. Active lanes take the same branch and
    // see the first lane's basis even if their own indices differ. Helpers
    // use their own index and retain their own values on both branches.
    fn replace_basis(&mut self, basis: Basis) {
        let Basis {
            block,
            index,
            user,
            raw_handle,
            outputs,
        } = basis;
        let fast = self.new_block();
        let cold = self.new_block();
        let join = self.new_block();
        let body = std::mem::take(&mut self.blocks[block].body);
        self.blocks[join].term = self.blocks[block].term.take();
        for &next in self.successors(join).iter() {
            for &i in &self.blocks[next].phis {
                let Op::Phi(edges) = &mut self.insts[i as usize].op else {
                    unreachable!()
                };
                for (_, b) in edges {
                    if *b == block {
                        *b = join;
                    }
                }
            }
        }
        let helper_code = self.i32(221);
        let first_code = self.i32(118);
        let helper = self.call(
            block,
            V::Func(self.func_ids["dx.op.isHelperLane.i1"]),
            vec![helper_code],
        );
        let first = self.call(
            block,
            V::Func(self.func_ids["dx.op.waveReadLaneFirst.i32"]),
            vec![first_code, index],
        );
        let light = self.select(block, helper, index, first);
        let count = self.extract(block, user, 3);
        let valid = self.cmp(block, pred::IULT, light, count);
        self.terminate(block, Term::CondBr(valid, fast, cold));
        self.terminate(fast, Term::Br(join));
        self.terminate(cold, Term::Br(join));

        // Clone just the original dependency slice into the cold arm, in
        // original order. Values outside this block already dominate it.
        let mut needed = vec![false; self.insts.len()];
        let mark = |needed: &mut [bool], v| {
            if let V::Inst(i) = v {
                needed[i as usize] = true;
            }
        };
        for output in outputs {
            mark(&mut needed, output);
        }
        for &i in body.iter().rev() {
            if needed[i as usize] {
                for_each_operand(&self.insts[i as usize].op, |v| mark(&mut needed, v));
            }
        }
        let mut remap = FxHashMap::default();
        for &i in &body {
            if needed[i as usize] {
                let mut inst = self.insts[i as usize].clone();
                map_operands(&mut inst.op, |v| remap.get(&v).copied().unwrap_or(v));
                remap.insert(V::Inst(i), self.push(cold, inst.ty, inst.op));
            }
        }

        // Never form the sidecar handle on an out-of-range light. The host
        // bounds the count by both the source extent and the SRV allocation.
        let slot = self.extract(fast, user, 2);
        let code = self.i32(218);
        let no = self.bool(false);
        let heap = self.call(
            fast,
            V::Func(self.func_ids["dx.op.createHandleFromHeap"]),
            vec![code, slot, no, no],
        );
        let Op::Call(annotate, mut args) = self.insts[inst_id(raw_handle)].op.clone() else {
            unreachable!()
        };
        args[1] = heap;
        let srv = self.call(fast, V::Func(annotate), args);
        let width = self.i32(48);
        let base = self.bin(fast, Bin::Mul, light, width);
        let i32t = self.int(32);
        let undef = self.undef(i32t);
        let code = self.i32(139);
        let align = self.i32(4);
        for (row, chunk) in outputs.chunks(4).enumerate() {
            let offset = self.i32(16 * row as u32);
            let addr = self.bin(fast, Bin::Add, base, offset);
            let mask = self.i8((1 << chunk.len()) - 1);
            let raw = self.call(
                fast,
                V::Func(self.func_ids["dx.op.rawBufferLoad.f32"]),
                vec![code, srv, addr, undef, mask, align],
            );
            for (component, &out) in chunk.iter().enumerate() {
                let scalar = self.extract(fast, raw, component as u32);
                let value = self.cast(fast, Cast::Bitcast, scalar, i32t);
                let i = inst_id(out);
                self.insts[i].op = Op::Phi(vec![(value, fast), (remap[&out], cold)]);
                self.blocks[join].phis.push(i as u32);
            }
        }
        self.blocks[join].body = body
            .into_iter()
            .filter(|&i| !outputs.contains(&V::Inst(i)))
            .collect();
        // DEAD already ran. Retain any original intermediates used by
        // unrelated code (notably flag tests), pruning this slice only.
        let mut uses = Check(self).uses();
        let mut kept = std::mem::take(&mut self.blocks[join].body);
        kept.reverse();
        kept.retain(|&i| {
            if !needed[i as usize] || uses[i as usize] != 0 {
                return true;
            }
            for_each_operand(&self.insts[i as usize].op, |v| {
                if let V::Inst(k) = v {
                    let n = &mut uses[k as usize];
                    if *n != u8::MAX {
                        *n -= 1;
                    }
                }
            });
            false
        });
        kept.reverse();
        self.blocks[join].body = kept;
    }
}

fn inst_id(v: V) -> usize {
    let V::Inst(i) = v else { unreachable!() };
    i as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{
        bitcode::Attr,
        shader::{SLOT_TABLES, Shader},
    };

    fn bounded(s: &mut Shader, b: usize, value: V, cap: u32) -> V {
        let cap = s.m.i32(cap);
        s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[value, cap])
    }

    fn word(s: &mut Shader, b: usize, handle: V, at: V) -> V {
        let args = [handle, at, s.m.undef(s.t.i32), s.m.i8(1), s.m.i32(4)];
        let raw = s.op(
            b,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &args,
        );
        let value = s.m.extract(b, raw, 0);
        s.m.cast(b, Cast::Bitcast, value, s.t.i32)
    }

    fn product(s: &mut Shader, b: usize, x: V, y: V, change: &str) -> V {
        let z = s.m.f32(0);
        let p = s.m.bin(b, Bin::Mul, x, y);
        if matches!(
            change,
            "compact" | "maximum" | "missing abs" | "other value"
        ) {
            let a = s.op(b, "unary.f32", Attr::ReadNone, s.t.f32, 6, &[x]);
            let d = s.op(b, "unary.f32", Attr::ReadNone, s.t.f32, 6, &[y]);
            let d = match change {
                "missing abs" => y,
                "other value" => a,
                _ => d,
            };
            let code = if change == "maximum" { 35 } else { 36 };
            let least = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, code, &[a, d]);
            let guard = s.m.cmp(b, pred::OEQ, least, z);
            return s.m.select(b, guard, z, p);
        }
        let a = s.m.cmp(b, pred::OEQ, x, z);
        let bzero = s.m.cmp(b, pred::OEQ, y, z);
        let guard = s.m.bin(b, Bin::Or, a, bzero);
        s.m.select(b, guard, z, p)
    }

    fn broadcast(s: &mut Shader, b: usize, helper: V, x: V) -> V {
        let own = s.m.cast(b, Cast::Bitcast, x, s.t.i32);
        let first = s.op(
            b,
            "waveReadLaneFirst.i32",
            Attr::NoUnwind,
            s.t.i32,
            118,
            &[own],
        );
        s.m.select(b, helper, own, first)
    }

    fn fixture(change: &str) -> (Module, usize, V, V) {
        let mut s = Shader::new(true);
        let e = s.entry;
        let b = s.m.new_block();
        let end = s.m.new_block();
        let zero = s.m.i32(0);
        let no = s.m.bool(false);
        let cbv = s.m.i8(2);
        let bind = s.m.aggregate(s.t.bind, &[zero, zero, zero, cbv]);
        let cb = s.op(
            e,
            "createHandleFromBinding",
            Attr::ReadNone,
            s.t.handle,
            217,
            &[bind, zero, no],
        );
        let cb = s.annotate(e, cb, 13, 48);
        let two = s.m.i32(2);
        let words = s.op(
            e,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            s.t.cbuf_ret,
            59,
            &[cb, two],
        );
        let table = s.m.extract(e, words, u32::from(change == "table"));
        if change == "reserved" {
            s.m.extract(e, words, 2);
        }
        let offset = s.m.i32(if change == "entry" { 28 * 32 } else { 27 * 32 });
        let addr = s.m.bin(e, Bin::Add, table, offset);
        let five = s.m.i32(5);
        let entry = s.m.bin(e, Bin::LShr, addr, five);
        let at = s.m.bin(e, Bin::Shl, entry, two);
        let t = s.root_srv_handle(SLOT_TABLES);
        let desc = word(&mut s, e, t, at);
        let sign = s.m.i32(31);
        let high = s.m.bin(e, Bin::LShr, desc, sign);
        let shared = s.m.cmp(e, pred::NE, high, zero);
        let shared_slot = s.m.i32(606_783);
        let mut slot = s.m.select(e, shared, shared_slot, desc);
        if change == "broadcast slot" {
            slot = s.op(
                e,
                "waveReadLaneFirst.i32",
                Attr::NoUnwind,
                s.t.i32,
                118,
                &[slot],
            );
        }
        let slot = bounded(&mut s, e, slot, 999_999);
        let varying = s.m.bool(change == "varying");
        let handle = s.op(
            e,
            "createHandleFromHeap",
            Attr::ReadNone,
            s.t.handle,
            218,
            &[slot, no, varying],
        );
        let handle = s.annotate(e, handle, 11, 0);
        let k = bounded(&mut s, e, desc, 2_097_151);
        let addr = s.m.bin(e, Bin::Shl, k, two);
        let t = s.root_srv_handle(if change == "shift" {
            SLOT_TABLES
        } else {
            SLOT_SHIFTS
        });
        let shift = word(&mut s, e, t, addr);
        let four = s.m.i32(4);
        let direct = s.m.bin(e, Bin::Shl, desc, four);
        let bias = s.m.select(e, shared, direct, shift);
        let mask = s.m.extract(e, words, 1);
        let bit = s.op(e, "unaryBits.i32", Attr::ReadNone, s.t.i32, 32, &[mask]);
        let group = s.m.bin(e, Bin::Shl, mask, five);
        let index = s.m.bin(e, Bin::Add, bit, group);
        let nine = s.m.i32(if change == "stride" { 8 } else { 9 });
        let base = s.m.bin(e, Bin::Shl, index, nine);
        s.m.terminate(e, Term::Br(b));
        let packed = [20, 24, 32, 36, 44].map(|offset| {
            let n = s.m.i32(offset);
            let local = s.m.bin(b, Bin::Add, base, n);
            let sum = s.m.bin(b, Bin::Add, local, bias);
            let check = s.m.cmp(
                b,
                pred::IULT,
                sum,
                if change == "carry" { zero } else { bias },
            );
            let address = s.m.select(b, check, local, sum);
            // Shader::op adds the normal byte cap for raw loads.
            let address = if change == "bounds" {
                bounded(&mut s, b, address, RAW_BYTE_LIMIT - 4)
            } else {
                address
            };
            word(&mut s, b, handle, address)
        });
        let mask = s.m.i32(65535);
        let shift = s.m.i32(16);
        let halves = [0, 1, 2, 4, 5, 6, 8, 9].map(|i: usize| {
            let x = packed[i / 2];
            let x = if i % 2 != 0 {
                s.m.bin(b, Bin::LShr, x, shift)
            } else {
                x
            };
            let x = s.m.bin(b, Bin::And, x, mask);
            s.op(b, "legacyF16ToF32", Attr::ReadNone, s.t.f32, 131, &[x])
        });
        let helper = s.op(b, "isHelperLane.i1", Attr::ReadOnly, s.t.i1, 221, &[]);
        let axes = [0usize, 3].map(|start| {
            let axis = [halves[start], halves[start + 1], halves[start + 2]];
            let [x, y, z] = axis.map(|x| s.m.bin(b, Bin::Mul, x, x));
            let xy =
                s.m.bin(b, Bin::Add, y, if change == "length" { z } else { x });
            let len = s.m.bin(b, Bin::Add, z, xy);
            let scale = s.op(b, "unary.f32", Attr::ReadNone, s.t.f32, 25, &[len]);
            axis.map(|x| {
                let unit = product(&mut s, b, x, scale, change);
                let bits = broadcast(&mut s, b, helper, unit);
                s.m.cast(b, Cast::Bitcast, bits, s.t.f32)
            })
        });
        let cross = [0usize, 1, 2].map(|j| {
            let y = (j + 1) % 3;
            let z = (j + 2) % 3;
            let p = product(&mut s, b, axes[1][z], axes[0][y], change);
            let q = product(&mut s, b, axes[1][y], axes[0][z], change);
            let d =
                s.m.bin(b, Bin::Sub, p, if change == "cross" { p } else { q });
            broadcast(&mut s, b, helper, d)
        });
        let hi = broadcast(&mut s, b, helper, halves[7]);
        broadcast(
            &mut s,
            b,
            if change == "helper" { no } else { helper },
            halves[6],
        );
        let flags = s.m.bin(b, Bin::And, packed[1], sign);
        s.m.terminate(b, Term::Br(end));
        let result = s.m.phi(end, s.t.i32);
        s.m.set_phi(result, vec![(cross[0], b)]);
        s.m.terminate(end, Term::Ret);
        (s.m, b, hi, flags)
    }

    #[test]
    fn only_the_requested_companion_gets_light_records() {
        let hash = 0x48e7_4d16_cbfa_45e3;
        let _scope = by_hash::enter_hash(hash);
        let (mut m, _, _, _) = fixture("");
        m.light_records(true, DEAD);
        assert_eq!(m.blocks.len(), 3);
        assert!(with_light_records(hash ^ 1, || panic!("unsupported")).is_none());
        assert!(with_light_records(hash, || m.light_records(false, DEAD)).is_none());
        assert!(with_light_records(hash, || m.light_records(true, 0)).is_none());
        assert!(
            with_light_records(hash, || {
                assert!(with_light_records(hash, || panic!("nested")).is_none());
                m.light_records(true, DEAD);
            })
            .is_some()
        );
        assert_eq!(m.blocks.len(), 6);
        assert_eq!(REQUEST.get(), None);
    }

    #[test]
    fn malformed_input_retains_the_original_program() {
        for case in [
            "table",
            "reserved",
            "entry",
            "varying",
            "shift",
            "stride",
            "carry",
            "bounds",
            "length",
            "cross",
            "helper",
            "maximum",
            "missing abs",
            "other value",
        ] {
            let (mut m, _, _, _) = fixture(case);
            let before = m.insts.len();
            assert!(!m.decode_lights(), "{case}");
            assert_eq!((m.blocks.len(), m.insts.len()), (3, before));
        }
    }

    #[test]
    fn cold_wave_and_per_lane_flags_survive_the_join() {
        for mode in ["", "broadcast slot", "compact"] {
            let (mut m, block, hi, flags) = fixture(mode);
            let basis = Check(&m).light_plan().expect("verified basis");
            assert_eq!(basis.outputs[7], hi);
            assert!(m.decode_lights());
            let c = Check(&m);
            let Some(Term::CondBr(check, fast, cold)) = m.blocks[block].term else {
                panic!()
            };
            let &Op::Cmp(pred::IULT, which, count) = c.op(check).unwrap() else {
                panic!()
            };
            assert!(matches!(c.op(count), Some(&Op::Extract(user, 3)) if user == basis.user));
            let &Op::Select(helper, own, first) = c.op(which).unwrap() else {
                panic!()
            };
            assert!(c.call(helper, "dx.op.isHelperLane.i1", 221).is_some());
            assert_eq!(
                (own, c.light_first(first)),
                (basis.index, Some(basis.index))
            );
            let Some(Term::Br(join)) = m.blocks[fast].term else {
                panic!()
            };
            let calls = |b: usize, name: &str| {
                m.blocks[b].body.iter().filter(|&&i|
                matches!(m.insts[i as usize].op, Op::Call(f, _) if m.funcs[f as usize].name == name)).count()
            };
            assert_eq!(calls(fast, "dx.op.rawBufferLoad.f32"), 3);
            assert_eq!(calls(fast, "dx.op.legacyF16ToF32"), 0);
            assert_eq!(calls(cold, "dx.op.legacyF16ToF32"), 8);
            assert_eq!(calls(cold, "dx.op.waveReadLaneFirst.i32"), 11);
            assert_eq!(calls(join, "dx.op.legacyF16ToF32"), 0);
            assert_eq!(calls(join, "dx.op.rawBufferLoad.f32"), 1);
            assert!(m.blocks[join].body.contains(&(inst_id(flags) as u32)));
            assert_eq!(m.blocks[join].phis.len(), 11);
            assert!(matches!(&m.insts[m.blocks[2].phis[0] as usize].op,
                Op::Phi(edges) if edges == &[(basis.outputs[8], join)]));
        }
    }
}
