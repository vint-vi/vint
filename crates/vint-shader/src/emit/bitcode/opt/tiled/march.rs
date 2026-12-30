//! Reuse immutable inputs of the two classified volume marches.
//!
//! A first-lane read normally depends on the active lanes. These shaders
//! repeatedly broadcast the same user-data, table and raw SRV words in
//! branches of the march. When every lane has the identical word, changing
//! the first active lane cannot change that broadcast. Keep its earliest
//! dominating occurrence. No read is introduced, moved, widened or unguarded.

use super::{
    Bin, Cast, Const, DEAD, Effect, FIXED, FOLD, InstSet, Lookup, Module, Op, REUSE,
    ROOT_CBV_SPACE, SLOT_SHIFTS, SLOT_TABLES, Term, V, for_each_operand, map_operands, pred,
    resolve,
};
use crate::emit::{self, by_hash, lower, shader::USER_DATA_SPACE};
use std::sync::OnceLock;

const CLASS_3: u64 = 0x915e_d81e_a580_a276;
const CLASS_19: u64 = 0x87df_9971_1607_dd60;
const REQUIRED: u32 = DEAD | FOLD | REUSE | FIXED;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Mode {
    All = 1,
    Scalar = 2,
}

fn enabled(value: &str, passes: u32, amd: bool, rdna: bool) -> Option<Mode> {
    if passes & REQUIRED != REQUIRED || !amd || !rdna {
        return None;
    }
    match value {
        "1" => Some(Mode::All),
        "2" => Some(Mode::Scalar),
        _ => None,
    }
}

