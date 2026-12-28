//! One volatile raw root for the literal reads of a single mesh view.
//! The heap handle, dynamic loads, clamps and all other uses of t252 and
//! t253 are unchanged. This is an uncached companion, selected per command.

use super::{
    Bin, DEAD, Op, ROOT_CBV_SPACE, SLOT_SHIFTS, SLOT_TABLES, Term, V, for_each_operand, pred,
    resolved::Payload, rows::Check,
};
use crate::emit::{
    CONSTANT_SRV, ConstantView, HostShader, ResolvedOrigin, ResolvedWord, UserData, by_hash,
    shader::{CONSTANTS_REACH, RAW_BYTE_LIMIT, Shader},
};
use std::{cell::RefCell, collections::BTreeMap};

#[derive(Clone, Copy)]
struct Target {
    slot: u8,
    dword: u32,
    end: u32,
}

fn target(hash: u64) -> Option<Target> {
    let (slot, entry, end) = match hash {
        0x89a6_2261_7919_c92a
        | 0x9037_76ba_469c_8bac
        | 0xa6a6_702e_5c2a_8ba9
        | 0xadc5_c689_b055_2cc2
        | 0xdf4b_2c77_98c1_4c90
        | 0xfe66_0f2d_6d57_de76 => (0, 28, 1320),
        0x9b33_0a4c_15bc_3e97 | 0xff2a_fa5e_9a46_0ff0 => (0, 17, 640),
        // The bounded offscreen replay has the same listed-shift shape.
        0xcf43_bdbf_c75c_9296 | 0xea2e_adde_5509_0b27 => (1, 4, 128),
        _ => return None,
    };
    Some(Target {
        slot,
        dword: entry * 8,
        end,
    })
}

struct Request {
    hash: u64,
    target: Target,
    user: Vec<UserData>,
    result: Option<(ConstantView, usize)>,
}

thread_local! {
    static REQUEST: RefCell<Option<Request>> = const { RefCell::new(None) };
}

/// Translate a fresh mesh companion. The caller must pin the input and
/// verify the control ABI. Bind t225 only after proving the selected table
/// word, zero ordinary shift, descriptor bounds and full original view span.
pub fn with_mesh_constants(
    hash: u64,
    user: &[UserData],
    translate: impl FnOnce() -> Option<HostShader>,
) -> Option<(HostShader, ResolvedWord, ConstantView, usize)> {
    let target = target(hash)?;
    if REQUEST.with_borrow(Option::is_some) {
        return None;
    }
    struct Scope;
    impl Drop for Scope {
        fn drop(&mut self) {
            REQUEST.replace(None);
        }
    }
    let _scope = Scope;
    REQUEST.replace(Some(Request {
        hash,
        target,
        user: user.to_vec(),
        result: None,
    }));
    let mut shader = translate()?;
    let (view, reads) = REQUEST.take()?.result?;
    if shader.root_srvs.contains(&CONSTANT_SRV) || shader.user_data != user {
        return None;
    }
    shader.root_srvs.push(CONSTANT_SRV);
    let word = ResolvedWord {
        slot: target.slot,
        dword: target.dword,
        needs_bias: true,
        index: 0,
    };
    Some((shader, word, view, reads))
}

