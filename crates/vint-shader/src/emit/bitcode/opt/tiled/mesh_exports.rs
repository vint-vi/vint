//! End the vertex attributes' live ranges at the transform's outgoing edge.
//! This only runs with a proven early count request. The two independent
//! output arrays have no reads in a mesh shader. Vertex stores can precede
//! index emission, but must retain their original lanes, values and order.

use super::{
    Bin, Cast, Check, Const, MdDef, Module, Op, Plan, Term, V, dominates, for_each_operand,
    map_operands,
};

pub(super) struct VertexExports {
    stores: usize,
    active: usize,
    late: usize,
    skip: usize,
    remap: Vec<Option<V>>,
}

fn empty_edge(m: &Module, b: usize) -> Option<usize> {
    let block = &m.blocks[b];
    let Term::Br(to) = block.term? else {
        return None;
    };
    (block.body.is_empty() && block.phis.is_empty()).then_some(to)
}

fn vertex_call(m: &Module, op: &Op) -> bool {
    matches!(op, Op::Call(f, _) if matches!(m.funcs[*f as usize].name.as_str(),
        "dx.op.storeVertexOutput.f32" | "dx.op.storeVertexOutput.i32"))
}

impl Plan {
    // The count proof already requires an acyclic graph, one return and
    // one original count call dominating every export and every exit.
    pub(super) fn vertex_exports(&self, m: &Module) -> Option<VertexExports> {
        let tree = m.dominator_tree();
        let check = Check(m);
        let mut owner = vec![None; m.insts.len()];
        let mut stores = None;
        for &b in &tree.order {
            let block = &m.blocks[b];
            for &id in block.phis.iter().chain(&block.body) {
                owner[id as usize] = Some(b);
                if vertex_call(m, &m.insts[id as usize].op)
                    && stores.replace(b).is_some_and(|old| old != b)
                {
                    return None;
                }
            }
        }
        let stores = stores?;
        let arm = &m.blocks[stores];
        let &[late] = tree.preds[stores].as_slice() else {
            return None;
        };
        let Term::CondBr(choice, skip, on) = m.blocks[late].term? else {
            return None;
        };
        let &Op::Select(test, invalid, yes) = check.op(choice)? else {
            return None;
        };
        let Term::Br(exit) = arm.term? else {
            return None;
        };
        let end = &m.blocks[exit];
        if on != stores
            || invalid != self.invalid
            || m.int_k(yes) != Some((1, 1))
            || !arm.phis.is_empty()
            || tree.preds[skip] != [late]
            || empty_edge(m, skip)? != exit
            || !matches!(end.term, Some(Term::Ret))
            || !end.phis.is_empty()
            || !end.body.is_empty()
            || !dominates(&tree, late, exit)
            || !dominates(&tree, self.set.block, late)
        {
            return None;
        }
        // Since invalid is provably false, the final false arm runs iff
        // test is true. The same SSA test must take the transform at the
        // new count site, with its only outgoing edge reaching the join.
        let Term::CondBr(guard, start, bypass) = m.blocks[self.at].term? else {
            return None;
        };
        let join = empty_edge(m, bypass)?;
        let &[a, b] = tree.preds[join].as_slice() else {
            return None;
        };
        let active = if a == bypass {
            b
        } else if b == bypass {
            a
        } else {
            return None;
        };
        if guard != test
            || tree.preds[start] != [self.at]
            || tree.preds[bypass] != [self.at]
            || !dominates(&tree, start, active)
            || !matches!(m.blocks[active].term, Some(Term::Br(to)) if to == join)
            || !dominates(&tree, join, self.set.block)
        {
            return None;
        }

        // Resolve only the moved arm's operands, leaving shared phis and
        // their other consumers intact. Check each incoming edge, including
        // the one we won't take. No primitive-dependent value, wave op,
        // descriptor access or other effect travels with the stores.
        let available = |v, edge| match v {
            V::Const(i) => matches!(m.consts[i as usize].1, Const::Int(_) | Const::Float(_)),
            V::Inst(i) => owner[i as usize].is_some_and(|b| dominates(&tree, b, edge)),
            _ => false,
        };
        let mut remap = vec![None; m.insts.len()];
        for &id in &arm.body {
            let op = &m.insts[id as usize].op;
            match op {
                Op::Cast(Cast::Bitcast, _) => {}
                Op::Bin(Bin::LShr, _, s) if check.k(*s).is_some_and(|n| n < 32) => {}
                Op::Call(_, args) if vertex_call(m, op) => {
                    let &[code, output, row, column, _, index] = args.as_slice() else {
                        return None;
                    };
                    if check.k(code) != Some(171)
                        || check.k(output).is_none()
                        || check.k(row).is_none()
                        || !matches!(m.int_k(column), Some((8, 0..=3)))
                        || check.call(index, "dx.op.flattenedThreadIdInGroup.i32", 96) != Some(&[])
                    {
                        return None;
                    }
                }
                Op::Call(..)
                    if matches!(
                        check.call(V::Inst(id), "dx.op.legacyF16ToF32", 131),
                        Some(&[_])
                    ) => {}
                _ => return None,
            }
            let mut resolve = |value: V| -> Option<()> {
                if available(value, self.at) {
                    return Some(());
                }
                let V::Inst(i) = value else { return None };
                if remap[i as usize].is_some() {
                    return Some(());
                }
                if owner[i as usize] != Some(join) {
                    return None;
                }
                let Op::Phi(inputs) = check.op(value)? else {
                    return None;
                };
                if inputs.len() != 2 {
                    return None;
                }
                let incoming = |edge| {
                    let &(x, _) = inputs.iter().find(|&&(_, from)| from == edge)?;
                    (available(x, edge) && m.type_of(x) == m.type_of(value)).then_some(x)
                };
                incoming(bypass)?;
                remap[i as usize] = Some(incoming(active)?);
                Some(())
            };
            let mut valid = true;
            for_each_operand(op, |v| valid &= resolve(v).is_some());
            if !valid {
                return None;
            }
            remap[id as usize] = Some(V::Inst(id));
        }
        if m.mds.iter().any(
            |md| matches!(md, MdDef::Value(_, V::Inst(i)) if owner[*i as usize] == Some(stores)),
        ) {
            return None;
        }
        Some(VertexExports {
            stores,
            active,
            late,
            skip,
            remap,
        })
    }
}

