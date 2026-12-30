//! RDNA tiled light evaluation. These pixel programs read descriptors
//! from two fixed lists and walk a wave's light records. Keep the source and
//! mode in their own rules digest so a trial can reuse the rest of the cache.

use super::{
    Bin, Cast, Const, DEAD, FOLD, Module, Op, REUSE, ROOT_CBV_SPACE, SLOT_TABLES, Term, V,
    for_each_operand, pred,
};
use crate::emit::{self, by_hash, lower, shader::USER_DATA_SPACE};
use std::sync::OnceLock;

#[cfg(test)]
mod tests;

const STANDARD: u64 = 0x48e7_4d16_cbfa_45e3;
const SHEEN: u64 = 0x21e7_1a82_55a2_3fba;
const SKIN: u64 = 0xe3bc_c531_6b65_b7b0;
const HAIR: u64 = 0xa944_b2f7_3276_0372;
const TRANSLUCENCY: u64 = 0x1702_071f_810b_ed34;
const DIRECTIONAL_STANDARD: u64 = 0x1cd9_bc63_4417_a981;
const HEAP: u8 = 1;
const LIGHTS: u8 = 2;
const REQUIRED: u32 = DEAD | FOLD | REUSE;

fn parse(value: &str) -> u8 {
    match value.trim() {
        "1" => HEAP | LIGHTS,
        "2" => HEAP,
        "3" => LIGHTS,
        _ => 0,
    }
}

fn effective(mode: u8, amd: bool, rdna_after_two: bool, heap_first: bool) -> u8 {
    if !amd || !rdna_after_two {
        return 0;
    }
    if heap_first { mode } else { mode & !HEAP }
}

fn candidate(hash: u64) -> bool {
    matches!(
        hash,
        STANDARD | SHEEN | SKIN | HAIR | TRANSLUCENCY | DIRECTIONAL_STANDARD
    )
}

