//! Shared structural checks for guarded mesh and march loads. These passes
//! run after DEAD. Inspect retained instructions and their operands only.

use super::{Bin, Const, Module, Op, ROOT_CBV_SPACE, SLOT_TABLES, Term, V, for_each_operand, pred};
use crate::emit::{
    by_hash,
    shader::{RAW_BYTE_LIMIT, USER_DATA_SPACE},
};
use std::ops::Range;

pub(super) fn feed(f: &mut by_hash::Feed) {
    f.list(
        blake3::hash(include_bytes!("rows.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
}

pub(super) struct Check<'a>(pub(super) &'a Module);

impl Check<'_> {
    pub(super) fn op(&self, v: V) -> Option<&Op> {
        let V::Inst(i) = v else { return None };
        Some(&self.0.insts[i as usize].op)
    }

    pub(super) fn k(&self, v: V) -> Option<u32> {
        let (32, n) = self.0.int_k(v)? else {
            return None;
        };
        Some(n as u32)
    }

    pub(super) fn fields(&self, v: V, values: &[u32]) -> bool {
        let V::Const(index) = v else { return false };
        let Const::Aggregate(fields) = &self.0.consts[index as usize].1 else {
            return false;
        };
        fields.len() == values.len()
            && fields.iter().zip(values).all(|(&c, &value)| {
                self.0
                    .int_k(V::Const(c))
                    .is_some_and(|(_, n)| n == u64::from(value))
            })
    }

    pub(super) fn call(&self, v: V, name: &str, code: u32) -> Option<&[V]> {
        let Op::Call(f, args) = self.op(v)? else {
            return None;
        };
        let (&op, args) = args.split_first()?;
        (self.0.funcs[*f as usize].name == name && self.k(op)? == code).then_some(args)
    }

    pub(super) fn annotated(&self, v: V, props: &[u32]) -> Option<V> {
        let &[id, attr] = self.call(v, "dx.op.annotateHandle", 216)? else {
            return None;
        };
        self.fields(attr, props).then_some(id)
    }

    pub(super) fn root(&self, v: V, props: &[u32], slot: u32, space: u32, kind: u32) -> Option<()> {
        let id = self.annotated(v, props)?;
        let &[bind, idx, flag] = self.call(id, "dx.op.createHandleFromBinding", 217)? else {
            return None;
        };
        (self.k(idx)? == slot
            && self.0.int_k(flag) == Some((1, 0))
            && self.fields(bind, &[slot, slot, space, kind]))
        .then_some(())
    }

    pub(super) fn bin(&self, v: V, kind: Bin, literal: u32) -> Option<V> {
        let &Op::Bin(op, input, other) = self.op(v)? else {
            return None;
        };
        (kind == op && self.k(other)? == literal).then_some(input)
    }

    pub(super) fn min(&self, v: V) -> Option<(V, u32)> {
        let &[a, b] = self.call(v, "dx.op.binary.i32", 40)? else {
            return None;
        };
        Some((a, self.k(b)?))
    }

    pub(super) fn raw(&self, v: V, expected_mask: u64) -> Option<(V, V)> {
        let &[handle, address, V::Const(offset), mask, align] =
            self.call(v, "dx.op.rawBufferLoad.f32", 139)?
        else {
            return None;
        };
        (self.k(align)? == 4
            && self.0.int_k(mask) == Some((8, expected_mask))
            && matches!(self.0.consts[offset as usize].1, Const::Undef))
        .then_some((handle, address))
    }

    // A table address or a shift index sometimes needs no explicit
    // clamp. Retain any clamp and demand its original unsigned limit.
    pub(super) fn unclamped(&self, addr: V) -> Option<V> {
        match self.min(addr) {
            Some((bytes, RAW_BYTE_LIMIT)) => Some(bytes),
            Some(_) => None,
            None => Some(addr),
        }
    }

    pub(super) fn table_word(&self, value: V, row: u32, bytes: u32) -> Option<(u32, u32)> {
        let &Op::Extract(load, 0) = self.op(value)? else {
            return None;
        };
        let (table, addr) = self.raw(load, 1)?;
        self.root(table, &[11, 0], u32::from(SLOT_TABLES), ROOT_CBV_SPACE, 0)?;
        let index = self.bin(self.unclamped(addr)?, Bin::Shl, 2)?;
        let entry = self.bin(index, Bin::LShr, 5)?;
        let &Op::Bin(Bin::Add, start, offset) = self.op(entry)? else {
            return None;
        };
        let &Op::Extract(user, lane @ 0..=1) = self.op(start)? else {
            return None;
        };
        let &[handle, r] = self.call(user, "dx.op.cbufferLoadLegacy.i32", 59)? else {
            return None;
        };
        if self.k(r)? != row {
            return None;
        }
        self.root(handle, &[13, bytes], 0, USER_DATA_SPACE, 2)?;
        Some((lane, self.k(offset)?))
    }

    // Both programs choose a shared heap slot for an inline offset.
    // The ordinary descriptor and heap bounds remain unmodified.
    pub(super) fn descriptor(&self, base: V, handle: V) -> Option<(V, V)> {
        let &Op::Select(shared, shifted, ordinary) = self.op(base)? else {
            return None;
        };
        let word = self.bin(shifted, Bin::Shl, 4)?;
        let &Op::Cmp(pred::NE, high, z) = self.op(shared)? else {
            return None;
        };
        if self.k(z)? != 0 || self.bin(high, Bin::LShr, 31)? != word {
            return None;
        }
        let id = self.annotated(handle, &[11, 0])?;
        let &[index, sampler, varying] = self.call(id, "dx.op.createHandleFromHeap", 218)? else {
            return None;
        };
        let (slot, _) = self.min(index)?;
        let &Op::Select(cond, direct, plain) = self.op(slot)? else {
            return None;
        };
        if self.0.int_k(sampler) != Some((1, 0))
            || self.0.int_k(varying) != Some((1, 0))
            || self.k(direct).is_none()
            || cond != shared
            || word != plain
        {
            return None;
        }
        Some((word, ordinary))
    }

    pub(super) fn uses(&self) -> Vec<u8> {
        let mut uses = vec![0u8; self.0.insts.len()];
        let mut count = |v| {
            if let V::Inst(i) = v {
                let n = &mut uses[i as usize];
                *n = n.saturating_add(1);
            }
        };
        for block in &self.0.blocks {
            for &i in block.phis.iter().chain(&block.body) {
                for_each_operand(&self.0.insts[i as usize].op, &mut count);
            }
            if let Some(Term::CondBr(c, ..)) = block.term {
                count(c);
            }
        }
        uses
    }
}

pub(super) struct Arms {
    pub(super) fast: usize,
    pub(super) cold: usize,
    pub(super) join: usize,
    pub(super) body: Vec<u32>,
}

impl Module {
    // Split only the pre-checked region. All original outgoing edges,
    // including loop backedges, leave the continuation. No load can execute
    // before the original path to this region has been taken.
    pub(super) fn row_arms(
        &mut self,
        block: usize,
        region: Range<usize>,
        base: V,
        max_offset: u32,
        check_alignment: bool,
    ) -> Arms {
        let fast = self.new_block();
        let cold = self.new_block();
        let join = self.new_block();
        self.blocks[join].body = self.blocks[block].body.split_off(region.end);
        let body = self.blocks[block].body.split_off(region.start);
        self.blocks[join].term = self.blocks[block].term.take();
        for &next in self.successors(join).iter() {
            for &phi in &self.blocks[next].phis {
                let Op::Phi(inc) = &mut self.insts[phi as usize].op else {
                    unreachable!()
                };
                for (_, from) in inc {
                    if *from == block {
                        *from = join;
                    }
                }
            }
        }
        let limit = self.i32(RAW_BYTE_LIMIT - max_offset);
        let mut within = self.cmp(block, pred::IULE, base, limit);
        if check_alignment {
            let three = self.i32(3);
            let zero = self.i32(0);
            let low = self.bin(block, Bin::And, base, three);
            let aligned = self.cmp(block, pred::EQ, low, zero);
            within = self.bin(block, Bin::And, within, aligned);
        }
        self.terminate(block, Term::CondBr(within, fast, cold));
        self.terminate(fast, Term::Br(join));
        self.terminate(cold, Term::Br(join));
        Arms {
            fast,
            cold,
            join,
            body,
        }
    }
}
