//! Radeon expression placement for the separately compiled, direct probe
//! companion. Adapted from vodka-continued, crates/larp-shader/src/emit/
//! bitcode/opt/values.rs, GPL-3.0-or-later. Upstream credits:
//! larpcity/larp #6596 (conewaffler, 0c35161f and 115fc66f via vanya890),
//! soothad's eldavier888/vodka@13e6cae via Neutralepflaume (#3586).
//!
//! VINT adaptation, 2026-12-27. Limit the transform to one companion,
//! compute the latest use in a backwards walk and reject irreducible CFGs.
//! See Click, "Global code motion / global value numbering" (PLDI 1995).

use super::{Bin, Cast, Effect, FIXED, Module, Op, REUSE, Term, Tree, V, for_each_operand};
use crate::ShaderError;
use crate::emit::{self, HostShader, LightingKernel, by_hash, tuning};
use std::cell::Cell;

#[path = "v7.rs"]
pub(super) mod v7;

const ACTIVATE_RAYS: u64 = 0x39f0_e9ae_b156_a61c;

// None outside an explicit request. The last translation attempt decides
// whether the returned container actually underwent placement.
thread_local! {
    static REQUEST: Cell<Option<bool>> = const { Cell::new(None) };
}

fn requested<T>(f: impl FnOnce() -> T) -> (T, bool) {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            REQUEST.set(self.0);
        }
    }
    let _restore = Restore(REQUEST.replace(Some(false)));
    (f(), REQUEST.get() == Some(true))
}

/// Build the uncached AMD probe variant. The GPU caller owns the experiment
/// switch and checks the complete identity and the binding contract. Refuse
/// a skipped pass so callers can select the ordinary companion explicitly.
pub fn lighting_kernel_placed(
    container: &[u8],
    kernel: LightingKernel,
) -> Result<HostShader, ShaderError> {
    if kernel != LightingKernel::Probe
        || !emit::host_is_amd_vendor()
        || by_hash::hash(&crate::dxbc::Container::parse(container)?) != ACTIVATE_RAYS
    {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "placement requires the direct AMD probe activation kernel",
        });
    }
    let (result, placed) = requested(|| emit::lighting_kernel(container, kernel));
    let shader = result?;
    if !placed {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "probe expression placement did not apply",
        });
    }
    Ok(shader)
}

// Ray companions retain the indirect group base. Never use the direct
// probe scope for these kernels: it folds the root constant to zero.
fn ray_kernel(hash: u64) -> bool {
    matches!(
        hash,
        0xff6f_df23_ce0b_9048 | 0x7188_3e40_620a_567a | 0x3499_2f2b_65a7_89a5
    )
}

impl HostShader {
    /// Uncached alternative to this exact translation. Replay the ordinary
    /// translation first so any changed tuning, replacement or host layout
    /// falls back before we even attempt the companion.
    pub fn ray_companion(&self, input: &[u8]) -> Option<Vec<u8>> {
        if !emit::host_is_amd_vendor()
            || !ray_kernel(by_hash::hash(&crate::dxbc::Container::parse(input).ok()?))
            || &emit::translate(input).ok()? != self
        {
            return None;
        }
        let (candidate, ran) = requested(|| emit::translate(input));
        let mut candidate = candidate.ok()?;
        if !ran || candidate.dxil == self.dxil {
            return None;
        }
        let dxil = std::mem::replace(&mut candidate.dxil, self.dxil.clone());
        (&candidate == self).then_some(dxil)
    }
}

struct Flow {
    tree: Tree,
    rank: Vec<usize>,
    loops: Vec<u64>,
}

impl Flow {
    fn common(&self, mut a: usize, mut b: usize) -> usize {
        while a != b {
            if self.rank[a] > self.rank[b] {
                a = self.tree.idom[a];
            } else {
                b = self.tree.idom[b];
            }
        }
        a
    }

