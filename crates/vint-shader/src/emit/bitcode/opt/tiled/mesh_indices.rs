//! Keep the original group request and invalid-count fallback. A single
//! primitive export is sufficient if the zero-index and ordinary routes
//! cannot both fire for the same thread. Two sites can force the driver to
//! stage every vertex and index through LDS, even for identity indices.

use super::{Bin, Check, Exchange, MdDef, Module, Op, Term, V, for_each_operand, pred};

pub(super) const PROGRAMS: [u64; 7] = [
    0x0f50_af1b_e363_3c5d,
    0x3a08_7a87_f2a2_ad3c,
    0x4174_6154_e104_5330,
    0x8ded_0d53_f8c5_1e1f,
    0x8f69_0b0f_5dbb_ce02,
    0x9bfc_2a16_c35c_b95b,
    0xf2d1_a68d_d857_8797,
];

pub(super) struct Join {
    fallback: usize,
    ordinary: usize,
    exit: usize,
    store: u32,
    zero: V,
    indices: [V; 3],
}

impl Check<'_> {
    // The only flag writer is flat thread zero. When it sets the flag,
    // its own wave requests exactly (1, 1). Require all three broadcasts
    // in one straight-line block. The invalid predicate is wave-uniform
    // there and its selects both choose one, irrespective of which lane
    // supplies the broadcast. No equality across waves is needed.
    fn single_fallback(&self, x: &Exchange) -> Option<()> {
        let &Op::Bin(Bin::Or, shifted, vertices) = self.op(x.packed)? else {
            return None;
        };
        let primitives = self.bin(shifted, Bin::Shl, 12)?;
        self.mesh_broadcast_count(vertices, x.invalid)?;
        self.mesh_broadcast_count(primitives, x.invalid)?;
        let &Op::Cmp(pred::EQ, masked, one) = self.op(x.invalid)? else {
            return None;
        };
        let &Op::Bin(Bin::And, mask, lane) = self.op(masked)? else {
            return None;
        };
        let &[_] = self.call(lane, "dx.op.waveReadLaneFirst.i32", 118)? else {
            return None;
        };
        let body = &self.0.blocks[x.header].body;
        (self.k(one)? == 1
            && self.k(mask)? == 1
            && [lane, vertices, primitives]
                .iter()
                .all(|v| matches!(v, V::Inst(id) if body.contains(id))))
        .then_some(())
    }

    pub(super) fn index_join(&self) -> Option<Join> {
        self.index_join_with(super::suffix::active())
    }

    pub(super) fn index_join_with(&self, suffix: bool) -> Option<Join> {
        let m = self.0;
        let x = self.exchange()?;
        self.single_fallback(&x)?;
        let preds = &x.tree.preds;
        let commit = x.set.block;
        let &[_, primitives] = self.call(V::Inst(x.set.id), "dx.op.setMeshOutputCounts", 168)?
        else {
            return None;
        };
        let Term::CondBr(test, fallback, gate) = m.blocks[commit].term? else {
            return None;
        };
        let &Op::Bin(Bin::And, flagged, inside) = self.op(test)? else {
            return None;
        };
        let &Op::Cmp(pred::NE, flag, zero) = self.op(flagged)? else {
            return None;
        };
        let &Op::Cmp(pred::IULT, flat, bound) = self.op(inside)? else {
            return None;
        };
        let dummy = &m.blocks[fallback];
        let &[clear] = dummy.body.as_slice() else {
            return None;
        };
        if flag != V::Inst(x.flag.id)
            || self.k(zero)? != 0
            || !self
                .call(flat, "dx.op.flattenedThreadIdInGroup.i32", 96)?
                .is_empty()
            || bound != primitives
            || preds[fallback] != [commit]
            || !dummy.phis.is_empty()
            || !matches!(dummy.term, Some(Term::Br(to)) if to == gate)
            || self.call(V::Inst(clear), "dx.op.emitIndices", 169)? != [flat, zero, zero, zero]
        {
            return None;
        }

        // The fallback tests flat < committed primitive count, so only
        // the flag writer can take it. That same thread necessarily skips
        // the other export via the identical invalid SSA predicate. Its
        // only newly bypassed work is this pure comparison and select.
        let select = &m.blocks[gate];
        let (cmp, skip_if) = match select.body.as_slice() {
            &[cmp, skip] => (cmp, skip),
            &[skip] if suffix => (super::suffix::existing_test(self, &x, skip)?, skip),
            _ => return None,
        };
        let Term::CondBr(choice, skip, ordinary) = select.term? else {
            return None;
        };
        let &Op::Select(test, invalid, yes) = self.op(choice)? else {
            return None;
        };
        let arm = &m.blocks[ordinary];
        let Term::Br(exit) = arm.term? else {
            return None;
        };
        let off = &m.blocks[skip];
        if !select.phis.is_empty()
            || preds[gate].len() != 2
            || !preds[gate].contains(&commit)
            || !preds[gate].contains(&fallback)
            || choice != V::Inst(skip_if)
            || test != V::Inst(cmp)
            || !matches!(self.op(test), Some(Op::Cmp(pred::IUGT, ..)))
            || invalid != x.invalid
            || m.int_k(yes) != Some((1, 1))
            || preds[skip] != [gate]
            || preds[ordinary] != [gate]
            || !off.phis.is_empty()
            || !off.body.is_empty()
            || !matches!(off.term, Some(Term::Br(to)) if to == exit)
            || !arm.phis.is_empty()
            || !m.blocks[exit].phis.is_empty()
        {
            return None;
        }
        let &store = arm.body.last()?;
        let &[index, a, b, c] = self.call(V::Inst(store), "dx.op.emitIndices", 169)? else {
            return None;
        };
        if index != flat {
            return None;
        }

        // The new edge bypasses the gate on the zero route. Its values
        // must not reach a later consumer, even through a phi or metadata.
        let local = |v| matches!(v, V::Inst(i) if [skip_if, clear, store].contains(&i)
            || (i == cmp && select.body.len() == 2));
        if m.mds
            .iter()
            .any(|md| matches!(md, MdDef::Value(_, v) if local(*v)))
        {
            return None;
        }
        let mut emits = 0;
        for &block in &x.tree.order {
            let scope = &m.blocks[block];
            let outside = block != gate && block != ordinary;
            if outside && matches!(scope.term, Some(Term::CondBr(v, ..)) if local(v)) {
                return None;
            }
            for &id in scope.phis.iter().chain(&scope.body) {
                let op = &m.insts[id as usize].op;
                if matches!(op, Op::Call(f, _) if m.funcs[*f as usize].name == "dx.op.emitIndices")
                {
                    emits += 1;
                }
                if outside {
                    let mut escape = false;
                    for_each_operand(op, |v| escape |= local(v));
                    if escape {
                        return None;
                    }
                }
            }
        }
        (emits == 2).then_some(Join {
            fallback,
            ordinary,
            exit,
            store,
            zero,
            indices: [a, b, c],
        })
    }
}