impl VertexExports {
    pub(super) fn apply(self, m: &mut Module) {
        let moved = std::mem::take(&mut m.blocks[self.stores].body);
        for &id in &moved {
            map_operands(&mut m.insts[id as usize].op, |v| match v {
                V::Inst(i) => self.remap[i as usize].unwrap_or(v),
                _ => v,
            });
        }
        m.blocks[self.active].body.extend(moved);
        m.blocks[self.late].term = Some(Term::Br(self.skip));
    }
}

#[cfg(test)]
mod tests {
    use super::super::{REQUIRED, pred, tests::fixture};
    use super::*;
    use crate::emit::bitcode::Attr;

    struct Case {
        m: Module,
        active: usize,
        stores: usize,
        value: V,
        shared: V,
        phi: V,
    }

    fn case(change: &str) -> Case {
        let (mut s, _) = fixture("");
        let counts = Check(&s.m).allocation().unwrap();
        let at = counts.at;
        let old = s.m.blocks[at].term.unwrap();
        let exit =
            s.m.blocks
                .iter()
                .position(|b| matches!(b.term, Some(Term::Ret)))
                .unwrap();
        let real = s.m.dominator_tree().preds[exit][0];
        let flat = V::Inst(s.m.blocks[at].body[0]);
        let (zero, one, column, second) = (s.m.i32(0), s.m.i32(1), s.m.i8(0), s.m.i8(1));
        let (active, bypass, join) = (s.m.new_block(), s.m.new_block(), s.m.new_block());
        let (late, skip, stores) = (s.m.new_block(), s.m.new_block(), s.m.new_block());
        let bound = s.m.bin(at, Bin::Add, counts.low, one);
        let guard = s.m.cmp(at, pred::IULT, flat, bound);
        let other = s.m.cmp(at, pred::EQ, flat, zero);
        s.m.terminate(at, Term::CondBr(guard, active, bypass));
        let value = s.m.bin(active, Bin::Add, flat, one);
        s.m.terminate(active, Term::Br(join));
        s.m.terminate(bypass, Term::Br(join));
        let phi = s.m.phi(join, s.t.i32);
        let inactive = if change == "wrong dominance" {
            value
        } else {
            zero
        };
        let from = if change == "wrong edge" { at } else { active };
        s.m.set_phi(phi, vec![(inactive, bypass), (value, from)]);
        let shared = s.m.bin(join, Bin::And, phi, one);
        s.m.terminate(join, old);
        s.m.terminate(
            real,
            if change == "optional output" {
                Term::CondBr(other, late, exit)
            } else {
                Term::Br(late)
            },
        );
        let condition = if change == "wrong guard" {
            other
        } else {
            guard
        };
        let yes = s.m.bool(change != "unconditional");
        let choice = s.m.select(late, condition, counts.invalid, yes);
        s.m.terminate(
            late,
            if change == "inverted" {
                Term::CondBr(choice, stores, skip)
            } else {
                Term::CondBr(choice, skip, stores)
            },
        );
        s.m.terminate(
            skip,
            if change == "two exits" {
                Term::Ret
            } else {
                Term::Br(exit)
            },
        );
        let bits = if change == "late value" { shared } else { phi };
        let x = s.m.cast(stores, Cast::Bitcast, bits, s.t.f32);
        let index = if change == "wrong index" { one } else { flat };
        for col in [column, second] {
            s.op(
                stores,
                "storeVertexOutput.f32",
                Attr::NoUnwind,
                s.t.void,
                171,
                &[zero, zero, col, x, index],
            );
        }
        s.m.terminate(stores, Term::Br(exit));
        match change {
            "early use" => s.m.blocks[stores].body.swap(0, 1),
            "extra store" => {
                s.op(
                    late,
                    "storeVertexOutput.i32",
                    Attr::NoUnwind,
                    s.t.void,
                    171,
                    &[one, zero, column, phi, flat],
                );
            }
            "wave" => {
                s.op(
                    stores,
                    "waveReadLaneFirst.i32",
                    Attr::ReadOnly,
                    s.t.i32,
                    118,
                    &[phi],
                );
            }
            "escaping phi" => {
                let out = s.m.phi(exit, s.t.f32);
                let clear = s.m.f32(0);
                s.m.set_phi(out, vec![(clear, skip), (x, stores)]);
            }
            "metadata" => {
                s.m.md_value(x);
            }
            _ => {}
        }
        Case {
            m: s.m,
            active,
            stores,
            value,
            shared,
            phi,
        }
    }