    fn new(tree: Tree) -> Option<Self> {
        let n = tree.idom.len();
        let mut rank = vec![usize::MAX; n];
        for (pos, &b) in tree.order.iter().enumerate() {
            rank[b] = pos;
        }
        let mut flow = Flow {
            tree,
            rank,
            loops: vec![0; n],
        };
        let mut bit = 1u64;
        for &h in &flow.tree.order {
            let mut work: Vec<_> = flow.tree.preds[h]
                .iter()
                .copied()
                .filter(|&p| flow.rank[p] >= flow.rank[h])
                .collect();
            if work.is_empty() {
                continue;
            }
            // A retreating edge must lead to a dominator for the natural
            // loop test to cover all cycles. Reject before editing any IR.
            if bit == 0 || work.iter().any(|&p| flow.common(p, h) != h) {
                return None;
            }
            flow.loops[h] |= bit;
            while let Some(p) = work.pop() {
                if flow.loops[p] & bit == 0 {
                    flow.loops[p] |= bit;
                    work.extend(&flow.tree.preds[p]);
                }
            }
            bit <<= 1;
        }
        Some(flow)
    }

    // Latest dominator of all readers, preferring fewer loop iterations.
    fn latest(&self, from: usize, low: usize) -> usize {
        if low == usize::MAX || self.rank[low] == usize::MAX || self.common(from, low) != from {
            return from;
        }
        let (mut best, mut at) = (low, low);
        while at != from {
            at = self.tree.idom[at];
            if self.loops[at].count_ones() < self.loops[best].count_ones() {
                best = at;
            }
        }
        if self.loops[best] & !self.loops[from] == 0 {
            best
        } else {
            from
        }
    }
}

impl Module {
    pub(crate) fn place_ray_values(&mut self, passes: u32, opt: u32) {
        if REQUEST.get().is_none() || !ray_kernel(by_hash::current_hash()) {
            return;
        }
        // Share repeated integer address terms across sibling blocks.
        // Arithmetic placement is optional. On a failed merge the module
        // may have been partly edited, so only retain a successful pass.
        if opt & tuning::SHARE_OFFSETS == 0 {
            self.share_offsets();
        }
        let applied = passes & REUSE != 0 && self.move_probe_values(passes);
        if applied { self.v7_lighting(passes); }
        REQUEST.set(Some(applied));
    }

    pub(crate) fn place_probe_values(&mut self, passes: u32) {
        if REQUEST.get().is_none() {
            return;
        }
        let applied = tuning::direct_probe()
            && by_hash::current_hash() == ACTIVATE_RAYS
            && emit::host_is_amd_vendor()
            && passes & REUSE != 0
            && self.move_probe_values(passes);
        if applied { self.v7_lighting(passes); }
        REQUEST.set(Some(applied));
    }

    // A readnone attribute alone does not exclude derivatives or quad reads.
    fn arithmetic(&self, name: &str, args: &[V]) -> bool {
        let opcode = args.first().and_then(|&v| self.int_k(v)).map(|(_, op)| op);
        match name {
            "unary" => matches!(opcode, Some(6..=30)),
            "binary" => matches!(opcode, Some(35..=40)),
            "unaryBits" | "tertiary" | "quaternary" | "isSpecialFloat" | "legacyF16ToF32"
            | "legacyF32ToF16" | "bitcastI16toF16" | "bitcastF16toI16" | "makeDouble"
            | "splitDouble" | "dot2AddHalf" | "dot2" | "dot3" | "dot4" => true,
            _ => false,
        }
    }

    fn dx_name(&self, f: u32) -> &str {
        self.funcs[f as usize]
            .name
            .strip_prefix("dx.op.")
            .and_then(|s| s.split('.').next())
            .unwrap_or("")
    }

    // Keep operands of unknown calls, implicit derivatives and cross-lane
    // reads available in every lane that originally computed them.
    fn lane_local(&self, f: u32, args: &[V]) -> bool {
        let name = self.dx_name(f);
        self.arithmetic(name, args)
            || matches!(
                name,
                "bufferLoad"
                    | "bufferStore"
                    | "rawBufferLoad"
                    | "rawBufferStore"
                    | "textureLoad"
                    | "textureStore"
                    | "sampleLevel"
                    | "sampleGrad"
                    | "getDimensions"
                    | "cbufferLoadLegacy"
                    | "createHandle"
                    | "createHandleFromHeap"
                    | "createHandleFromBinding"
                    | "annotateHandle"
                    | "atomicBinOp"
                    | "atomicCompareExchange"
                    | "barrier"
            )
    }