impl Join {
    pub(super) fn apply(self, m: &mut Module) {
        // No second optimizer pass after DEAD. Reuse the original declaration
        // and the same physical primitive index. Each lane still exports
        // exactly once on either active route and never on the skip route.
        let merge = m.new_block();
        let indices = self.indices.map(|value| {
            let phi = m.phi(merge, m.type_of(value));
            m.set_phi(
                phi,
                vec![(self.zero, self.fallback), (value, self.ordinary)],
            );
            phi
        });
        let Op::Call(_, args) = &mut m.insts[self.store as usize].op else {
            unreachable!()
        };
        args[2..].copy_from_slice(&indices);
        m.blocks[self.fallback].body.clear();
        m.blocks[self.ordinary].body.pop();
        m.blocks[merge].body.push(self.store);
        m.terminate(self.fallback, Term::Br(merge));
        m.terminate(self.ordinary, Term::Br(merge));
        m.terminate(merge, Term::Br(self.exit));
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::emit::shader::Shader;

    pub(in super::super) fn pair(change: &str) -> Shader {
        // This fixture uses a bad-count test that can be true for the
        // packed data. The ordinary early allocation proof must fail.
        let (mut s, _) = super::super::tests::fixture("invalid");
        let m = &mut s.m;
        let check = Check(m);
        let x = check.exchange().unwrap();
        let commit = x.set.block;
        let Term::CondBr(exported, fallback, normal) = m.blocks[commit].term.unwrap() else {
            panic!()
        };
        let Term::Br(exit) = m.blocks[normal].term.unwrap() else {
            panic!()
        };
        let &[vertices, primitives] = check
            .call(V::Inst(x.set.id), "dx.op.setMeshOutputCounts", 168)
            .unwrap()
        else {
            panic!()
        };
        let dummy = m.blocks[fallback].body[0];
        let flat = check
            .call(V::Inst(dummy), "dx.op.emitIndices", 169)
            .unwrap()[0];
        let &Op::Bin(Bin::Or, _, v) = check.op(x.packed).unwrap() else {
            panic!()
        };
        let &[V::Inst(v_select)] = check.call(v, "dx.op.waveReadLaneFirst.i32", 118).unwrap()
        else {
            panic!()
        };
        let &Op::Cmp(_, V::Inst(mask), _) = check.op(x.invalid).unwrap() else {
            panic!()
        };
        let gate = m.new_block();
        let skip = m.new_block();
        let yes = m.bool(change != "inverted gate");
        let zero = m.i32(0);
        let one = m.i32(1);
        let inside = m.cmp(
            commit,
            pred::IULT,
            flat,
            if change == "vertex bound" {
                vertices
            } else {
                primitives
            },
        );
        let first = m.bin(commit, Bin::And, exported, inside);
        m.terminate(
            commit,
            Term::CondBr(
                if change == "unbounded" {
                    exported
                } else {
                    first
                },
                fallback,
                gate,
            ),
        );
        m.terminate(fallback, Term::Br(gate));
        let allowed = m.cmp(gate, pred::IUGT, primitives, flat);
        let invalid = if change == "wrong gate" {
            exported
        } else {
            x.invalid
        };
        let bypass = m.select(gate, allowed, invalid, yes);
        m.terminate(gate, Term::CondBr(bypass, skip, normal));
        m.terminate(skip, Term::Br(exit));
        match change {
            "wrong fallback" | "wrong index" => {
                let Op::Call(_, args) = &mut m.insts[dummy as usize].op else {
                    panic!()
                };
                args[if change == "wrong fallback" { 4 } else { 1 }] = one;
            }
            "extra work" => {
                m.bin(fallback, Bin::Add, flat, one);
            }
            "escape" => {
                m.select(exit, allowed, one, zero);
            }
            "phi" => {
                let value = m.phi(exit, s.t.i32);
                m.set_phi(value, vec![(one, normal), (zero, skip)]);
            }
            "wrong default" => {
                let Op::Select(_, t, _) = &mut m.insts[v_select as usize].op else {
                    panic!()
                };
                *t = zero;
            }
            "no broadcast" => {
                let Op::Bin(_, _, lane) = &mut m.insts[mask as usize].op else {
                    panic!()
                };
                *lane = flat;
            }
            "third export" => {
                let id = m.blocks[normal].body[0];
                m.blocks[normal].body.push(id);
            }
            _ => {}
        }
        s
    }

    #[test]
    fn one_index_export_keeps_the_zero_fallback_and_actual_triangle() {
        let mut s = pair("");
        let m = &mut s.m;
        let check = Check(m);
        assert!(check.allocation().is_none());
        let plan = check.index_join().unwrap();
        let (fallback, ordinary, exit, store) =
            (plan.fallback, plan.ordinary, plan.exit, plan.store);
        let (zero, indices) = (plan.zero, plan.indices);
        let flat = check
            .call(V::Inst(store), "dx.op.emitIndices", 169)
            .unwrap()[0];
        let merge = m.blocks.len();
        plan.apply(m);
        assert!(Check(m).exchange().is_some());
        for block in [fallback, ordinary] {
            assert!(matches!(m.blocks[block].term, Some(Term::Br(to)) if to == merge));
        }
        assert!(matches!(m.blocks[merge].term, Some(Term::Br(to)) if to == exit));
        assert_eq!(m.blocks[merge].body, [store]);
        let owners = m
            .blocks
            .iter()
            .flat_map(|b| &b.body)
            .filter(|&&id| {
                Check(m)
                    .call(V::Inst(id), "dx.op.emitIndices", 169)
                    .is_some()
            })
            .count();
        assert_eq!(owners, 1);
        let check = Check(m);
        let args = check
            .call(V::Inst(store), "dx.op.emitIndices", 169)
            .unwrap();
        assert_eq!(args[0], flat);
        for (&v, original) in args[1..].iter().zip(indices) {
            let Op::Phi(inputs) = check.op(v).unwrap() else {
                panic!()
            };
            assert_eq!(inputs.as_slice(), [(zero, fallback), (original, ordinary)]);
        }
    }

    #[test]
    fn rejects_overlapping_exports_altered_counts_and_bypassed_values() {
        for change in [
            "vertex bound",
            "unbounded",
            "wrong gate",
            "inverted gate",
            "wrong fallback",
            "wrong index",
            "extra work",
            "escape",
            "phi",
            "wrong default",
            "no broadcast",
            "third export",
        ] {
            let s = pair(change);
            assert!(Check(&s.m).index_join().is_none(), "{change}");
        }
    }
}
