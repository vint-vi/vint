//! A translated search can have hundreds of tiny tests jumping to one
//! exit. Shorten its control flow before the driver allocates lane masks.
use super::{Bin, Module, Op, Term, pred};

impl Module {
    pub(crate) fn shorten_exits(&mut self) {
        let (order, _, _) = self.analyze();
        let mut rank = vec![usize::MAX; self.blocks.len()];
        for (i, &b) in order.iter().enumerate() {
            rank[b] = i;
        }
        // Bypass empty, forward-only jumps. Do not change which edge
        // supplies any phi, including a loop header's initial value.
        let mut dest: Vec<_> = (0..self.blocks.len()).collect();
        for &b in order.iter().rev() {
            let Some(term) = self.blocks[b].term else {
                continue;
            };
            let next = |s: usize| if rank[b] < rank[s] { dest[s] } else { s };
            let short = match term {
                Term::Br(t) => Term::Br(next(t)),
                Term::CondBr(c, t, f) => {
                    let (yes, no) = (next(t), next(f));
                    if yes == no && self.blocks[yes].phis.is_empty() {
                        Term::Br(yes)
                    } else {
                        Term::CondBr(c, yes, no)
                    }
                }
                Term::Ret => continue,
            };
            self.blocks[b].term = Some(short);
            if let Term::Br(t) = short
                && rank[t] > rank[b]
                && self.blocks[t].phis.is_empty()
                && self.blocks[b].phis.is_empty()
                && self.blocks[b].body.is_empty()
            {
                dest[b] = t;
            }
        }

        let (order, preds, _) = self.analyze();
        for &b in order.iter().rev() {
            let Some(Term::CondBr(c, t, f)) = self.blocks[b].term else {
                continue;
            };
            for (check, exit) in [(t, f), (f, t)] {
                if check == exit || rank[b] >= rank[check] || preds[check] != [b] {
                    continue;
                }
                let mid = &self.blocks[check];
                let Some(Term::CondBr(test, yes, no)) = mid.term else {
                    continue;
                };
                // Only total integer tests. In particular, no speculative
                // loads, divisions, shifts, floating-point or wave ops.
                if yes == no
                    || (yes != exit && no != exit)
                    || rank[check] >= rank[yes]
                    || rank[check] >= rank[no]
                    || !self.blocks[yes].phis.is_empty()
                    || !self.blocks[no].phis.is_empty()
                    || !mid.phis.is_empty()
                    || mid.body.len() > 4
                    || !mid.body.iter().all(|&i| {
                        matches!(
                            self.insts[i as usize].op,
                            Op::Cmp(pred::EQ..=pred::SLE, _, _)
                                | Op::Bin(Bin::And | Bin::Or | Bin::Xor, _, _)
                        )
                    })
                {
                    continue;
                }
                let ops = std::mem::take(&mut self.blocks[check].body);
                self.blocks[b].body.extend(ops);
                // Preserve the short circuit if the unselected comparison
                // depends on an undefined value.
                let done = self.bool(yes == exit);
                let both = if t == check {
                    self.select(b, c, test, done)
                } else {
                    self.select(b, c, done, test)
                };
                self.blocks[b].term = Some(Term::CondBr(both, yes, no));
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::V;
    use super::*;
    #[test]
    fn every_short_circuit_polarity_preserves_the_taken_edge() {
        for i in 0..16 {
            let mut m = Module::default();
            let [b, check, skip, exit, work] = [(); 5].map(|_| m.new_block());
            let (a, c) = (i & 1 != 0, i & 2 != 0);
            let (enter, finish) = (i & 4 != 0, i & 8 != 0);
            let (first, second) = (m.bool(a), m.bool(c));
            let (t, f) = if enter { (check, skip) } else { (skip, check) };
            let (yes, no) = if finish { (exit, work) } else { (work, exit) };
            m.terminate(b, Term::CondBr(first, t, f));
            m.terminate(check, Term::CondBr(second, yes, no));
            m.terminate(skip, Term::Br(exit));
            m.terminate(exit, Term::Ret);
            m.terminate(work, Term::Ret);
            m.shorten_exits();
            let Some(Term::CondBr(V::Inst(v), y, n)) = m.blocks[b].term else {
                panic!()
            };
            let Op::Select(cond, when_true, when_false) = m.insts[v as usize].op else {
                panic!()
            };
            assert_eq!(cond, first);
            let chosen = if a { when_true } else { when_false };
            assert_eq!(
                if chosen == m.bool(true) { y } else { n },
                if a != enter || c == finish {
                    exit
                } else {
                    work
                }
            );
        }
    }

    #[test]
    fn leaves_calls_and_distinct_merge_inputs_on_their_original_paths() {
        let mut m = Module::default();
        let [b, check, skip, exit, work] = [(); 5].map(|_| m.new_block());
        let ty = m.int(32);
        let (a, z, c) = (m.i32(1), m.i32(0), m.bool(true));
        let ft = m.func_ty(ty, vec![]);
        let name = m.function("opaque", ft, None, false);
        let result = m.call(check, name, vec![]);
        let test = m.cmp(check, pred::EQ, result, z);
        m.terminate(b, Term::CondBr(c, check, skip));
        m.terminate(check, Term::CondBr(test, work, exit));
        m.terminate(skip, Term::Br(exit));
        let value = m.phi(exit, ty);
        m.set_phi(value, vec![(a, skip), (result, check)]);
        m.terminate(exit, Term::Ret);
        m.terminate(work, Term::Ret);
        m.shorten_exits();
        assert!(matches!(m.blocks[b].term, Some(Term::CondBr(_, 1, 2))));
        assert_eq!(m.blocks[check].body.len(), 2);
        assert!(m.blocks[b].body.is_empty());
        m.blocks[exit].phis.clear();
        m.shorten_exits();
        assert!(matches!(m.blocks[b].term, Some(Term::CondBr(_, 1, 3))));
    }
}