fn selected(hash: u64) -> u8 {
    if !cfg!(test) || !candidate(hash) {
        return 0;
    }
    static ASKED: OnceLock<u8> = OnceLock::new();
    let mode =
        *ASKED.get_or_init(|| parse(&std::env::var("VINT_NATIVE_TILED").unwrap_or_default()));
    // VINT_SHADER_TUNE adds optional passes only. These three base bits
    // come exclusively from the host's VINT_SHADER_OPT.
    if mode == 0 || emit::shader_opt() & REQUIRED != REQUIRED {
        return 0;
    }
    effective(
        mode,
        emit::host_is_amd_vendor(),
        lower::tiled_rdna(),
        lower::heap_first_lane(),
    )
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    let mode = selected(hash);
    if mode == 0 {
        return false;
    }
    f.u64(11);
    f.u8(mode);
    f.list(
        blake3::hash(include_bytes!("tiled.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

impl Module {
    pub(in crate::emit) fn tiled_lighting(&mut self, pixel: bool, passes: u32) {
        if !pixel {
            return;
        }
        let mode = selected(by_hash::current_hash());
        if mode == 0 {
            return;
        }
        // Match after ordinary folding. Defer deleting declarations until
        // the usual final cleanup, which also merges newly equal addresses,
        // handles and immutable reads under its existing dominance rules.
        self.optimise(passes & !DEAD);
        if mode & HEAP != 0 {
            self.tiled_heap_indices();
        }
        if mode & LIGHTS != 0 {
            self.tiled_light_indices();
        }
    }

    fn tiled_op(&self, v: V) -> Option<&Op> {
        let V::Inst(i) = v else { return None };
        Some(&self.insts[i as usize].op)
    }

    fn tiled_call(&self, v: V, name: &str, opcode: u64) -> Option<&[V]> {
        let Op::Call(f, args) = self.tiled_op(v)? else {
            return None;
        };
        let (op, rest) = args.split_first()?;
        (self.funcs[*f as usize].name == name && self.int_k(*op) == Some((32, opcode)))
            .then_some(rest)
    }

    fn tiled_binding(&self, h: V, slot: u32, space: u32, class: u32) -> bool {
        let Some(&[made, _]) = self.tiled_call(h, "dx.op.annotateHandle", 216) else {
            return false;
        };
        let Some(&[V::Const(bind), index, varying]) =
            self.tiled_call(made, "dx.op.createHandleFromBinding", 217)
        else {
            return false;
        };
        let Const::Aggregate(fields) = &self.consts[bind as usize].1 else {
            return false;
        };
        self.int_k(index) == Some((32, u64::from(slot)))
            && self.int_k(varying) == Some((1, 0))
            && fields.len() == 4
            && fields
                .iter()
                .zip([slot, slot, space, class])
                .all(|(&i, n)| {
                    self.int_k(V::Const(i))
                        .is_some_and(|(_, k)| k == u64::from(n))
                })
    }

    // Only UD[8] and UD[9], plus constant integer address arithmetic and
    // the translator's optional raw-offset clamp. Never follow a phi,
    // lane input, heap load, or even another table read as an address.
    fn tiled_address(&self, v: V, depth: u8) -> bool {
        if depth == 0 {
            return false;
        }
        if let Some(&[a, cap]) = self.tiled_call(v, "dx.op.binary.i32", 40) {
            return self.int_k(cap).is_some() && self.tiled_address(a, depth - 1);
        }
        match self.tiled_op(v) {
            Some(&Op::Bin(Bin::Add | Bin::And, a, k)) => {
                self.int_k(k).is_some() && self.tiled_address(a, depth - 1)
            }
            Some(&Op::Bin(Bin::LShr | Bin::Shl, a, k)) => {
                matches!(self.int_k(k), Some((32, 0..32))) && self.tiled_address(a, depth - 1)
            }
            Some(&Op::Extract(cb, 0 | 1)) => {
                matches!(self.tiled_call(cb, "dx.op.cbufferLoadLegacy.i32", 59),
                    Some(&[h, n]) if self.int_k(n) == Some((32, 2))
                        && self.tiled_binding(h, 0, USER_DATA_SPACE, 2))
            }
            _ => false,
        }
    }

    fn tiled_descriptor(&self, mut v: V) -> bool {
        // Buffer views may select the guest heap when the loaded slot
        // has its high bit set. Keep that select and the heap limit.
        if let Some(&Op::Select(test, heap, slot)) = self.tiled_op(v) {
            let Some(&Op::Cmp(pred::NE, high, zero)) = self.tiled_op(test) else {
                return false;
            };
            let Some(&Op::Bin(Bin::LShr, word, bit)) = self.tiled_op(high) else {
                return false;
            };
            if word != slot
                || self.int_k(bit) != Some((32, 31))
                || self.int_k(zero) != Some((32, 0))
                || self.int_k(heap).is_none()
            {
                return false;
            }
            v = slot;
        }
        let Some(&Op::Cast(Cast::Bitcast, bits)) = self.tiled_op(v) else {
            return false;
        };
        let Some(&Op::Extract(read, 0)) = self.tiled_op(bits) else {
            return false;
        };
        matches!(self.tiled_call(read, "dx.op.rawBufferLoad.f32", 139),
            Some(&[h, address, V::Const(offset), mask, align])
                if matches!(self.consts[offset as usize].1, Const::Undef)
                && self.int_k(mask) == Some((8, 1))
                && self.int_k(align) == Some((32, 4))
                && self.tiled_binding(h, u32::from(SLOT_TABLES), ROOT_CBV_SPACE, 0)
                && self.tiled_address(address, 8))
    }

    fn tiled_heap_indices(&mut self) -> usize {
        let mut uses = vec![0u8; self.insts.len()];
        let mut count = |v| {
            if let V::Inst(i) = v {
                let n = &mut uses[i as usize];
                *n = n.saturating_add(1);
            }
        };
        for b in &self.blocks {
            for &i in b.phis.iter().chain(&b.body) {
                for_each_operand(&self.insts[i as usize].op, &mut count);
            }
            if let Some(Term::CondBr(v, ..)) = b.term {
                count(v);
            }
        }
        let mut edits = Vec::new();
        for &i in self.blocks.iter().flat_map(|b| &b.body) {
            let Some(&[V::Inst(clamp), sampler, varying]) =
                self.tiled_call(V::Inst(i), "dx.op.createHandleFromHeap", 218)
            else {
                continue;
            };
            if self.int_k(sampler) != Some((1, 0))
                || self.int_k(varying) != Some((1, 0))
                || uses[clamp as usize] != 1
            {
                continue;
            }
            let Some(&[first, cap]) = self.tiled_call(V::Inst(clamp), "dx.op.binary.i32", 40)
            else {
                continue;
            };
            let Some(&[index]) = self.tiled_call(first, "dx.op.waveReadLaneFirst.i32", 118) else {
                continue;
            };
            if self.int_k(cap).is_some() && self.tiled_descriptor(index) {
                edits.push((clamp, index));
            }
        }
        // Only change the clamp's source. A separate use of a first-lane
        // result still sees the original active mask. Every participating
        // pixel, including a helper, reads the same immutable table dword.
        for &(clamp, index) in &edits {
            let Op::Call(_, args) = &mut self.insts[clamp as usize].op else {
                unreachable!()
            };
            args[1] = index;
        }
        edits.len()
    }

    // The inner loop removes the lowest set bit with xor. The lowering
    // can include two masks on the shift count, both by 31.
    fn tiled_light_bit(&self, mut v: V, mask: V) -> bool {
        let Some(&Op::Bin(Bin::Shl, one, shift)) = self.tiled_op(v) else {
            return false;
        };
        if self.int_k(one) != Some((32, 1)) {
            return false;
        }
        v = shift;
        for _ in 0..2 {
            let Some(&Op::Bin(Bin::And, a, k)) = self.tiled_op(v) else {
                break;
            };
            if self.int_k(k) != Some((32, 31)) {
                return false;
            }
            v = a;
        }
        self.tiled_call(v, "dx.op.unaryBits.i32", 32) == Some(&[mask][..])
    }

    fn tiled_recurrence(&self, seed: V, next: V, current: V) -> bool {
        match self.tiled_op(next) {
            Some(&Op::Bin(Bin::Add, x, one))
                if x == current && self.int_k(one) == Some((32, 1)) =>
            {
                matches!(self.tiled_call(seed, "dx.op.waveActiveOp.i32", 119),
                    Some(&[_, kind, sign]) if self.int_k(kind) == Some((8, 2))
                        && self.int_k(sign) == Some((8, 1)))
            }
            Some(&Op::Bin(Bin::Xor, a, b))
                if (a == current && self.tiled_light_bit(b, current))
                    || (b == current && self.tiled_light_bit(a, current)) =>
            {
                matches!(self.tiled_call(seed, "dx.op.waveActiveBit.i32", 120),
                    Some(&[_, kind]) if self.int_k(kind) == Some((8, 1)))
            }
            _ => false,
        }
    }

    // Both counters start with a wave reduction. Each next value depends
    // only on the current one, with one entry and one back edge. Inductively
    // all active lanes reaching this header together have the same value.
    // A helper already takes its own value, even with no active lanes left.
    // Only fold this select, never a separate use of the wave operation.
    fn tiled_light_indices(&mut self) -> usize {
        let tree = self.dominator_tree();
        let dominates = |head: usize, mut b: usize| {
            while b != head && b != 0 && b != usize::MAX {
                b = tree.idom[b];
            }
            b == head
        };
        let mut edits = Vec::new();
        for &b in &tree.order {
            let block = &self.blocks[b];
            if tree.preds[b].len() != 2 || block.phis.is_empty() {
                continue;
            }
            for &i in &block.body {
                let Op::Select(helper, own @ V::Inst(phi), first) = self.insts[i as usize].op
                else {
                    continue;
                };
                if !block.phis.contains(&phi)
                    || self.tiled_call(helper, "dx.op.isHelperLane.i1", 221) != Some(&[][..])
                    || self.tiled_call(first, "dx.op.waveReadLaneFirst.i32", 118)
                        != Some(&[own][..])
                {
                    continue;
                }
                let Op::Phi(edges) = &self.insts[phi as usize].op else {
                    continue;
                };
                let [mut seed, mut next] = edges[..] else {
                    continue;
                };
                if seed.1 == next.1
                    || !tree.preds[b].contains(&seed.1)
                    || !tree.preds[b].contains(&next.1)
                {
                    continue;
                }
                if dominates(b, seed.1) {
                    std::mem::swap(&mut seed, &mut next);
                }
                if !dominates(b, seed.1)
                    && dominates(b, next.1)
                    && self.tiled_recurrence(seed.0, next.0, V::Inst(i))
                {
                    edits.push((i, helper, own));
                }
            }
        }
        for &(i, helper, own) in &edits {
            // FOLD replaces all uses, including the back edge, then DEAD
            // removes unreferenced helper tests and first-lane reads.
            self.insts[i as usize].op = Op::Select(helper, own, own);
        }
        edits.len()
    }
}
