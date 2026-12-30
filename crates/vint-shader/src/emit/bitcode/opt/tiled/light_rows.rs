//! Coalesce adjacent reads of table A[27] in one bounded material companion.
//! The caller must establish a stable, non-inline raw SRV with byte extent
//! bias + 512*N, 1 <= N <= 1024, bias in {0,4,8,12}. The original program
//! stays installed for unknown, aliased, truncated and partial views.
use super::{
    Bin, Cast, DEAD, Module, Op, ROOT_CBV_SPACE, SLOT_SHIFTS, V, for_each_operand, pred, rows::Check,
};
use crate::emit::{by_hash, shader::RAW_BYTE_LIMIT};
use std::cell::Cell;

const LIMIT: u32 = 1024 * 512;
// Consecutive dwords actually requested at each 16-byte boundary.
const WIDTH: [usize; 8] = [4, 4, 4, 4, 4, 4, 2, 3];

thread_local! {
    static REQUEST: Cell<Option<(u64, bool)>> = const { Cell::new(None) };
}

/// Translate a private companion. Only the requested program may consume
/// the scope, exactly once. Never put the result under the ordinary key.
pub fn with_light_rows<R>(hash: u64, translate: impl FnOnce() -> R) -> Option<R> {
    if !matches!(
        hash,
        0x48e7_4d16_cbfa_45e3
            | 0x21e7_1a82_55a2_3fba
            | 0xe3bc_c531_6b65_b7b0
            | 0xa944_b2f7_3276_0372
            | 0x1702_071f_810b_ed34
            | 0x1cd9_bc63_4417_a981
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct Source {
    row: V,
    bias: V,
    handle: V,
}

struct Read {
    src: Source,
    offset: u32,
    cap: u32,
    guard: u32,
    load: u32,
    extract: u32,
}

struct Plan {
    src: Source,
    block: usize,
    insert: usize,
    groups: Vec<Vec<Read>>,
}

impl Check<'_> {
    fn fixed_field(&self, mut value: V) -> Option<(V, u32)> {
        // row, row + field, or (row + field) + channel. OR is equivalent
        // only directly on the row, whose low nine bits are known zero.
        let mut offset = 0u32;
        for _ in 0..=2 {
            if self.bin(value, Bin::Shl, 9).is_some() {
                return (offset <= 120 && offset.is_multiple_of(4)).then_some((value, offset));
            }
            let &Op::Bin(op, base, k) = self.op(value)? else {
                return None;
            };
            if op != Bin::Add && !(op == Bin::Or && self.bin(base, Bin::Shl, 9).is_some()) {
                return None;
            }
            offset = offset.checked_add(self.k(k)?)?;
            value = base;
        }
        None
    }

    fn checked_read(&self, load: u32, extract: u32, uses: &[u8], dynamic: bool) -> Option<Read> {
        let (handle, V::Inst(cap)) = self.raw(V::Inst(load), 1)? else {
            return None;
        };
        let (V::Inst(guard), RAW_BYTE_LIMIT) = self.min(V::Inst(cap))? else {
            return None;
        };
        let &Op::Select(test, local, sum) = self.op(V::Inst(guard))? else {
            return None;
        };
        let &Op::Bin(Bin::Add, field, bias) = self.op(sum)? else {
            return None;
        };
        let &Op::Cmp(pred::IULT, left, right) = self.op(test)? else {
            return None;
        };
        if (left, right, field) != (sum, bias, local)
            || uses[load as usize] != 1
            || uses[cap as usize] != 1
            || !matches!(*self.op(V::Inst(extract))?, Op::Extract(V::Inst(r), 0) if r == load)
        {
            return None;
        }
        let (row, offset) = if dynamic {
            self.plane_field(local)?
        } else {
            self.fixed_field(local)?
        };
        self.light_binding(handle, bias)?;
        Some(Read {
            src: Source { row, bias, handle },
            offset,
            cap,
            guard,
            load,
            extract,
        })
    }

    fn light_bits(&self, value: V) -> Option<V> {
        match *self.op(value)? {
            Op::Cast(Cast::Bitcast, bits) => Some(bits),
            _ => None,
        }
    }

    fn light_first(&self, value: V) -> Option<V> {
        let &[source] = self.call(value, "dx.op.waveReadLaneFirst.i32", 118)? else {
            return None;
        };
        Some(source)
    }

    // Verify the actual handle and the offset decoder independently. A
    // matching raw address without the A[27] binding is not sufficient.
    fn light_binding(&self, handle: V, bias: V) -> Option<()> {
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

    // The additional plane records have one address per active light
    // and loop iteration. Keep all of the original wrapping arithmetic.
    // Even an unconstrained index can only produce a multiple of 32.
    fn plane_field(&self, local: V) -> Option<(V, u32)> {
        let (base, offset) = match *self.op(local)? {
            Op::Bin(Bin::Add, base, k) if matches!(self.k(k), Some(4 | 8 | 12)) => {
                (base, self.k(k)?)
            }
            _ => (local, 0),
        };
        let &Op::Bin(Bin::Add, row, at) = self.op(base)? else {
            return None;
        };
        self.bin(row, Bin::Shl, 9)?;
        let sub = self.bin(at, Bin::Add, 144)?;
        let counter = self.bin(sub, Bin::Or, 16)?;
        self.bin(counter, Bin::Shl, 5)?;
        Some((base, offset))
    }

    // The successful fixed-row proof rules out writable aliases across
    // the entire shader. Require the *same* bounded table and bias here.
    fn plane_groups(&self, src: Source) -> Vec<Vec<Read>> {
        let uses = self.uses();
        let mut complete = Vec::new();
        for block in &self.0.blocks {
            let mut group = Vec::<Read>::new();
            for (at, &i) in block.body.iter().enumerate() {
                let Op::Call(f, _) = &self.0.insts[i as usize].op else {
                    continue;
                };
                if self.0.funcs[*f as usize].name == "dx.op.binary.i32" {
                    continue;
                }
                let Some(r) = block
                    .body
                    .get(at + 1)
                    .and_then(|&x| self.checked_read(i, x, &uses, true))
                else {
                    group.clear();
                    continue;
                };
                if r.offset == 0 {
                    group.clear();
                }
                if r.src.handle != src.handle
                    || r.src.bias != src.bias
                    || r.offset != group.len() as u32 * 4
                    || group.first().is_some_and(|a| a.src != r.src)
                {
                    group.clear();
                    continue;
                }
                group.push(r);
                if group.len() == 4 {
                    complete.push(std::mem::take(&mut group));
                }
            }
        }
        complete
    }

    fn fixed_rows(&self) -> Option<Plan> {
        let uses = self.uses();
        let effects = self.0.effects();
        let mut src = None;
        let mut groups = Vec::new();
        let mut found = [false; WIDTH.len()];
        for block in &self.0.blocks {
            let mut group = Vec::<Read>::new();
            for (at, &i) in block.body.iter().enumerate() {
                let op = &self.0.insts[i as usize].op;
                let name = match op {
                    Op::Call(f, _) => self.0.funcs[*f as usize].name.as_str(),
                    Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => return None,
                    _ => continue,
                };
                // A writable buffer elsewhere could alias the source SRV.
                // Never move a read across a discard, wave or other call.
                if self.0.has_effect(&effects, i)
                    && !matches!(
                        name,
                        "dx.op.storeOutput.f32" | "dx.op.storeOutput.i32" | "dx.op.discard"
                    )
                {
                    return None;
                }
                if name == "dx.op.binary.i32" {
                    continue;
                }
                let Some(read) = block
                    .body
                    .get(at + 1)
                    .and_then(|&x| self.checked_read(i, x, &uses, false))
                else {
                    group.clear();
                    continue;
                };
                let row = (read.offset / 16) as usize;
                if read.offset.is_multiple_of(16) {
                    group.clear();
                }
                if read.offset % 16 != group.len() as u32 * 4
                    || group.first().is_some_and(|start| {
                        start.src != read.src || start.offset != row as u32 * 16
                    })
                {
                    group.clear();
                    continue;
                }
                group.push(read);
                if group.len() == WIDTH[row] {
                    if std::mem::replace(&mut found[row], true)
                        || *src.get_or_insert(group[0].src) != group[0].src
                    {
                        return None;
                    }
                    groups.push(std::mem::take(&mut group));
                }
            }
        }
        if found.contains(&false) {
            return None;
        }
        let src = src?;
        // All changed addresses already depend on both definitions.
        // Inserting after the later one in the same block dominates each
        // use, including branches whose blocks have lower internal IDs.
        let (block, insert) = self.0.blocks.iter().enumerate().find_map(|(b, block)| {
            let find = |v| block.body.iter().position(|&i| V::Inst(i) == v);
            Some((b, 1 + find(src.row)?.max(find(src.bias)?)))
        })?;
        Some(Plan {
            src,
            block,
            insert,
            groups,
        })
    }
}

impl Module {
    pub(in crate::emit) fn light_rows(&mut self, pixel: bool, passes: u32) {
        let Some((hash, matched)) = REQUEST.get() else {
            return;
        };
        REQUEST.set(Some((0, false)));
        if !matched
            && hash != 0
            && pixel
            && passes & DEAD != 0
            && hash == by_hash::current_hash()
            && let Some(plan) = Check(self).fixed_rows()
        {
            let planes = cfg!(test) && matches!(
                std::env::var("VINT_NATIVE_LIGHT_ROWS").as_deref(),
                Ok("3" | "4")
            );
            let extra = if planes {
                Check(self).plane_groups(plan.src)
            } else {
                Vec::new()
            };
            if planes && cfg!(test) && std::env::var_os("VINT_NATIVE_AUDIT").is_some_and(|v| v == "1") {
                eprintln!("light planes {hash:016x} groups={}", extra.len());
            }
            self.apply_light_rows(plan, extra);
            REQUEST.set(Some((hash, true)));
        }
    }

    fn apply_light_rows(&mut self, plan: Plan, planes: Vec<Vec<Read>>) {
        let Plan {
            src,
            block,
            insert,
            groups,
        } = plan;
        // Keep the actual lane-local wrapping shl, including for helpers.
        // Its largest value is 0xfffffe00. Field+bias <= 132, so none of
        // the independent carries can fire. Rows >= LIMIT and the source
        // shader's 0x7fffffc0 cap are wholly outside this bounded view.
        // Every group fits in a single complete row or reads entirely OOB.
        let tail = self.blocks[block].body.split_off(insert);
        let op = self.i32(40);
        let limit = self.i32(LIMIT);
        let min = V::Func(self.func_ids["dx.op.binary.i32"]);
        let bounded = self.call(block, min, vec![op, src.row, limit]);
        let start = self.bin(block, Bin::Add, bounded, src.bias);
        self.blocks[block].body.extend(tail);
        let mut prune = Vec::new();
        for group in &groups {
            let first = &group[0];
            let offset = self.i32(first.offset);
            self.insts[first.cap as usize].op = Op::Bin(Bin::Add, start, offset);
            prune.push(first.guard);
        }
        // Plane groups keep the first address including the cap. A multiple
        // of 32 plus a bias <= 12 and component <= 12 never carries. All four
        // dwords land in the same whole 512-byte record or all miss. Even
        // when the original accesses saturate, the whole vector is OOB.
        for group in groups.into_iter().chain(planes) {
            let first = &group[0];
            let mask = self.i8((1 << group.len()) - 1);
            let Op::Call(_, args) = &mut self.insts[first.load as usize].op else {
                unreachable!()
            };
            args[4] = mask;
            for (n, r) in group.iter().enumerate().skip(1) {
                self.insts[r.extract as usize].op = Op::Extract(V::Inst(first.load), n as u32);
                prune.push(r.load);
            }
        }

        // DEAD has already renumbered declarations. Prune only the now
        // unreferenced read and address chains. Preserve every shared
        // intermediate needed by unrelated scalar and dynamic accesses.
        let mut uses = Check(self).uses();
        let mut erased = vec![false; self.insts.len()];
        while let Some(i) = prune.pop() {
            if uses[i as usize] != 0 || std::mem::replace(&mut erased[i as usize], true) {
                continue;
            }
            for_each_operand(&self.insts[i as usize].op, |v| {
                if let V::Inst(k) = v {
                    let n = &mut uses[k as usize];
                    if *n != u8::MAX {
                        *n -= 1;
                        if *n == 0 {
                            prune.push(k);
                        }
                    }
                }
            });
        }
        for b in &mut self.blocks {
            b.body.retain(|&i| !erased[i as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{
        bitcode::{Attr, Cast, Term},
        shader::{SLOT_SHIFTS, SLOT_TABLES, Shader},
    };

    fn bounded(s: &mut Shader, input: V, limit: u32) -> V {
        let k = s.m.i32(limit);
        s.op(
            s.entry,
            "binary.i32",
            Attr::ReadNone,
            s.t.i32,
            40,
            &[input, k],
        )
    }

    fn raw(s: &mut Shader, b: usize, h: V, addr: V, mask: u8) -> V {
        let args = [h, addr, s.m.undef(s.t.i32), s.m.i8(mask), s.m.i32(4)];
        s.op(
            b,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &args,
        )
    }

    fn table(s: &mut Shader, slot: u8, at: V) -> V {
        let e = s.entry;
        let h = s.root_srv_handle(slot);
        let v = raw(s, e, h, at, 1);
        let bits = s.m.extract(e, v, 0);
        s.m.cast(e, Cast::Bitcast, bits, s.t.i32)
    }

    fn fixture(change: &str) -> Module {
        let mut s = Shader::new(true);
        let e = s.entry;
        let b = s.m.new_block();
        let no = s.m.bool(false);
        let zero = s.m.i32(0);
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
        let user = s.op(
            e,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            s.t.cbuf_ret,
            59,
            &[cb, two],
        );
        let base = s.m.extract(e, user, 0);
        let pixel = s.m.extract(e, user, 1);
        let n = s.m.i32(if change == "entry" { 26 * 32 } else { 27 * 32 });
        let entry = s.m.bin(e, Bin::Add, base, n);
        let five = s.m.i32(5);
        let index = s.m.bin(e, Bin::LShr, entry, five);
        let at = s.m.bin(e, Bin::Shl, index, two);
        let word = table(&mut s, SLOT_TABLES, at);
        let sign = s.m.i32(31);
        let high = s.m.bin(e, Bin::LShr, word, sign);
        let shared = s.m.cmp(e, pred::NE, high, zero);
        let heap = s.m.i32(606_783);
        let mut slot = s.m.select(e, shared, heap, word);
        if change == "heap wave" {
            slot = s.op(
                e,
                "waveReadLaneFirst.i32",
                Attr::NoUnwind,
                s.t.i32,
                118,
                &[slot],
            );
        }
        let slot = bounded(&mut s, slot, 999_999);
        let varying = s.m.bool(change == "varying");
        let h = s.op(
            e,
            "createHandleFromHeap",
            Attr::ReadNone,
            s.t.handle,
            218,
            &[slot, no, varying],
        );
        let h = s.annotate(e, h, 11, 0);
        let index = bounded(&mut s, word, 2_097_151);
        let at = s.m.bin(e, Bin::Shl, index, two);
        let shift = table(
            &mut s,
            if change == "shift" {
                SLOT_TABLES
            } else {
                SLOT_SHIFTS
            },
            at,
        );
        let four = s.m.i32(4);
        let inline = s.m.bin(e, Bin::Shl, word, four);
        let bias = s.m.select(e, shared, inline, shift);
        let first = s.op(
            e,
            "waveReadLaneFirst.i32",
            Attr::NoUnwind,
            s.t.i32,
            118,
            &[pixel],
        );
        let helper = s.op(e, "isHelperLane.i1", Attr::ReadOnly, s.t.i1, 221, &[]);
        let id = s.m.select(e, helper, pixel, first);
        let nine = s.m.i32(if change == "stride" { 8 } else { 9 });
        let row = s.m.bin(e, Bin::Shl, id, nine);
        s.m.terminate(e, Term::Br(b));
        for start in [64, 0, 16, 32, 80, 96, 48, 112] {
            let offset = s.m.i32(start);
            let op = if start == 64 { Bin::Or } else { Bin::Add };
            let chunk = if start == 0 {
                row
            } else {
                s.m.bin(b, op, row, offset)
            };
            for lane in 0..WIDTH[start as usize / 16] {
                let target = start == 64 && lane == 2;
                if target && change == "missing" {
                    continue;
                }
                if target && change == "discard" {
                    s.op(b, "discard", Attr::NoUnwind, s.t.void, 82, &[no]);
                }
                let delta = s.m.i32(4 * lane as u32);
                let local = if lane == 0 {
                    chunk
                } else {
                    let op = if target && change == "or" {
                        Bin::Or
                    } else {
                        Bin::Add
                    };
                    s.m.bin(
                        b,
                        op,
                        chunk,
                        if target && change == "dynamic" {
                            pixel
                        } else {
                            delta
                        },
                    )
                };
                let sum = s.m.bin(b, Bin::Add, local, bias);
                let carry = s.m.cmp(
                    b,
                    pred::IULT,
                    sum,
                    if target && change == "carry" {
                        zero
                    } else {
                        bias
                    },
                );
                let address = s.m.select(b, carry, local, sum);
                // Shader::op provides the normal raw load cap.
                let address = if target && change == "cap" {
                    let limit = s.m.i32(RAW_BYTE_LIMIT - 4);
                    s.op(
                        b,
                        "binary.i32",
                        Attr::ReadNone,
                        s.t.i32,
                        40,
                        &[address, limit],
                    )
                } else {
                    address
                };
                let mask = if target && change == "mask" { 3 } else { 1 };
                let load = raw(&mut s, b, h, address, mask);
                s.m.extract(b, load, 0);
                if target && change == "status" {
                    s.m.extract(b, load, 4);
                }
            }
        }
        if change.starts_with("planes") {
            let bits = s.m.i32(if change == "planes stride" { 4 } else { 5 });
            let count = s.m.bin(b, Bin::Shl, pixel, bits);
            let half = s.m.i32(16);
            let sub = s.m.bin(b, Bin::Or, count, half);
            let add = s.m.i32(if change == "planes offset" { 140 } else { 144 });
            let at = s.m.bin(b, Bin::Add, sub, add);
            let base = s.m.bin(b, Bin::Add, row, at);
            for lane in 0..4 {
                if change == "planes short" && lane == 3 {
                    continue;
                }
                if change == "planes discard" && lane == 1 {
                    s.op(b, "discard", Attr::NoUnwind, s.t.void, 82, &[no]);
                }
                let delta = s.m.i32(if change == "planes gap" && lane == 2 {
                    12
                } else {
                    4 * lane
                });
                let local = if lane == 0 {
                    base
                } else {
                    s.m.bin(b, Bin::Add, base, delta)
                };
                let sum = s.m.bin(b, Bin::Add, local, bias);
                let test = s.m.cmp(b, pred::IULT, sum, bias);
                let addr = s.m.select(b, test, local, sum);
                let load = raw(&mut s, b, h, addr, 1);
                s.m.extract(b, load, 0);
                if change == "planes status" && lane == 3 {
                    s.m.extract(b, load, 4);
                }
            }
        }
        // An unrelated scalar read at a dynamic offset stays scalar.
        let tail = s.m.bin(b, Bin::Add, row, pixel);
        let extra = raw(&mut s, b, h, tail, 1);
        s.m.extract(b, extra, 0);
        if change == "alias" {
            s.m.store(b, tail, zero);
        }
        s.m.terminate(b, Term::Ret);
        s.m
    }

    #[test]
    fn only_requested_light_rows_and_no_writes() {
        let hash = 0x48e7_4d16_cbfa_45e3;
        let _scope = by_hash::enter_hash(hash);
        let mut m = fixture("");
        m.light_rows(true, DEAD);
        assert!(with_light_rows(hash ^ 1, || panic!("unlisted")).is_none());
        assert!(with_light_rows(hash, || m.light_rows(false, DEAD)).is_none());
        assert!(with_light_rows(hash, || m.light_rows(true, 0)).is_none());
        assert!(
            with_light_rows(hash, || {
                assert!(with_light_rows(hash, || panic!("nested")).is_none());
                m.light_rows(true, DEAD);
            })
            .is_some()
        );
        assert!(with_light_rows(hash, || m.light_rows(true, DEAD)).is_none());
        for change in [
            "entry", "varying", "shift", "stride", "missing", "discard", "or", "dynamic", "carry",
            "cap", "mask", "status", "alias",
        ] {
            let m = fixture(change);
            assert!(Check(&m).fixed_rows().is_none(), "accepted {change}");
        }
    }

    #[test]
    fn light_rows_preserve_masks_helper_selection_and_dynamic_reads() {
        for change in ["", "heap wave"] {
            let mut m = fixture(change);
            let plan = Check(&m).fixed_rows().unwrap();
            let src = plan.src;
            let mut lanes = Vec::new();
            for g in &plan.groups {
                for (lane, r) in g.iter().enumerate() {
                    lanes.push((r.extract, g[0].load, lane as u32));
                }
            }
            m.apply_light_rows(plan, Vec::new());
            let check = Check(&m);
            let id = check.bin(src.row, Bin::Shl, 9).unwrap();
            let &Op::Select(helper, own, first) = check.op(id).unwrap() else {
                panic!()
            };
            assert_eq!(
                check.call(helper, "dx.op.isHelperLane.i1", 221),
                Some(&[][..])
            );
            assert_eq!(
                check.call(first, "dx.op.waveReadLaneFirst.i32", 118),
                Some(&[own][..])
            );
            let mut masks = Vec::new();
            for &i in m.blocks.iter().flat_map(|b| &b.body) {
                let Some(&[handle, address, _, mask, _]) =
                    check.call(V::Inst(i), "dx.op.rawBufferLoad.f32", 139)
                else {
                    continue;
                };
                if handle != src.handle {
                    continue;
                }
                let mask = m.int_k(mask).unwrap().1;
                masks.push(mask);
                if mask == 1 {
                    continue;
                }
                let &Op::Bin(Bin::Add, base, offset) = check.op(address).unwrap() else {
                    panic!()
                };
                let width = WIDTH[check.k(offset).unwrap() as usize / 16];
                assert_eq!(mask, (1 << width) - 1);
                let &Op::Bin(Bin::Add, bounded, bias) = check.op(base).unwrap() else {
                    panic!()
                };
                assert_eq!(bias, src.bias);
                assert_eq!(check.min(bounded), Some((src.row, LIMIT)));
            }
            assert_eq!(masks, [15, 15, 15, 15, 15, 3, 15, 7, 1]);
            assert_eq!(lanes.len(), 29);
            for (extract, load, lane) in lanes {
                assert!(
                    matches!(check.op(V::Inst(extract)), Some(&Op::Extract(V::Inst(source), n))
                    if (source,n) == (load,lane))
                );
            }
        }
    }

    #[test]
    fn planes_require_all_four_reads_from_one_bounded_record() {
        for change in [
            "planes",
            "planes short",
            "planes gap",
            "planes status",
            "planes stride",
            "planes offset",
            "planes discard",
        ] {
            let mut m = fixture(change);
            let plan = Check(&m).fixed_rows().unwrap();
            let groups = Check(&m).plane_groups(plan.src);
            if change != "planes" {
                assert!(groups.is_empty(), "{change}");
                continue;
            }
            assert_eq!(groups.len(), 1);
            let old = groups[0]
                .iter()
                .map(|r| (r.load, r.extract))
                .collect::<Vec<_>>();
            let first = old[0].0;
            let addr = Check(&m).raw(V::Inst(first), 1).unwrap();
            m.apply_light_rows(plan, groups);
            assert_eq!(Check(&m).raw(V::Inst(first), 15), Some(addr));
            for (n, (load, extract)) in old.iter().enumerate() {
                assert!(
                    matches!(Check(&m).op(V::Inst(*extract)),Some(&Op::Extract(V::Inst(r),k)) if r==first && k==n as u32)
                );
                assert_eq!(m.blocks.iter().any(|b| b.body.contains(load)), n == 0);
            }
        }
    }

    #[test]
    fn plane_vectors_never_straddle_the_end_even_when_indices_wrap() {
        for bias in [0, 4, 8, 12] {
            for n in [1, 1024] {
                let len = n * 512 + bias;
                for id in [0u32, 1, n - 1, n, 0x3f_ffff, 0x40_0000, 0x7f_ffff, u32::MAX] {
                    for i in (0u32..=255).chain([u32::MAX - 4, u32::MAX]) {
                        let base = (id << 9).wrapping_add(((i << 5) | 16).wrapping_add(144));
                        let addr = |d: u32| (base + d + bias).min(RAW_BYTE_LIMIT);
                        let wide = addr(0);
                        for d in [0, 4, 8, 12] {
                            let reference = addr(d);
                            assert_eq!(
                                (reference + 4 <= len).then_some(reference),
                                (wide + 16 <= len).then_some(wide + d)
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn light_rows_keep_wrapped_ids_and_zero_outside_complete_views() {
        for count in [1u32, 384, 1024] {
            for bias in [0, 4, 8, 12] {
                let size = count * 512 + bias;
                for id in [
                    0,
                    count - 1,
                    count,
                    1023,
                    1024,
                    0x003f_ffff,
                    0x0040_0000,
                    0x007f_ffff,
                    0x0080_0000,
                    0x0080_0001,
                    0x8000_0000,
                    u32::MAX,
                ] {
                    let row = id << 9;
                    for (group, width) in WIDTH.into_iter().enumerate() {
                        let offset = group as u32 * 16;
                        let vector = row.min(LIMIT) + bias + offset;
                        assert!(vector >= size || vector + width as u32 * 4 <= size);
                        for lane in 0..width as u32 {
                            let local = row.wrapping_add(offset + lane * 4);
                            let scalar =
                                local.checked_add(bias).unwrap_or(local).min(RAW_BYTE_LIMIT);
                            assert_eq!(
                                (scalar < size).then_some(scalar),
                                (vector < size).then_some(vector + lane * 4)
                            );
                        }
                    }
                }
            }
        }
    }
}
