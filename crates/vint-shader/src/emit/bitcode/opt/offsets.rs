//! Neighbour searches repeat the same grid strides and coordinates down
//! many branches. Share the arithmetic at their nearest common dominator.
use super::{Bin, FxHashMap, InstSet, Lookup, Module, Op, Term, TypeDef, V, map_operands, resolve};

impl Module {
    pub(crate) fn share_offsets(&mut self) {
        let (order, preds, parent) = self.analyze();
        let mut rank = vec![0; self.blocks.len()];
        let indices = self.heap_index_kinds();
        let mut known = InstSet::default();
        let mut repl = vec![None; self.insts.len()];
        let mut place = vec![0; self.insts.len()];
        for (pos, &b) in order.iter().enumerate() {
            rank[b] = pos;
            for &i in &self.blocks[b].body {
                let id = i as usize;
                place[id] = b;
                let inst = &mut self.insts[id];
                map_operands(&mut inst.op, |v| resolve(&repl, v));
                // Only total, wrapping operations. Leave handle indices
                // distinct for the driver's getDimensions workaround.
                if indices[id] != 0
                    || !matches!(self.types[inst.ty.0 as usize], TypeDef::Int(32))
                    || !matches!(
                        inst.op,
                        Op::Bin(
                            Bin::Add | Bin::Sub | Bin::Mul | Bin::Or | Bin::And | Bin::Xor,
                            ..
                        )
                    )
                {
                    continue;
                }
                if let Lookup::Hit(V::Inst(first)) =
                    known.get_or_insert(&self.insts, &self.types, i)
                {
                    repl[id] = Some(V::Inst(first));
                    let dest = &mut place[first as usize];
                    let mut other = b;
                    while *dest != other {
                        if rank[*dest] > rank[other] {
                            *dest = parent[*dest];
                        } else {
                            other = parent[other];
                        }
                    }
                }
            }
        }
        // Every shared operand dominates all original copies, so it
        // dominates their common ancestor too. Append moved definitions
        // in original traversal order, producers before consumers. Keep
        // definitions already in the target block at their original site.
        for &b in &order {
            let mut body = std::mem::take(&mut self.blocks[b].body);
            body.retain(|&i| {
                if repl[i as usize].is_some() {
                    return false;
                }
                let dest = place[i as usize];
                if dest == b {
                    return true;
                }
                self.blocks[dest].body.push(i);
                false
            });
            self.blocks[b].body = body;
            for &i in &self.blocks[b].phis {
                map_operands(&mut self.insts[i as usize].op, |v| resolve(&repl, v));
            }
            if let Some(Term::CondBr(c, t, f)) = self.blocks[b].term {
                self.blocks[b].term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        self.share_search_exits(&order, &preds, &rank);
    }

    /// After sharing offsets hundreds of empty search exits can deliver
    /// just two values. Where exactly one phi describes the incoming state,
    /// equal values may share an empty predecessor. Keep loop edges intact.
    fn share_search_exits(&mut self, order: &[usize], preds: &[Vec<usize>], rank: &[usize]) {
        let mut redirect: Vec<_> = (0..self.blocks.len()).collect();
        for &b in order {
            let [p] = self.blocks[b].phis[..] else {
                continue;
            };
            let Op::Phi(edges) = &mut self.insts[p as usize].op else {
                continue;
            };
            if edges.len() < 3 {
                continue;
            }
            let mut exits = FxHashMap::default();
            edges.retain(|&(v, from)| {
                let block = &self.blocks[from];
                if rank[from] == 0
                    || rank[from] >= rank[b]
                    || !preds[from].iter().all(|&p| rank[p] < rank[from])
                    || !block.phis.is_empty()
                    || !block.body.is_empty()
                    || !matches!(block.term, Some(Term::Br(t)) if t == b)
                {
                    return true;
                }
                let target = *exits.entry(v).or_insert(from);
                redirect[from] = target;
                target == from
            });
        }
        for &b in order {
            let term = &mut self.blocks[b].term;
            match *term {
                Some(Term::Br(t)) => *term = Some(Term::Br(redirect[t])),
                Some(Term::CondBr(c, t, f)) => {
                    let (yes, no) = (redirect[t], redirect[f]);
                    *term = Some(if yes == no && t != f {
                        Term::Br(yes)
                    } else {
                        Term::CondBr(c, yes, no)
                    });
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_products_and_sums_move_together_above_siblings_only() {
        let mut m = Module::default();
        let [entry, fork, left, right, join] = [(); 5].map(|_| m.new_block());
        let (ty, cond, x, y) = (m.int(32), m.bool(true), m.i32(3), m.i32(5));
        m.terminate(entry, Term::Br(fork));
        let pitch = m.bin(fork, Bin::Sub, y, x);
        m.terminate(fork, Term::CondBr(cond, left, right));
        let values = [(left, x, pitch), (right, pitch, x)].map(|(b, a, d)| {
            let row = m.bin(b, Bin::Mul, a, d);
            let offset = m.bin(b, Bin::Add, row, y);
            let unique = m.bin(b, Bin::Sub, a, d);
            m.bin(b, Bin::UDiv, offset, unique);
            m.terminate(b, Term::Br(join));
            offset
        });
        let phi = m.phi(join, ty);
        m.set_phi(phi, vec![(values[0], left), (values[1], right)]);
        m.terminate(join, Term::Ret);
        m.share_offsets();
        assert!(m.blocks[entry].body.is_empty());
        let [original, row, sum] = m.blocks[fork].body[..] else {
            panic!()
        };
        assert_eq!(V::Inst(original), pitch);
        assert!(matches!(m.insts[sum as usize].op, Op::Bin(Bin::Add, V::Inst(v), _) if v == row));
        for b in [left, right] {
            let [_, div] = m.blocks[b].body[..] else {
                panic!()
            };
            assert!(
                matches!(m.insts[div as usize].op, Op::Bin(Bin::UDiv, V::Inst(v), _) if v == sum)
            );
        }
        let V::Inst(p) = phi else { panic!() };
        let Op::Phi(ref edges) = m.insts[p as usize].op else {
            panic!()
        };
        assert_eq!(edges, &[(V::Inst(sum), left), (V::Inst(sum), right)]);
    }

    #[test]
    fn only_empty_exits_with_identical_payloads_coalesce() {
        for second in [false, true] {
            let mut m = Module::default();
            let [entry, check, last, a, b, c, d, join] = [(); 8].map(|_| m.new_block());
            let (ty, cond, x, y) = (m.int(32), m.bool(false), m.i32(1), m.i32(7));
            m.terminate(entry, Term::CondBr(cond, a, check));
            m.terminate(check, Term::CondBr(cond, b, last));
            m.terminate(last, Term::CondBr(cond, c, d));
            for exit in [a, b, c, d] {
                m.terminate(exit, Term::Br(join));
            }
            m.bin(d, Bin::Sub, x, y);
            let v = m.phi(join, ty);
            m.set_phi(v, vec![(x, a), (x, b), (y, c), (x, d)]);
            if second {
                let other = m.phi(join, ty);
                m.set_phi(other, vec![(x, a), (y, b), (x, c), (x, d)]);
            }
            m.terminate(join, Term::Ret);
            m.share_offsets();
            let (_, preds, _) = m.analyze();
            let V::Inst(i) = v else { panic!() };
            let Op::Phi(ref edges) = m.insts[i as usize].op else {
                panic!()
            };
            assert_eq!(edges.len(), if second { 4 } else { 3 });
            assert_eq!(preds[join].len(), edges.len());
            assert!(edges.iter().all(|&(_, p)| preds[join].contains(&p)));
            assert!(edges.contains(&(x, d)) && edges.contains(&(y, c)));
            let expected = if second { b } else { a };
            assert!(matches!(m.blocks[check].term, Some(Term::CondBr(_, t, _)) if t == expected));
        }
    }

    #[test]
    fn leaves_distinct_back_edges_for_the_latch_pass() {
        let mut m = Module::default();
        let [entry, header, a, b] = [(); 4].map(|_| m.new_block());
        let (ty, cond, x, y) = (m.int(32), m.bool(true), m.i32(1), m.i32(7));
        let v = m.phi(header, ty);
        m.set_phi(v, vec![(x, entry), (y, a), (y, b)]);
        m.terminate(entry, Term::Br(header));
        m.terminate(header, Term::CondBr(cond, a, b));
        m.terminate(a, Term::Br(header));
        m.terminate(b, Term::Br(header));
        m.share_offsets();
        assert_eq!(m.analyze().1[header].len(), 3);
    }

    #[test]
    fn leaves_calls_floats_and_partial_operations_in_each_arm() {
        let mut m = Module::default();
        let [fork, left, right] = [(); 3].map(|_| m.new_block());
        let (ty, cond, x, f) = (m.int(32), m.bool(false), m.i32(5), m.f32(1));
        let ft = m.func_ty(ty, vec![]);
        let read = m.function("opaque", ft, None, false);
        m.terminate(fork, Term::CondBr(cond, left, right));
        for b in [left, right] {
            let local = m.call(b, read, vec![]);
            m.bin(b, Bin::Mul, x, local);
            m.bin(b, Bin::Mul, f, f);
            m.bin(b, Bin::Shl, x, x);
            m.bin(b, Bin::UDiv, x, x);
            m.terminate(b, Term::Ret);
        }
        m.share_offsets();
        assert!(m.blocks[fork].body.is_empty());
        assert_eq!(m.blocks[left].body.len(), 5);
        assert_eq!(m.blocks[right].body.len(), 5);
    }
}