    fn placeable(&self, effects: &[Effect], i: u32) -> bool {
        if self.class(effects, i) != Effect::Pure {
            return false;
        }
        match &self.insts[i as usize].op {
            Op::Bin(op, ..) => !matches!(op, Bin::UDiv | Bin::SDiv | Bin::URem),
            Op::Cast(op, _) => !matches!(op, Cast::FpToUi | Cast::FpToSi),
            Op::Cmp(..) | Op::Select(..) | Op::Extract(..) => true,
            Op::Call(f, args) => self.arithmetic(self.dx_name(*f), args),
            _ => false,
        }
    }

    fn move_probe_values(&mut self, passes: u32) -> bool {
        if self.blocks.len() < 2 {
            return false;
        }
        let Some(flow) = Flow::new(self.dominator_tree()) else {
            return false;
        };
        let order = &flow.tree.order;
        let effects = self.effects();
        let kinds = self.heap_index_kinds();
        let mut movable = vec![false; self.insts.len()];
        let mut def = vec![usize::MAX; self.insts.len()];
        for &b in order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                def[i as usize] = b;
                // Keep distinct uniform and non-uniform handle indices.
                movable[i as usize] = kinds[i as usize] == 0 && self.placeable(&effects, i);
            }
        }
        // Hoist arithmetic to its last defining operand. Appending to an
        // already processed dominator preserves dependency order.
        let mut moved = false;
        for &b in order.iter().skip(1) {
            let mut body = std::mem::take(&mut self.blocks[b].body);
            body.retain(|&i| {
                if !movable[i as usize] {
                    return true;
                }
                let mut last = None::<usize>;
                let mut known = true;
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(d) = v {
                        let at = def[d as usize];
                        if at == usize::MAX {
                            known = false;
                        } else if last.is_none_or(|p| flow.rank[at] > flow.rank[p]) {
                            last = Some(at);
                        }
                    }
                });
                let Some(to) = last else { return true };
                if !known
                    || to == b
                    || flow.loops[to] & !flow.loops[b] != 0
                    || flow.common(b, to) != to
                {
                    return true;
                }
                self.blocks[to].body.push(i);
                def[i as usize] = to;
                moved = true;
                false
            });
            self.blocks[b].body = body;
        }
        // The caller discards the entire candidate if no siblings merged.
        // No folding, changes to CFG, speculative reads or local load CSE.
        if !moved || !self.merge(passes & (REUSE | FIXED)) {
            return false;
        }

        // A phi reads its value in the predecessor, including loop latches.
        // Record all edge and branch uses before walking ordinary uses.
        let mut low = vec![usize::MAX; self.insts.len()];
        let observe = |low: &mut [usize], v: V, b: usize| {
            if let V::Inst(i) = v {
                let prev = &mut low[i as usize];
                *prev = if *prev == usize::MAX {
                    b
                } else {
                    flow.common(*prev, b)
                };
            }
        };
        for &b in order {
            for &p in &self.blocks[b].phis {
                if let Op::Phi(edges) = &self.insts[p as usize].op {
                    for &(v, from) in edges {
                        if flow.rank[from] != usize::MAX {
                            observe(&mut low, v, from);
                        }
                    }
                }
            }
            if let Some(Term::CondBr(c, ..)) = self.blocks[b].term {
                observe(&mut low, c, b);
            }
        }
        // All ordinary readers precede their operands in this walk. Buffer
        // moved definitions backwards to avoid repeated front insertion.
        let mut prefix = vec![Vec::new(); self.blocks.len()];
        for &b in order.iter().rev() {
            let mut body = std::mem::take(&mut self.blocks[b].body);
            body.reverse();
            body.retain(|&i| {
                let to = if movable[i as usize] {
                    flow.latest(b, low[i as usize])
                } else {
                    b
                };
                let op = &self.insts[i as usize].op;
                let across = matches!(op, Op::Call(f, args) if !self.lane_local(*f, args));
                for_each_operand(op, |v| {
                    if across && let V::Inst(d) = v {
                        movable[d as usize] = false;
                    }
                    observe(&mut low, v, to);
                });
                if to != b {
                    prefix[to].push(i);
                }
                to == b
            });
            body.reverse();
            self.blocks[b].body = body;
        }
        for (b, mut front) in self.blocks.iter_mut().zip(prefix) {
            if !front.is_empty() {
                front.reverse();
                front.append(&mut b.body);
                b.body = front;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::bitcode::{Attr, pred};
    use crate::emit::lower::TEST_HOST_AMD;

    // Two branches compute the same mask. Only one consumes a specific
    // lane's value. A join takes a different guarded quotient on each edge.
    fn diamond() -> Module {
        let mut m = Module::default();
        let [entry, left, right, join] = [(); 4].map(|_| m.new_block());
        let ty = m.int(32);
        let ptr = m.global("scratch", ty, 3);
        let (zero, one, mask) = (m.i32(0), m.i32(1), m.i32(31));
        let x = m.load(entry, ptr);
        let cond = m.cmp(entry, pred::NE, x, zero);
        let lane = m.bin(entry, Bin::Xor, x, mask);
        m.terminate(entry, Term::CondBr(cond, left, right));

        let wave_ty = m.func_ty(ty, vec![ty, ty, ty]);
        let wave = m.function(
            "dx.op.waveReadLaneAt.i32",
            wave_ty,
            Some(Attr::NoUnwind),
            false,
        );
        let opcode = m.i32(117);
        let shared = m.bin(left, Bin::LShr, x, one);
        let from_lane = m.call(left, wave, vec![opcode, lane, zero]);
        let dividend = m.bin(left, Bin::Add, shared, from_lane);
        let quotient = m.bin(left, Bin::UDiv, dividend, x);
        m.terminate(left, Term::Br(join));

        let shared = m.bin(right, Bin::LShr, x, one);
        let only_here = m.bin(right, Bin::Add, shared, one);
        let result = m.bin(right, Bin::Sub, only_here, mask);
        m.terminate(right, Term::Br(join));

        let answer = m.phi(join, ty);
        m.set_phi(answer, vec![(quotient, left), (result, right)]);
        m.store(join, ptr, answer);
        m.terminate(join, Term::Ret);
        m
    }

    #[test]
    fn shares_arithmetic_preserves_guarded_division_lane_reads_and_phi_edges() {
        let mut m = diamond();
        assert!(m.move_probe_values(REUSE | FIXED));
        let ops = |b: usize| {
            m.blocks[b]
                .body
                .iter()
                .map(|&i| &m.insts[i as usize].op)
                .collect::<Vec<_>>()
        };
        assert!(matches!(
            ops(0)[..],
            [
                Op::Load(_),
                Op::Cmp(..),
                Op::Bin(Bin::Xor, ..),
                Op::Bin(Bin::LShr, ..)
            ]
        ));
        assert!(matches!(
            ops(1)[..],
            [Op::Call(..), Op::Bin(Bin::Add, ..), Op::Bin(Bin::UDiv, ..)]
        ));
        assert!(matches!(
            ops(2)[..],
            [Op::Bin(Bin::Add, ..), Op::Bin(Bin::Sub, ..)]
        ));
        assert!(matches!(ops(3)[..], [Op::Store(..)]));
        let p = m.blocks[3].phis[0];
        let Op::Phi(edges) = &m.insts[p as usize].op else {
            panic!()
        };
        assert_eq!(
            edges,
            &[
                (V::Inst(m.blocks[1].body[2]), 1),
                (V::Inst(m.blocks[2].body[1]), 2)
            ]
        );
        let add_input = |b: usize, n: usize| {
            let Op::Bin(Bin::Add, v, _) = *ops(b)[n] else {
                panic!()
            };
            v
        };
        assert_eq!(add_input(1, 1), V::Inst(m.blocks[0].body[3]));
        assert_eq!(add_input(1, 1), add_input(2, 0));
    }

    #[test]
    fn only_opted_in_amd_probe_moves_and_scope_restores_byte_identical_default() {
        let plain = diamond().write();
        let translate = |amd, kernel, hash, passes| {
            let old = TEST_HOST_AMD.replace(Some(amd));
            let _scope = by_hash::enter_hash(hash);
            let mut m = diamond();
            tuning::with_kernel(kernel, || m.place_probe_values(passes));
            TEST_HOST_AMD.set(old);
            m.write()
        };
        let direct = || translate(true, LightingKernel::Probe, ACTIVATE_RAYS, REUSE);
        assert_eq!(direct(), plain);
        let (placed, applied) = requested(direct);
        assert!(applied);
        assert_ne!(placed, plain);
        assert_eq!(direct(), plain);
        for (amd, kernel, hash, passes) in [
            (false, LightingKernel::Probe, ACTIVATE_RAYS, REUSE),
            (true, LightingKernel::Gather, ACTIVATE_RAYS, REUSE),
            (true, LightingKernel::Probe, ACTIVATE_RAYS ^ 1, REUSE),
            (true, LightingKernel::Probe, ACTIVATE_RAYS, 0),
        ] {
            let (bytes, applied) = requested(|| translate(amd, kernel, hash, passes));
            assert!(!applied);
            assert_eq!(bytes, plain);
        }
        assert!(lighting_kernel_placed(&[], LightingKernel::Gather).is_err());
        assert_eq!(REQUEST.get(), None);
    }

    #[test]
    fn runtime_v6_ray_placement_is_scoped_to_indirect_companions() {
        let plain = diamond().write();
        let run = |hash| {
            let _scope = by_hash::enter_hash(hash);
            let mut m = diamond();
            m.place_ray_values(REUSE, tuning::SHARE_OFFSETS);
            assert!(!tuning::direct_probe());
            m.write()
        };
        for hash in [
            0xff6f_df23_ce0b_9048,
            0x7188_3e40_620a_567a,
            0x3499_2f2b_65a7_89a5,
        ] {
            assert_eq!(run(hash), plain);
            let (bytes, ok) = requested(|| run(hash));
            assert!(ok);
            assert_ne!(bytes, plain);
            assert_eq!(run(hash), plain);
            assert_eq!(requested(|| run(hash ^ 1)), (plain.clone(), false));
        }
        assert_eq!(REQUEST.get(), None);
    }

    #[test]
    fn placement_keeps_memory_casts_division_and_derivatives_local() {
        let mut m = Module::default();
        let b = m.new_block();
        let ty = m.int(32);
        let float = m.float();
        let ptr = m.global("groups", ty, 3);
        let x = m.load(b, ptr);
        let y = m.cast(b, Cast::Bitcast, x, float);
        m.cast(b, Cast::FpToUi, y, ty);
        m.cast(b, Cast::FpToSi, y, ty);
        for op in [Bin::UDiv, Bin::SDiv, Bin::URem] {
            m.bin(b, op, x, x);
        }
        let unary_ty = m.func_ty(float, vec![ty, float]);
        let unary = m.function("dx.op.unary.f32", unary_ty, Some(Attr::ReadNone), false);
        for opcode in [83, 86, 6] {
            let op = m.i32(opcode);
            m.call(b, unary, vec![op, y]);
        }
        let effects = m.effects();
        let movable: Vec<_> = m.blocks[b]
            .body
            .iter()
            .map(|&i| m.placeable(&effects, i))
            .collect();
        assert_eq!(
            movable,
            [
                false, true, false, false, false, false, false, false, false, true
            ]
        );
    }

    #[test]
    fn a_loop_cannot_pull_a_definition_in_and_irreducible_flow_is_refused() {
        let mut m = Module::default();
        let [entry, head, body, exit] = [(); 4].map(|_| m.new_block());
        let cond = m.bool(true);
        m.terminate(entry, Term::Br(head));
        m.terminate(head, Term::CondBr(cond, body, exit));
        m.terminate(body, Term::Br(head));
        m.terminate(exit, Term::Ret);
        let flow = Flow::new(m.dominator_tree()).unwrap();
        assert_eq!(flow.latest(entry, body), entry);
        assert_eq!(flow.latest(head, body), body);
        m.terminate(entry, Term::CondBr(cond, head, body));
        assert!(Flow::new(m.dominator_tree()).is_none());
    }
}