    #[test]
    fn exact_active_edge_remaps_only_the_moved_arm_in_original_order() {
        let Case {
            mut m,
            active,
            stores,
            value,
            shared,
            phi,
        } = case("");
        let counts = Check(&m).allocation().unwrap();
        let set = counts.set.id;
        let at = counts.at;
        let before = m.blocks[stores].body.clone();
        let plan = counts.vertex_exports(&m).unwrap();
        assert_eq!((plan.active, plan.stores), (active, stores));
        plan.apply(&mut m);
        counts.apply(&mut m);
        assert!(m.blocks[stores].body.is_empty());
        assert!(m.blocks[active].body.ends_with(&before));
        assert!(matches!(Check(&m).op(V::Inst(before[0])),
            Some(&Op::Cast(Cast::Bitcast, x)) if x == value));
        assert!(matches!(Check(&m).op(shared), Some(&Op::Bin(Bin::And, x, _)) if x == phi));
        assert!(m.blocks[at].body.contains(&set));
        m.optimise(REQUIRED);
        let tree = m.dominator_tree();
        let mut writes = 0;
        for &b in &tree.order {
            for &i in &m.blocks[b].body {
                if vertex_call(&m, &m.insts[i as usize].op) {
                    assert!(dominates(&tree, at, b));
                    writes += 1;
                }
            }
        }
        assert_eq!(writes, 2);
    }

    #[test]
    fn rejects_changed_coverage_unavailable_values_escapes_and_reordering() {
        for change in [
            "wrong dominance",
            "wrong edge",
            "optional output",
            "wrong guard",
            "unconditional",
            "inverted",
            "late value",
            "wrong index",
            "early use",
            "extra store",
            "wave",
            "escaping phi",
            "metadata",
        ] {
            let c = case(change);
            let counts = Check(&c.m)
                .allocation()
                .expect("count-only fallback remains valid");
            assert!(counts.vertex_exports(&c.m).is_none(), "{change}");
        }
        assert!(Check(&case("two exits").m).allocation().is_none());
    }
}