fn selected(hash: u64) -> Option<Mode> {
    if !cfg!(test) || !matches!(hash, CLASS_3 | CLASS_19) {
        return None;
    }
    static ASKED: OnceLock<String> = OnceLock::new();
    enabled(
        ASKED.get_or_init(|| std::env::var("VINT_NATIVE_MARCH").unwrap_or_default()),
        emit::shader_opt(),
        emit::host_is_amd_vendor(),
        lower::tiled_rdna(),
    )
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    let Some(mode) = selected(hash) else {
        return false;
    };
    f.u64(13);
    f.u8(mode as u8);
    f.list(
        blake3::hash(include_bytes!("march.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Proof {
    Unknown,
    Word,
    UserBinding,
    User,
    ViewBinding,
    Raw,
    Words(u8),
}

impl Module {
    pub(in crate::emit) fn march(&mut self, passes: u32) {
        if let Some(mode) = selected(by_hash::current_hash())
            && passes & REQUIRED == REQUIRED
        {
            // Keep the declaration table intact until Shader::finish.
            self.optimise(passes & !DEAD);
            self.reuse_march_inputs(mode);
        }
    }

    // A raw SRV can alias a writable buffer, including through the shared
    // heap view. Require the entire program to write only textures. Also
    // exclude non-uniform heap indices so a size query never shares its
    // index with a uniform handle (see Module::heap_index_kinds).
    fn march_read_only_buffers(&self) -> bool {
        let effects = self.effects();
        self.blocks.iter().flat_map(|b| &b.body).all(|&i| {
            if let Op::Call(f, args) = &self.insts[i as usize].op {
                let name = self.funcs[*f as usize].name.as_str();
                if name == "dx.op.createHandleFromHeap" {
                    return matches!(args.as_slice(), [_, _, _, flag] if self.int_k(*flag) == Some((1, 0)));
                }
                if name == "dx.op.textureStore.f32" || name == "dx.op.textureStore.i32" {
                    return true;
                }
            }
            self.class(&effects, i) != Effect::Writes
        })
    }

    fn march_fields(&self, value: V, expected: &[u32]) -> bool {
        let V::Const(c) = value else { return false };
        let Const::Aggregate(fields) = &self.consts[c as usize].1 else {
            return false;
        };
        fields.len() == expected.len()
            && fields.iter().zip(expected).all(|(&field, &n)| {
                self.int_k(V::Const(field))
                    .is_some_and(|(_, x)| x == u64::from(n))
            })
    }

    // Prove dispatch-wide equality from the roots outward. No phi, lane
    // input, texture access, arithmetic on floats or other wave operation
    // can seed a proof. In particular, a broadcast alone proves nothing.
    fn march_proof(&self, i: u32, known: &[Proof], mode: Mode) -> Proof {
        use Proof::*;
        let kind = |v| match v {
            V::Inst(k) => known[k as usize],
            V::Const(k) if matches!(self.consts[k as usize].1, Const::Int(_)) => Word,
            _ => Unknown,
        };
        let word = |v| kind(v) == Word;
        let k = |v| self.int_k(v);
        let inst = &self.insts[i as usize];
        match &inst.op {
            Op::Cast(Cast::Bitcast, v) if word(*v) => Word,
            Op::Bin(op, a, b)
                if self.int_bits(inst.ty) == Some(32)
                    && word(*a)
                    && word(*b)
                    && match op {
                        Bin::Add | Bin::Sub | Bin::Mul | Bin::And | Bin::Or | Bin::Xor => true,
                        Bin::Shl | Bin::LShr | Bin::AShr => matches!(k(*b), Some((32, 0..32))),
                        _ => false,
                    } =>
            {
                Word
            }
            Op::Cmp(pred::EQ..=pred::SLE, a, b) if word(*a) && word(*b) => Word,
            Op::Select(c, t, f) if word(*c) && word(*t) && word(*f) => Word,
            Op::Extract(a, n)
                if *n < 4 && matches!(kind(*a), Words(mask) if mask & (1u8 << *n) != 0) =>
            {
                Word
            }
            Op::Call(f, args) => {
                let Some((&op, args)) = args.split_first() else {
                    return Unknown;
                };
                match (self.funcs[*f as usize].name.as_str(), k(op), args) {
                    ("dx.op.createHandleFromBinding", Some((32, 217)), &[bind, index, flag])
                        if k(flag) == Some((1, 0)) =>
                    {
                        if k(index) == Some((32, 0))
                            && self.march_fields(bind, &[0, 0, USER_DATA_SPACE, 2])
                        {
                            return UserBinding;
                        }
                        for slot in [SLOT_TABLES, SLOT_SHIFTS].map(u32::from) {
                            if k(index) == Some((32, u64::from(slot)))
                                && self.march_fields(bind, &[slot, slot, ROOT_CBV_SPACE, 0])
                            {
                                return ViewBinding;
                            }
                        }
                        Unknown
                    }
                    ("dx.op.createHandleFromHeap", Some((32, 218)), &[index, sampler, varying])
                        if word(index)
                            && k(sampler) == Some((1, 0))
                            && k(varying) == Some((1, 0)) =>
                    {
                        ViewBinding
                    }
                    ("dx.op.annotateHandle", Some((32, 216)), &[handle, props]) => {
                        match kind(handle) {
                            UserBinding if self.march_fields(props, &[13, 32]) => User,
                            ViewBinding if self.march_fields(props, &[11, 0]) => Raw,
                            _ => Unknown,
                        }
                    }
                    ("dx.op.cbufferLoadLegacy.i32", Some((32, 59)), &[handle, row])
                        if kind(handle) == User && matches!(k(row), Some((32, 0 | 1))) =>
                    {
                        Words(15)
                    }
                    (
                        "dx.op.rawBufferLoad.f32" | "dx.op.rawBufferLoad.i32",
                        Some((32, 139)),
                        &[handle, byte, V::Const(offset), mask, align],
                    ) if kind(handle) == Raw
                        && word(byte)
                        && matches!(self.consts[offset as usize].1, Const::Undef)
                        && k(align) == Some((32, 4)) =>
                    {
                        match k(mask) {
                            Some((8, 1)) => Words(1),
                            Some((8, m @ (3 | 7 | 15))) if mode == Mode::All => Words(m as u8),
                            _ => Unknown,
                        }
                    }
                    ("dx.op.binary.i32", Some((32, 40)), &[a, b]) if word(a) && word(b) => Word,
                    (
                        "dx.op.waveReadLaneFirst.i32" | "dx.op.waveReadLaneFirst.f32",
                        Some((32, 118)),
                        &[input],
                    ) if word(input) => Word,
                    _ => Unknown,
                }
            }
            _ => Unknown,
        }
    }

    // Keep the repeated float vectors local in scalar mode. Skipping only
    // the vector read is insufficient: merging an address broadcast could
    // let the ordinary FIXED pass share that read across the same branches.
    // Protect its operands too, including any shared address calculations.
    fn march_vector_inputs(&self) -> Vec<bool> {
        let mut protect = vec![false; self.insts.len()];
        let mut todo = Vec::new();
        for &i in self.blocks.iter().flat_map(|b| &b.body) {
            if let Op::Call(f, args) = &self.insts[i as usize].op
                && self.funcs[*f as usize]
                    .name
                    .starts_with("dx.op.rawBufferLoad.")
                && args.get(4).and_then(|&v| self.int_k(v)) != Some((8, 1))
            {
                todo.push(i);
            }
        }
        while let Some(i) = todo.pop() {
            if std::mem::replace(&mut protect[i as usize], true) {
                continue;
            }
            for_each_operand(&self.insts[i as usize].op, |v| {
                if let V::Inst(j) = v {
                    todo.push(j);
                }
            });
        }
        protect
    }

    fn reuse_march_inputs(&mut self, mode: Mode) -> usize {
        if self.blocks.is_empty() || !self.march_read_only_buffers() {
            return 0;
        }
        // Match exact typed instructions by the ordinary optimizer's keys,
        // including the full load mask, offset, clamp, and handle chain.
        // Undo only the subtree's additions before visiting a sibling.
        let tree = self.dominator_tree();
        let protect = (mode == Mode::Scalar).then(|| self.march_vector_inputs());
        let mut table = InstSet::default();
        let mut undo = Vec::new();
        let mut proof = vec![Proof::Unknown; self.insts.len()];
        let mut alias = vec![None; self.insts.len()];
        let mut reused = 0;
        enum Step {
            Enter(usize),
            Leave(usize),
        }
        let mut steps = vec![Step::Enter(0)];
        while let Some(step) = steps.pop() {
            let block = match step {
                Step::Enter(b) => b,
                Step::Leave(mark) => {
                    for (hash, id) in undo.drain(mark..) {
                        table.remove(hash, id);
                    }
                    continue;
                }
            };
            steps.push(Step::Leave(undo.len()));
            for &i in &self.blocks[block].body {
                let n = i as usize;
                map_operands(&mut self.insts[n].op, |v| resolve(&alias, v));
                proof[n] = self.march_proof(i, &proof, mode);
                if protect.as_ref().is_some_and(|excluded| excluded[n]) {
                    continue;
                }
                if proof[n] != Proof::Unknown {
                    match table.get_or_insert(&self.insts, &self.types, i) {
                        Lookup::Hit(v) => {
                            alias[n] = Some(v);
                            reused += 1;
                        }
                        Lookup::Inserted(hash) => undo.push((hash, i)),
                        Lookup::Unkeyable => {}
                    }
                }
            }
            steps.extend(tree.children[block].iter().rev().copied().map(Step::Enter));
        }
        // A back edge can refer to a value in a block visited later. Keep
        // both the incoming edge and the condition, changing only aliases.
        for b in &mut self.blocks {
            for &phi in &b.phis {
                map_operands(&mut self.insts[phi as usize].op, |v| resolve(&alias, v));
            }
            if let Some(Term::CondBr(v, t, f)) = b.term {
                b.term = Some(Term::CondBr(resolve(&alias, v), t, f));
            }
            b.body.retain(|&i| alias[i as usize].is_none());
        }
        reused
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{bitcode::Attr, shader::Shader};

    #[test]
    fn only_the_requested_pair_on_supported_hosts() {
        assert_eq!(enabled("1", REQUIRED, true, true), Some(Mode::All));
        assert_eq!(enabled("2", REQUIRED, true, true), Some(Mode::Scalar));
        for setting in ["", "0", "3", "true"] {
            assert_eq!(enabled(setting, REQUIRED, true, true), None);
        }
        for setting in ["1", "2"] {
            assert_eq!(enabled(setting, REQUIRED, false, true), None);
            assert_eq!(enabled(setting, REQUIRED, true, false), None);
            for missing in [DEAD, FOLD, REUSE, FIXED] {
                assert_eq!(enabled(setting, REQUIRED & !missing, true, true), None);
            }
        }
        assert_eq!(selected(0x7c14_19b5_888b_6d38), None); // Different class 4 loops.
    }

    fn raw(s: &mut Shader, b: usize, handle: V, byte: V, width: u8) -> V {
        let offset = s.m.undef(s.t.i32);
        let mask = s.m.i8(width);
        let align = s.m.i32(4);
        let data = s.op(
            b,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &[handle, byte, offset, mask, align],
        );
        let x = s.m.extract(b, data, 0);
        let value = s.op(
            b,
            "waveReadLaneFirst.f32",
            Attr::NoUnwind,
            s.t.f32,
            118,
            &[x],
        );
        s.m.cast(b, Cast::Bitcast, value, s.t.i32)
    }

    fn address(s: &mut Shader) -> V {
        let b = s.entry;
        let (zero, class, flag) = (s.m.i32(0), s.m.i8(2), s.m.bool(false));
        let binding = s.m.aggregate(s.t.bind, &[zero, zero, zero, class]);
        let id = s.op(
            b,
            "createHandleFromBinding",
            Attr::ReadNone,
            s.t.handle,
            217,
            &[binding, zero, flag],
        );
        let user = s.annotate(b, id, 13, 32);
        let row = s.m.i32(1);
        let data = s.op(
            b,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            s.t.cbuf_ret,
            59,
            &[user, row],
        );
        let word = s.m.extract(b, data, 1);
        let shift = s.m.i32(5);
        let index = s.m.bin(b, Bin::LShr, word, shift);
        let two = s.m.i32(2);
        s.m.bin(b, Bin::Shl, index, two)
    }

    fn chain(s: &mut Shader, b: usize, table: V, address: V, varying: bool) -> V {
        chain_width(s, b, table, address, varying, 15)
    }

    fn chain_width(s: &mut Shader, b: usize, table: V, address: V, varying: bool, mask: u8) -> V {
        let slot = raw(s, b, table, address, 1);
        let cap = s.m.i32(999999);
        let index = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[slot, cap]);
        let sampler = s.m.bool(false);
        let varying = s.m.bool(varying);
        let h = s.op(
            b,
            "createHandleFromHeap",
            Attr::ReadNone,
            s.t.handle,
            218,
            &[index, sampler, varying],
        );
        let h = s.annotate(b, h, 11, 0);
        let byte = s.m.i32(2400);
        raw(s, b, h, byte, mask)
    }

    fn count(m: &Module, name: &str) -> usize {
        m.blocks.iter().flat_map(|b| &b.body).filter(|&&i| {
            matches!(m.insts[i as usize].op, Op::Call(f, _) if m.funcs[f as usize].name == name)
        }).count()
    }

    #[test]
    fn scalar_mode_preserves_vector_addresses_through_normal_cleanup() {
        for mask in [3, 7, 15] {
            let mut s = Shader::new(false);
            let (a, b) = (s.entry, s.m.new_block());
            let addr = address(&mut s);
            let table = s.root_srv_handle(SLOT_TABLES);
            let scalar = s.m.i32(64);
            for block in [a, b] {
                chain_width(&mut s, block, table, addr, false, mask);
                raw(&mut s, block, table, scalar, 1);
            }
            s.m.terminate(a, Term::Br(b));
            s.m.terminate(b, Term::Ret);
            assert_eq!(count(&s.m, "dx.op.waveReadLaneFirst.f32"), 6);
            assert!(s.m.reuse_march_inputs(Mode::Scalar) > 0);
            // Only the independent single word and its broadcast merge.
            assert_eq!(count(&s.m, "dx.op.rawBufferLoad.f32"), 5);
            assert_eq!(count(&s.m, "dx.op.waveReadLaneFirst.f32"), 5);
            s.m.optimise(REUSE | FIXED);
            assert_eq!(count(&s.m, "dx.op.createHandleFromHeap"), 2);
            assert_eq!(count(&s.m, "dx.op.waveReadLaneFirst.f32"), 5);
            assert_eq!(s.m.reuse_march_inputs(Mode::Scalar), 0);
            assert!(s.m.reuse_march_inputs(Mode::All) > 0);
            assert_eq!(count(&s.m, "dx.op.createHandleFromHeap"), 1);
            assert_eq!(count(&s.m, "dx.op.waveReadLaneFirst.f32"), 3);
        }
    }

    #[test]
    fn a_dominating_table_and_srv_chain_survives_loop_back_edges() {
        let mut s = Shader::new(false);
        let entry = s.entry;
        let head = s.m.new_block();
        let body = s.m.new_block();
        let end = s.m.new_block();
        let addr = address(&mut s);
        let table = s.root_srv_handle(SLOT_TABLES);
        let first = chain(&mut s, entry, table, addr, false);
        s.m.terminate(entry, Term::Br(head));
        let phi = s.m.phi(head, s.t.i32);
        let zero = s.m.i32(0);
        let take = s.m.cmp(head, pred::NE, phi, zero);
        s.m.terminate(head, Term::CondBr(take, body, end));
        let again = chain(&mut s, body, table, addr, false);
        s.m.set_phi(phi, vec![(first, entry), (again, body)]);
        s.m.terminate(body, Term::Br(head));
        s.m.terminate(end, Term::Ret);
        assert_eq!(count(&s.m, "dx.op.waveReadLaneFirst.f32"), 4);
        assert!(s.m.reuse_march_inputs(Mode::All) > 0);
        assert_eq!(count(&s.m, "dx.op.waveReadLaneFirst.f32"), 2);
        assert_eq!(count(&s.m, "dx.op.rawBufferLoad.f32"), 2);
        assert_eq!(count(&s.m, "dx.op.createHandleFromHeap"), 1);
        let V::Inst(i) = phi else { unreachable!() };
        assert!(
            matches!(&s.m.insts[i as usize].op, Op::Phi(v) if v == &[(first, entry), (first, body)])
        );
        assert_eq!(s.m.reuse_march_inputs(Mode::All), 0);
    }

    #[test]
    fn sibling_reads_are_never_speculated_and_masks_are_distinct() {
        let mut s = Shader::new(false);
        let (entry, left, right) = (s.entry, s.m.new_block(), s.m.new_block());
        let ptr = s.m.global("lane", s.t.i32, 3);
        let lane = s.m.load(entry, ptr);
        let zero = s.m.i32(0);
        let cond = s.m.cmp(entry, pred::NE, lane, zero);
        let table = s.root_srv_handle(SLOT_SHIFTS);
        s.m.terminate(entry, Term::CondBr(cond, left, right));
        for b in [left, right] {
            raw(&mut s, b, table, zero, 1);
            raw(&mut s, b, table, zero, 15);
            s.m.terminate(b, Term::Ret);
        }
        // The two independent load masks can still share an address clamp.
        s.m.optimise(REUSE | FIXED);
        let before = s.m.write();
        assert_eq!(s.m.reuse_march_inputs(Mode::Scalar), 0);
        assert_eq!(s.m.reuse_march_inputs(Mode::All), 0);
        assert_eq!(s.m.write(), before);
    }

    #[test]
    fn varying_inputs_other_roots_and_mutation_remain_separate() {
        for kind in ["lane", "other", "nonuniform", "store", "buffer", "barrier"] {
            let mut s = Shader::new(false);
            let (a, b) = (s.entry, s.m.new_block());
            let table = s.root_srv_handle(if kind == "other" { 93 } else { SLOT_TABLES });
            let addr = if kind == "lane" {
                s.op(a, "waveGetLaneIndex", Attr::ReadNone, s.t.i32, 111, &[])
            } else {
                address(&mut s)
            };
            chain(&mut s, a, table, addr, kind == "nonuniform");
            if kind == "store" {
                let ptr = s.m.global("mutable", s.t.i32, 3);
                s.m.store(a, ptr, addr);
            } else if kind == "buffer" {
                let undef = s.m.undef(s.t.i32);
                let mask = s.m.i8(1);
                let align = s.m.i32(4);
                s.op(
                    a,
                    "rawBufferStore.i32",
                    Attr::NoUnwind,
                    s.t.void,
                    140,
                    &[table, addr, undef, addr, undef, undef, undef, mask, align],
                );
            } else if kind == "barrier" {
                let mode = s.m.i32(9);
                s.op(a, "barrier", Attr::NoUnwind, s.t.void, 80, &[mode]);
            }
            s.m.terminate(a, Term::Br(b));
            chain(&mut s, b, table, addr, false);
            s.m.terminate(b, Term::Ret);
            s.m.optimise(REUSE | FIXED);
            let before = s.m.write();
            assert_eq!(s.m.reuse_march_inputs(Mode::Scalar), 0, "{kind}");
            assert_eq!(s.m.reuse_march_inputs(Mode::All), 0, "{kind}");
            assert_eq!(s.m.write(), before, "{kind}");
        }
    }
}
