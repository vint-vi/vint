//! Host-tested view windows for checkerboard light and shadow records.
//!
//! The shader still computes the original wrapping record and field offsets.
//! A live non-inline raw SRV must expose whole, aligned groups and satisfy the
//! byte bound below. Unknown or incomplete views keep the ordinary companion.

use super::{Bin, Cast, Check, Module, Op, ResolvedWord, V, for_each_operand, inst};
use crate::emit::shader::RAW_BYTE_LIMIT;
use std::cell::Cell;

const SHADER: u64 = 0x5cf0_0dc3_9042_edaf;
/// Exclusive logical byte limit enforced before every checkerboard dispatch.
pub const CHECKER_REACH: u32 = 0x7fff_f000;

thread_local! {
    static ACTIVE: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Only a private resolved translation of the pinned checkerboard kernel
/// can consume this request. Callers also retain the ordinary resolved PSO.
pub fn with_checker_rows<T>(translate: impl FnOnce() -> T) -> Option<T> {
    if ACTIVE.get().is_some() {
        return None;
    }
    struct Scope;
    impl Drop for Scope {
        fn drop(&mut self) {
            ACTIVE.set(None);
        }
    }
    let _scope = Scope;
    ACTIVE.set(Some(false));
    let out = translate();
    (ACTIVE.get() == Some(true)).then_some(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Record {
    Shadows,
    Lights,
}
impl Record {
    fn stride(self) -> u32 {
        match self {
            Self::Shadows => 136,
            Self::Lights => 512,
        }
    }

    // 136 * n is a multiple of eight even when multiplication wraps.
    // A pair at an 8-byte boundary cannot straddle address zero. Retain
    // every independent wrapping field addition for that reason. A 512
    // byte row can always be split into groups of four consecutive words.
    fn span(self, field: u32) -> usize {
        let bytes = match self {
            Self::Shadows => 8,
            Self::Lights => 16,
        };
        ((bytes - field % bytes) / 4) as usize
    }
}

#[derive(Clone, Copy)]
struct Read {
    slot: Record,
    row: V,
    field: u32,
    local: V,
    bias: V,
    handle: V,
    cap: u32,
    load: u32,
    extract: u32,
}

impl Read {
    fn follows(&self, first: &Self, distance: usize) -> bool {
        first.row == self.row
            && first.slot == self.slot
            && first.bias == self.bias
            && first.handle == self.handle
            && first.field + distance as u32 * 4 == self.field
            && distance < first.slot.span(first.field)
    }
}

impl Check<'_> {
    // The word and byte shift must be the two components of the same
    // newly constructed packet read, with the normal heap clamp intact.
    fn checker_slot(&self, table: V, words: &[ResolvedWord], handle: V, bias: V) -> Option<Record> {
        let (word, original) = self.descriptor(bias, handle)?;
        let id = self.annotated(handle, &[11, 0])?;
        let heap = self.call(id, "dx.op.createHandleFromHeap", 218)?;
        if self.min(*heap.first()?)?.1 != 999_999 {
            return None;
        }
        let (load, _, _) = self.resolved_extract(word, false)?;
        let &Op::Cast(Cast::Bitcast, bits) = self.op(original)? else {
            return None;
        };
        let part = match self.call(bits, "dx.op.waveReadLaneFirst.f32", 118) {
            Some(&[x]) => x,
            None => bits,
            _ => return None,
        };
        if !matches!(self.op(part)?,Op::Extract(V::Inst(i),1) if *i==load) {
            return None;
        }
        let (source, addr) = self.raw(V::Inst(load), 3)?;
        if source != table {
            return None;
        }
        let pos = self.k(addr)?;
        let w = words
            .iter()
            .find(|w| w.index * 4 == pos && w.needs_bias && w.slot == 0)?;
        match w.dword {
            0 => Some(Record::Shadows),
            216 => Some(Record::Lights),
            _ => None,
        }
    }

    fn checker_field(&self, slot: Record, mut v: V) -> Option<(V, u32)> {
        let mut k = 0u32;
        for _ in 0..=3 {
            if match slot {
                Record::Shadows => self.bin(v, Bin::Mul, 136).is_some(),
                Record::Lights => self.bin(v, Bin::Shl, 9).is_some(),
            } {
                return (k < slot.stride() && k.is_multiple_of(4)).then_some((v, k));
            }
            let &Op::Bin(kind, base, offset) = self.op(v)? else {
                return None;
            };
            if kind != Bin::Add
                && !(kind == Bin::Or
                    && slot == Record::Lights
                    && self.bin(base, Bin::Shl, 9).is_some())
            {
                return None;
            }
            k = k.checked_add(self.k(offset)?)?;
            v = base;
        }
        None
    }

    fn checker_read(
        &self,
        table: V,
        words: &[ResolvedWord],
        uses: &[u8],
        load: u32,
        extract: u32,
    ) -> Option<Read> {
        let (handle, cap) = self.raw(V::Inst(load), 1)?;
        let (guard, limit) = self.min(cap)?;
        if limit != RAW_BYTE_LIMIT
            || uses[load as usize] != 1
            || !matches!(self.op(V::Inst(extract))?,Op::Extract(V::Inst(i),0) if *i==load)
        {
            return None;
        }
        let &[local, sum] = self.call(guard, "dx.op.binary.i32", 39)? else {
            return None;
        };
        let &Op::Bin(Bin::Add, x, bias) = self.op(sum)? else {
            return None;
        };
        if x != local {
            return None;
        }
        let slot = self.checker_slot(table, words, handle, bias)?;
        let (row, field) = self.checker_field(slot, local)?;
        Some(Read {
            slot,
            row,
            field,
            local,
            bias,
            handle,
            cap: inst(cap)?,
            load,
            extract,
        })
    }

    // Never cross another call, wave operation, load, barrier or store.
    fn checker_groups(&self, table: V, words: &[ResolvedWord]) -> Vec<Vec<Read>> {
        let uses = self.uses();
        let mut groups = Vec::new();
        for b in &self.0.blocks {
            let mut group = Vec::<Read>::new();
            for (pos, &id) in b.body.iter().enumerate() {
                let op = &self.0.insts[id as usize].op;
                match op {
                    Op::Call(f, _) if self.0.funcs[*f as usize].name == "dx.op.binary.i32" => {
                        continue;
                    }
                    Op::Bin(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) | Op::Cast(..) => {
                        continue;
                    }
                    _ => {}
                }
                let next = b
                    .body
                    .get(pos + 1)
                    .and_then(|&ext| self.checker_read(table, words, &uses, id, ext));
                if !matches!((group.first(),next),(Some(first),Some(item)) if item.follows(first,group.len()))
                    && !group.is_empty()
                {
                    groups.push(std::mem::take(&mut group));
                }
                if let Some(read) = next {
                    group.push(read);
                }
            }
            if !group.is_empty() {
                groups.push(group);
            }
        }
        groups
    }
}

pub(super) fn apply(m: &mut Module, hash: u64, table: V, words: &[ResolvedWord]) {
    if hash != SHADER || ACTIVE.get() != Some(false) {
        return;
    }
    let groups = Check(m).checker_groups(table, words);
    let Some(&func) = m.func_ids.get("dx.op.binary.i32") else {
        return;
    };
    let per_slot = [Record::Shadows, Record::Lights].map(|slot| {
        groups
            .iter()
            .filter(|g| g[0].slot == slot)
            .map(|g| g.len() - 1)
            .sum::<usize>()
    });
    if per_slot.contains(&0) {
        return;
    }
    if cfg!(test) && std::env::var_os("VINT_NATIVE_AUDIT").is_some_and(|v| v == "1") {
        eprintln!(
            "checker rows groups={} merged={}+{}",
            groups.len(),
            per_slot[0],
            per_slot[1]
        );
    }
    // Before the first scalar issue the operand is available, but the
    // guard may be shared. Build a fresh address and retire only dead nodes.
    let mut by_id = vec![None; m.insts.len()];
    for (i, g) in groups.iter().enumerate() {
        by_id[g[0].load as usize] = Some(i);
    }
    let min = m.i32(40);
    let cap = m.i32(CHECKER_REACH);
    let mut discard = Vec::new();
    for b in 0..m.blocks.len() {
        let old = std::mem::take(&mut m.blocks[b].body);
        let mut row = None;
        for id in old {
            if let Some(n) = by_id[id as usize] {
                let group = &groups[n];
                let first = group[0];
                // For local >= CHECKER_REACH both addresses are outside
                // the proved extent. Otherwise adding at most 12 cannot
                // carry, so max(local, local+bias) is just local+bias.
                let addr = if first.slot == Record::Lights {
                    let key = (first.row, first.bias);
                    let start = if let Some((prev, start)) = row
                        && prev == key
                    {
                        start
                    } else {
                        let base = m.call(b, V::Func(func), vec![min, first.row, cap]);
                        let start = m.bin(b, Bin::Add, base, first.bias);
                        row = Some((key, start));
                        start
                    };
                    if first.field == 0 {
                        start
                    } else {
                        let field = m.i32(first.field);
                        m.bin(b, Bin::Add, start, field)
                    }
                } else {
                    let base = m.call(b, V::Func(func), vec![min, first.local, cap]);
                    m.bin(b, Bin::Add, base, first.bias)
                };
                let mask = m.i8((1 << group.len()) - 1);
                let Op::Call(_, args) = &mut m.insts[id as usize].op else {
                    unreachable!()
                };
                args[2] = addr;
                args[4] = mask;
                discard.push(first.cap);
                for (index, r) in group.iter().enumerate().skip(1) {
                    m.insts[r.extract as usize].op = Op::Extract(V::Inst(id), index as u32);
                    discard.push(r.load);
                }
            }
            m.blocks[b].body.push(id);
        }
    }
    let mut uses = Check(m).uses();
    let mut erased = vec![false; m.insts.len()];
    while let Some(id) = discard.pop() {
        if uses[id as usize] != 0 || std::mem::replace(&mut erased[id as usize], true) {
            continue;
        }
        for_each_operand(&m.insts[id as usize].op, |v| {
            if let V::Inst(x) = v {
                let n = &mut uses[x as usize];
                if *n != u8::MAX {
                    *n -= 1;
                    if *n == 0 {
                        discard.push(x)
                    }
                }
            }
        });
    }
    for block in &mut m.blocks {
        block.body.retain(|&id| !erased[id as usize]);
    }
    ACTIVE.set(Some(true));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checker_bound_preserves_wrapping_fields_and_out_of_range_zero() {
        for slot in [Record::Lights, Record::Shadows] {
            let stride = slot.stride();
            for base in [
                0u32,
                stride,
                0x7fff_ee00,
                CHECKER_REACH,
                0x8000_0000,
                u32::MAX - 7,
                u32::MAX - 15,
                u32::MAX - 511,
            ] {
                let base = base & !(stride.min(if slot == Record::Shadows { 8 } else { 512 }) - 1);
                for field in (0..stride).step_by(4) {
                    let raw = base.wrapping_add(field);
                    for bias in [0u32, 4, 8, 12] {
                        let result = match slot {
                            Record::Lights => base.min(CHECKER_REACH) + bias + field,
                            Record::Shadows => raw.min(CHECKER_REACH) + bias,
                        };
                        let len = CHECKER_REACH + bias;
                        let addr = |x| if x < len { Some(x) } else { None };
                        for t in 0..slot.span(field) as u32 {
                            let local = raw.wrapping_add(t * 4);
                            let standard = local.max(local.wrapping_add(bias)).min(RAW_BYTE_LIMIT);
                            assert_eq!(addr(standard), addr(result + t * 4));
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn checker_fields_do_not_group_across_holes_handles_or_wrap() {
        let light = Read {
            slot: Record::Lights,
            row: V::Inst(0),
            field: 0,
            local: V::Inst(1),
            bias: V::Inst(2),
            handle: V::Inst(3),
            cap: 4,
            load: 5,
            extract: 6,
        };
        let next = Read { field: 4, ..light };
        assert!(next.follows(&light, 1));
        assert!(!Read { field: 8, ..next }.follows(&light, 1));
        assert!(
            !Read {
                handle: V::Inst(2),
                ..next
            }
            .follows(&light, 1)
        );
        assert!(
            !Read {
                bias: V::Inst(1),
                ..next
            }
            .follows(&light, 1)
        );
        let shadow = Read {
            slot: Record::Shadows,
            ..light
        };
        assert!(Read { field: 4, ..shadow }.follows(&shadow, 1));
        assert!(!Read { field: 8, ..shadow }.follows(&shadow, 2));
        assert!(with_checker_rows(|| with_checker_rows(|| ())).is_none());
    }
}