impl Check<'_> {
    // Recognize both the original carry-safe scalar and a contiguous read
    // from the guarded mesh_rows fast path. No direct pointer can be used
    // until the host proves that neither the add nor the clamp is active.
    fn mesh_literal(&self, addr: V) -> Option<(V, u32)> {
        let byte = self.unclamped(addr)?;
        match self.op(byte)? {
            &Op::Bin(Bin::Add, bias, k) => Some((bias, self.k(k)?)),
            &Op::Select(carry, k, sum) if self.k(k).is_some() => {
                let &Op::Bin(Bin::Add, literal, bias) = self.op(sum)? else {
                    return None;
                };
                let &Op::Cmp(pred::IULT, result, origin) = self.op(carry)? else {
                    return None;
                };
                ((literal, result, origin) == (k, sum, bias)).then_some((bias, self.k(k)?))
            }
            _ => Some((byte, 0)),
        }
    }

    fn mesh_origin(
        &self,
        base: V,
        handle: V,
        target: Target,
        user: &[UserData],
    ) -> Option<ResolvedOrigin> {
        let (word, ordinary) = self.descriptor(base, handle)?;
        // The table entry and its original shift must both use a direct
        // component-zero bitcast, without helper or first-lane changes.
        let (load, _, None) = self.resolved_extract(word, true)? else {
            return None;
        };
        let (tables, addr) = self.raw(V::Inst(load), 1)?;
        self.root(tables, &[11, 0], SLOT_TABLES.into(), ROOT_CBV_SPACE, 0)?;
        if self.resolved_key(addr, user, 64)? != (target.slot, target.dword) {
            return None;
        }
        let (load, _, None) = self.resolved_extract(ordinary, true)? else {
            return None;
        };
        let (shifts, byte) = self.raw(V::Inst(load), 1)?;
        self.root(shifts, &[11, 0], SLOT_SHIFTS.into(), ROOT_CBV_SPACE, 0)?;
        let index = self.bin(self.unclamped(byte)?, Bin::Shl, 2)?;
        if self.min(index)? != (word, 2_097_151) {
            return None;
        }
        let id = self.annotated(handle, &[11, 0])?;
        let &[bounded, ..] = self.call(id, "dx.op.createHandleFromHeap", 218)? else {
            return None;
        };
        let (selected, limit) = self.min(bounded)?;
        let &Op::Select(_, inline, _) = self.op(selected)? else {
            return None;
        };
        Some(ResolvedOrigin {
            index: 0,
            inline_slot: self.k(inline)?,
            limit,
        })
    }

    fn mesh_payload(&self, target: Target, user: &[UserData]) -> Option<Payload> {
        if self.0.stores_to_buffers() {
            return None;
        }
        let mut sites = Vec::new();
        let mut masks = BTreeMap::new();
        let mut origin = None;
        let mut end = 0;
        for &id in self.0.blocks.iter().flat_map(|b| &b.body) {
            let Some(((handle, addr), mask)) = [1u64, 3, 7, 15]
                .into_iter()
                .find_map(|mask| self.raw(V::Inst(id), mask).map(|read| (read, mask)))
            else {
                continue;
            };
            let Some((base, byte)) = self.mesh_literal(addr) else {
                continue;
            };
            let Some(view) = self.mesh_origin(base, handle, target, user) else {
                continue;
            };
            if !byte.is_multiple_of(4)
                || CONSTANTS_REACH + u64::from(byte) > u64::from(RAW_BYTE_LIMIT)
                || origin.is_some_and(|old| old != view)
            {
                return None;
            }
            end = end.max(byte.checked_add(4 * mask.count_ones())?);
            origin = Some(view);
            sites.push((id, 0, byte));
            masks.insert(id, mask.count_ones());
        }
        // A status check or whole-result use is not interchangeable with
        // a root SRV load, even when every component is in bounds.
        let mut valid = true;
        for b in &self.0.blocks {
            for &id in b.phis.iter().chain(&b.body) {
                let op = &self.0.insts[id as usize].op;
                for_each_operand(op, |v| {
                    if let V::Inst(i) = v
                        && let Some(&width) = masks.get(&i)
                    {
                        valid &= matches!(op, Op::Extract(raw, lane) if *raw == v && *lane < width);
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(i), ..)) = b.term {
                valid &= !masks.contains_key(&i);
            }
        }
        if !valid || end != target.end {
            return None;
        }
        Some(Payload {
            views: vec![ConstantView {
                origin: origin?,
                end,
            }],
            sites,
        })
    }
}

impl Shader {
    pub(in crate::emit) fn mesh_constants(&mut self, passes: u32) {
        REQUEST.with_borrow_mut(|request| {
            let Some(r) = request else { return };
            let hash = std::mem::take(&mut r.hash);
            r.result = None;
            if hash == 0
                || hash != by_hash::current_hash()
                || self.mesh.is_none()
                || self.pixel
                || passes & DEAD == 0
            {
                return;
            }
            if let Some(mut body) = Check(&self.m).mesh_payload(r.target, &r.user) {
                let reads = body.sites.len();
                if self.bind_payload(&mut body) {
                    r.result = Some((body.views[0], reads));
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        RootType,
        emit::bitcode::{Attr, Cast},
    };

    const HASH: u64 = 0xcf43_bdbf_c75c_9296;
    const USER: UserData = UserData {
        slot: 1,
        index: 9,
        dword: 0,
        root: RootType::Table,
    };

    fn load(s: &mut Shader, handle: V, address: V, mask: u8) -> V {
        let args = [
            handle,
            address,
            s.m.undef(s.t.i32),
            s.m.i8(mask),
            s.m.i32(4),
        ];
        s.op(
            s.entry,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &args,
        )
    }

    fn word(s: &mut Shader, slot: u8, address: V) -> V {
        let h = s.root_srv_handle(slot);
        let v = load(s, h, address, 1);
        let x = s.m.extract(s.entry, v, 0);
        s.m.cast(s.entry, Cast::Bitcast, x, s.t.i32)
    }

    // Include the guarded scalar, grouped vector and a dynamic read
    // through exactly the same heap handle. Only the first two may move.
    fn fixture(change: &str) -> Shader {
        let mut s = Shader::new(false);
        let b = s.entry;
        let (zero, no, two) = (s.m.i32(0), s.m.bool(false), s.m.i32(2));
        let cbv = s.m.i8(2);
        let binding = s.m.aggregate(s.t.bind, &[zero, zero, zero, cbv]);
        let cb = s.op(
            b,
            "createHandleFromBinding",
            Attr::ReadNone,
            s.t.handle,
            217,
            &[binding, zero, no],
        );
        let cb = s.annotate(b, cb, 13, 64);
        let row = s.op(
            b,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            s.t.cbuf_ret,
            59,
            &[cb, two],
        );
        let base = s.m.extract(b, row, 1);
        let offset = s.m.i32(if change == "entry" { 160 } else { 128 });
        let byte = s.m.bin(b, Bin::Add, base, offset);
        let five = s.m.i32(5);
        let entry = s.m.bin(b, Bin::LShr, byte, five);
        let addr = s.m.bin(b, Bin::Shl, entry, two);
        let value = word(&mut s, SLOT_TABLES, addr);
        let last = s.m.i32(if change == "shift limit" {
            2_097_150
        } else {
            2_097_151
        });
        let idx = s.op(
            b,
            "binary.i32",
            Attr::ReadNone,
            s.t.i32,
            40,
            &[if change == "shift index" { base } else { value }, last],
        );
        let addr = s.m.bin(b, Bin::Shl, idx, two);
        let shift = word(
            &mut s,
            if change == "shift root" {
                SLOT_TABLES
            } else {
                SLOT_SHIFTS
            },
            addr,
        );
        let bit = s.m.i32(31);
        let high = s.m.bin(b, Bin::LShr, value, bit);
        let inline = s.m.cmp(b, pred::NE, high, zero);
        let four = s.m.i32(if change == "scale" { 3 } else { 4 });
        let scaled = s.m.bin(b, Bin::Shl, value, four);
        let bias = s.m.select(b, inline, scaled, shift);
        let direct = s.m.i32(606_783);
        let slot = s.m.select(b, inline, direct, value);
        let last = s.m.i32(999_999);
        let slot = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[slot, last]);
        let varying = s.m.bool(change == "varying");
        let heap = s.op(
            b,
            "createHandleFromHeap",
            Attr::ReadNone,
            s.t.handle,
            218,
            &[slot, no, varying],
        );
        let handle = s.annotate(b, heap, 11, 0);
        let literal = s.m.i32(16);
        let sum = s.m.bin(b, Bin::Add, literal, bias);
        let overflow = s.m.cmp(b, pred::IULT, sum, bias);
        let guard = s.m.select(
            b,
            overflow,
            if change == "carry" { zero } else { literal },
            sum,
        );
        let scalar = load(&mut s, handle, guard, 1);
        s.m.extract(b, scalar, 0);
        let k = s.m.i32(if change == "tail" { 116 } else { 112 });
        let addr = s.m.bin(b, Bin::Add, bias, k);
        let vector = load(&mut s, handle, addr, 15);
        s.m.extract(b, vector, if change == "status" { 4 } else { 3 });
        let addr = s.m.bin(b, Bin::Add, bias, base);
        let data = load(&mut s, handle, addr, 1);
        s.m.extract(b, data, 0);
        s.m.terminate(b, Term::Ret);
        s
    }

    #[test]
    fn mesh_root_replaces_only_proven_reads_including_the_vector_tail() {
        let mut s = fixture("");
        let mut plan = Check(&s.m)
            .mesh_payload(target(HASH).unwrap(), &[USER])
            .unwrap();
        assert_eq!(
            plan.views,
            [ConstantView {
                origin: ResolvedOrigin {
                    index: 0,
                    inline_slot: 606_783,
                    limit: 999_999
                },
                end: 128,
            }]
        );
        assert_eq!(plan.sites.len(), 2);
        assert!(s.bind_payload(&mut plan));
        let check = Check(&s.m);
        let srv = s
            .root_srvs
            .iter()
            .find(|&&(slot, _)| slot == CONSTANT_SRV)
            .unwrap()
            .1;
        let mut seen = Vec::new();
        let mut bounded = 0;
        for &id in &s.m.blocks[s.entry].body {
            for mask in [1, 15] {
                if let Some((handle, addr)) = check.raw(V::Inst(id), mask) {
                    if handle == srv {
                        seen.push((mask, check.k(addr).unwrap()));
                    } else {
                        bounded += 1;
                    }
                }
            }
        }
        assert_eq!(seen, [(1, 16), (15, 112)]);
        assert_eq!(bounded, 3); // t252, t253 and the dynamic data load
    }

    #[test]
    fn refuse_mismatched_metadata_or_shifts_and_leave_uncertain_reads_bounded() {
        let t = target(HASH).unwrap();
        for change in [
            "entry",
            "shift limit",
            "shift index",
            "shift root",
            "scale",
            "varying",
            "status",
            "tail",
        ] {
            assert!(
                Check(&fixture(change).m).mesh_payload(t, &[USER]).is_none(),
                "{change}"
            );
        }
        let s = fixture("carry");
        let check = Check(&s.m);
        assert_eq!(check.mesh_payload(t, &[USER]).unwrap().sites.len(), 1);
        assert!(check.mesh_payload(t, &[]).is_none());
        assert!(check.mesh_payload(t, &[USER, USER]).is_none());
        assert!(
            check
                .mesh_payload(t, &[UserData { slot: 0, ..USER }])
                .is_none()
        );
        assert!(with_mesh_constants(0, &[], || panic!()).is_none());
        assert!(
            with_mesh_constants(HASH, &[USER], || {
                assert!(with_mesh_constants(HASH, &[USER], || panic!()).is_none());
                None
            })
            .is_none()
        );
        assert!(REQUEST.with_borrow(Option::is_none));
    }
}
