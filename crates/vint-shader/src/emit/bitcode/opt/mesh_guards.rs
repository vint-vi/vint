//! A mesh material often fetches a second attribute under exactly the
//! same guard. Keep its reads conditional, but run both fetches in one
//! arm so the block-local pass can reuse the lane and descriptor work.
use super::{Effect, Module, Op, Term, V, for_each_operand, map_operands};

impl Module {
    pub(crate) fn mesh_guards(&mut self, passes: u32) {
        if self.blocks.is_empty() {
            return;
        }
        let effects = self.effects();
        let mut changed = false;
        // Recompute predecessors after every rewrite. Bound translation
        // work even on generated programs with long chains of diamonds.
        for _ in 0..32 {
            let (order, preds, _) = self.analyze();
            if !order
                .iter()
                .rev()
                .any(|&b| self.join_fetches(b, &preds, &effects))
            {
                break;
            }
            changed = true;
        }
        if changed {
            self.optimise(passes);
        }
        self.guard_attributes();
    }

    /// Reject inactive lanes at the original branch before computing
    /// attributes needed exclusively by the active arm. Each instruction
    /// moves at most one edge and never past another memory effect.
    fn guard_attributes(&mut self) {
        let (order, preds, idom) = self.analyze();
        let mut owner = vec![usize::MAX; self.insts.len()];
        let mut users = vec![Vec::new(); self.insts.len()];
        for &b in &order {
            for &i in &self.blocks[b].body {
                owner[i as usize] = b;
            }
        }
        // A phi consumes its inputs on incoming edges. Record local uses
        // later, once we know where the consumer will actually execute.
        for &b in &order {
            let block = &self.blocks[b];
            for &p in &block.phis {
                if let Op::Phi(inputs) = &self.insts[p as usize].op {
                    for &(v, from) in inputs {
                        if let V::Inst(i) = v {
                            users[i as usize].push(from);
                        }
                    }
                }
            }
            if let Some(Term::CondBr(V::Inst(i), ..)) = block.term {
                users[i as usize].push(b);
            }
            for &i in &block.body {
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(j) = v
                        && owner[j as usize] != b
                    {
                        users[j as usize].push(b);
                    }
                });
            }
        }
        let dominates = |a, mut b: usize| {
            while b != a && b != 0 && b != usize::MAX {
                b = idom[b];
            }
            a == b
        };
        let effects = self.effects();
        let fixed = self.fixed_funcs();
        let readonly = !self.stores_to_buffers();
        for &b in order.iter().rev() {
            let Some(Term::CondBr(_, t, f)) = self.blocks[b].term else {
                continue;
            };
            if t == f {
                continue;
            }
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut groups = [Vec::new(), Vec::new(), Vec::new()];
            let mut reads = true;
            for &i in body.iter().rev() {
                let op = &self.insts[i as usize].op;
                let class = self.class(&effects, i);
                reads &= class != Effect::Writes;
                let movable = match op {
                    Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) => {
                        true
                    }
                    Op::Call(..) => {
                        reads && class == Effect::Reads && self.fixed_read(i, readonly, &fixed)
                    }
                    _ => false,
                };
                let uses = &users[i as usize];
                let arm = if movable && !uses.is_empty() {
                    [t, f].iter().position(|&a| {
                        a != 0 && preds[a] == [b] && uses.iter().all(|&u| dominates(a, u))
                    })
                } else {
                    None
                };
                let slot = arm.unwrap_or(2);
                groups[slot].push(i);
                for_each_operand(op, |v| {
                    if let V::Inst(j) = v
                        && owner[j as usize] == b
                    {
                        users[j as usize].push([t, f, b][slot]);
                    }
                });
            }
            for (mut ops, dest) in groups.into_iter().zip([t, f, b]) {
                if !ops.is_empty() {
                    ops.reverse();
                    ops.append(&mut self.blocks[dest].body);
                    self.blocks[dest].body = ops;
                }
            }
        }
    }

    fn fetch_arms(&self, head: usize, preds: &[Vec<usize>]) -> Option<(V, [usize; 2], usize)> {
        let Term::CondBr(c @ V::Inst(_), yes, no) = self.blocks[head].term? else {
            return None;
        };
        if yes == no
            || [yes, no]
                .iter()
                .any(|&b| preds[b] != [head] || !self.blocks[b].phis.is_empty())
        {
            return None;
        }
        let (Term::Br(a), Term::Br(b)) = (self.blocks[yes].term?, self.blocks[no].term?) else {
            return None;
        };
        (a == b && preds[a].len() == 2).then_some((c, [yes, no], a))
    }

    fn join_fetches(&mut self, head: usize, preds: &[Vec<usize>], effects: &[Effect]) -> bool {
        let Some((cond, first, mid)) = self.fetch_arms(head, preds) else {
            return false;
        };
        let Some((other, second, end)) = self.fetch_arms(mid, preds) else {
            return false;
        };
        let nodes = [head, first[0], first[1], mid, second[0], second[1], end];
        if cond != other
            || nodes
                .iter()
                .enumerate()
                .any(|(n, b)| nodes[..n].contains(b))
        {
            return false;
        }
        // The operations between the tests move past the second fetch.
        // No reads, derivatives, wave ops or effects there. On either
        // branch all lanes visiting the second arm visited its first arm,
        // in the same order. Do not move writes across reconvergence.
        let join = &self.blocks[mid];
        if join
            .body
            .iter()
            .any(|&i| self.class(effects, i) != Effect::Pure)
            || first.into_iter().chain(second).any(|b| {
                self.blocks[b]
                    .body
                    .iter()
                    .any(|&i| self.class(effects, i) == Effect::Writes)
            })
        {
            return false;
        }
        // A joined value used on a second edge is precisely the input
        // from the corresponding first edge. Never speculate join math.
        let edge = |v: V, from: usize| -> Option<V> {
            let V::Inst(i) = v else { return Some(v) };
            if join.body.contains(&i) {
                return None;
            }
            if !join.phis.contains(&i) {
                return Some(v);
            }
            let Op::Phi(inputs) = &self.insts[i as usize].op else {
                return None;
            };
            inputs.iter().find(|(_, b)| *b == from).map(|&(x, _)| x)
        };
        let mut updates = Vec::new();
        for (src, dst) in second.into_iter().zip(first) {
            for &i in &self.blocks[src].body {
                let op = &self.insts[i as usize].op;
                let mut valid = true;
                let mut replace = false;
                for_each_operand(op, |v| match edge(v, dst) {
                    Some(new) => replace |= new != v,
                    None => valid = false,
                });
                if !valid {
                    return false;
                }
                if replace {
                    let mut copy = op.clone();
                    map_operands(&mut copy, |v| edge(v, dst).unwrap());
                    updates.push((i, copy));
                }
            }
        }
        for &i in &self.blocks[end].phis {
            let Op::Phi(mut inputs) = self.insts[i as usize].op.clone() else {
                return false;
            };
            for (v, from) in &mut inputs {
                let Some(n) = second.iter().position(|b| b == from) else {
                    return false;
                };
                *from = first[n];
                let Some(new) = edge(*v, *from) else {
                    return false;
                };
                *v = new;
            }
            updates.push((i, Op::Phi(inputs)));
        }
        for (i, op) in updates {
            self.insts[i as usize].op = op;
        }
        for (src, dst) in second.into_iter().zip(first) {
            let body = std::mem::take(&mut self.blocks[src].body);
            self.blocks[dst].body.extend(body);
            self.blocks[src].term = Some(Term::Ret);
        }
        let phis = std::mem::take(&mut self.blocks[end].phis);
        self.blocks[mid].phis.extend(phis);
        self.blocks[mid].term = Some(Term::Br(end));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Attr, Bin, pred};
    use super::*;

    fn diamond() -> (Module, V, V, V) {
        let mut m = Module::default();
        let [head, a, b, join, c, d, end] = [(); 7].map(|_| m.new_block());
        let (x, y, ty) = (m.i32(9), m.i32(3), m.int(32));
        let cond = m.cmp(head, pred::IUGT, x, y);
        m.terminate(head, Term::CondBr(cond, a, b));
        let first = m.phi(join, ty);
        m.set_phi(first, vec![(x, a), (y, b)]);
        for block in [a, b] {
            m.terminate(block, Term::Br(join));
        }
        m.terminate(join, Term::CondBr(cond, d, c));
        let second = m.phi(end, ty);
        let sum = m.bin(d, Bin::Add, first, x);
        m.set_phi(second, vec![(sum, d), (first, c)]);
        for block in [c, d] {
            m.terminate(block, Term::Br(end));
        }
        m.terminate(end, Term::Ret);
        (m, first, second, sum)
    }

    #[test]
    fn matching_edges_keep_the_right_values_with_reversed_blocks() {
        let (mut m, _, V::Inst(result), sum @ V::Inst(i)) = diamond() else {
            unreachable!()
        };
        let (x, y) = (m.i32(9), m.i32(3));
        let (_, preds, _) = m.analyze();
        assert!(m.join_fetches(0, &preds, &m.effects()));
        assert_eq!(m.blocks[1].body, [i]);
        assert!(matches!(m.insts[i as usize].op,Op::Bin(Bin::Add,a,b) if a==x && b==x));
        let Op::Phi(values) = &m.insts[result as usize].op else {
            panic!()
        };
        assert_eq!(values, &[(sum, 1), (y, 2)]);
        assert!(matches!(m.term(3), Some(Term::Br(6))));
        assert!(m.blocks[6].phis.is_empty());
    }

    #[test]
    fn reject_barriers_join_dependencies_and_distinct_predicates_before_mutation() {
        for case in 0..5 {
            let (mut m, first, _, _) = diamond();
            let ty = m.int(32);
            let ft = m.func_ty(ty, vec![]);
            let barrier = m.function("dx.op.barrier", ft, Some(Attr::NoDuplicate), false);
            match case {
                0 | 1 => {
                    m.call(if case == 0 { 1 } else { 4 }, barrier, vec![]);
                }
                2 => {
                    let v = m.bin(3, Bin::Add, first, first);
                    m.bin(4, Bin::Add, v, first);
                }
                3 => {
                    let c = m.cmp(3, pred::EQ, first, first);
                    m.terminate(3, Term::CondBr(c, 5, 4));
                }
                _ => {
                    let wave = m.function(
                        "dx.op.waveReadLaneFirst.i32",
                        ft,
                        Some(Attr::ReadOnly),
                        false,
                    );
                    m.call(3, wave, vec![]);
                }
            }
            let (_, preds, _) = m.analyze();
            assert!(!m.join_fetches(0, &preds, &m.effects()));
            assert!(matches!(m.term(3), Some(Term::CondBr(..))));
            assert_eq!(m.blocks[6].phis.len(), 1);
        }
    }

    #[test]
    fn move_only_exclusive_uses_with_phi_edges_and_no_intervening_write() {
        for fence in [false, true] {
            let mut m = Module::default();
            let [head, a, b, end] = [(); 4].map(|_| m.new_block());
            let (ty, x, y) = (m.int(32), m.i32(1), m.i32(2));
            let ft = m.func_ty(ty, vec![ty]);
            let load = m.function("dx.op.rawBufferLoad.i32", ft, Some(Attr::ReadOnly), false);
            let wave = m.function(
                "dx.op.waveReadLaneFirst.i32",
                ft,
                Some(Attr::ReadOnly),
                false,
            );
            let barrier = m.function("dx.op.barrier", ft, Some(Attr::NoDuplicate), false);
            let c = m.cmp(head, pred::IULT, x, y);
            let shared = m.bin(head, Bin::Add, x, y);
            let lane = m.call(head, wave, vec![x]);
            let addr = m.bin(head, Bin::Add, lane, y);
            let value = m.call(head, load, vec![addr]);
            if fence {
                m.call(head, barrier, vec![x]);
            }
            m.terminate(head, Term::CondBr(c, a, b));
            for block in [a, b] {
                m.terminate(block, Term::Br(end));
            }
            let out = m.phi(end, ty);
            m.set_phi(out, vec![(value, a), (shared, b)]);
            m.bin(end, Bin::Add, out, shared);
            m.terminate(end, Term::Ret);
            m.guard_attributes();
            let at = |b: usize| {
                m.blocks[b]
                    .body
                    .iter()
                    .copied()
                    .map(V::Inst)
                    .collect::<Vec<_>>()
            };
            assert!(
                at(head).contains(&lane) && at(head).contains(&shared) && at(head).contains(&c)
            );
            if fence {
                assert!(at(head).contains(&value) && at(a).is_empty());
            } else {
                assert_eq!(at(a), [addr, value]);
            }
        }
    }
}
