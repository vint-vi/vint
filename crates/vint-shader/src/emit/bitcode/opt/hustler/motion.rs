//! Late live-range shortening. Keep all reads, FP arithmetic, wave
//! instructions, phis and branch conditions in their original blocks.
//! Only cheap integer expressions and bit-preserving casts can be cloned.

use super::super::{
    Bin, Cast, Const, Effect, FxHashMap, MdDef, Module, Op, Term, Tree, V, for_each_operand,
    map_operands,
};

// A loop header has a retreating edge in reverse postorder. Restrict
// cross-block moves to the same innermost dominating header. Decline
// irreducible flow instead of moving a definition into another loop.
fn regions(tree: &Tree) -> Option<Vec<usize>> {
    let mut ranks = vec![usize::MAX; tree.idom.len()];
    let mut region = vec![0; ranks.len()];
    for (rank, &b) in tree.order.iter().enumerate() {
        ranks[b] = rank;
    }
    for &b in &tree.order {
        region[b] = region[tree.idom[b]];
        for &p in &tree.preds[b] {
            if ranks[p] < ranks[b] {
                continue;
            }
            let mut d = p;
            while ranks[d] > ranks[b] {
                d = tree.idom[d];
            }
            if d != b {
                return None;
            }
            region[b] = b;
        }
    }
    Some(region)
}

// VINT has no default LICM. For the LoopOnlyDesc profile require a
// unique preheader which unconditionally enters the header. Binding
// creation and annotation with constant arguments are pure. Heap
// indices, cbuffers, memory and the loop's control are never moved.
pub(super) fn loop_descriptors(m: &mut Module) -> usize {
    let tree = m.dominator_tree();
    let Some(region) = regions(&tree) else {
        return 0;
    };
    let effects = m.effects();
    let mut changed = 0;
    for &b in tree.order.iter().skip(1) {
        let pre = tree.idom[b];
        if region[b] != b
            || !matches!(m.blocks[pre].term, Some(Term::Br(to)) if to == b)
            || !tree.preds[b].contains(&pre)
        {
            continue;
        }
        let mut moved = Vec::new();
        let mut body = std::mem::take(&mut m.blocks[b].body);
        body.retain(|&id| {
            let Op::Call(f, args) = &m.insts[id as usize].op else {
                return true;
            };
            if effects[*f as usize] != Effect::Pure {
                return true;
            }
            let constant =
                |v: V| matches!(v, V::Const(i) if !matches!(m.consts[i as usize].1, Const::Undef));
            let safe = match (m.funcs[*f as usize].name.as_str(), args.as_slice()) {
                ("dx.op.createHandleFromBinding", &[op, bind, index, flag]) => {
                    m.int_value(op) == Some(217)
                        && constant(bind)
                        && constant(index)
                        && m.int_k(flag) == Some((1, 0))
                }
                ("dx.op.annotateHandle", &[op, V::Inst(raw), attrs]) => {
                    m.int_value(op) == Some(216) && moved.contains(&raw) && constant(attrs)
                }
                _ => false,
            };
            if safe {
                moved.push(id);
            }
            !safe
        });
        m.blocks[b].body = body;
        changed += moved.len();
        m.blocks[pre].body.extend(moved);
    }
    changed
}

fn cheap(m: &Module, id: u32) -> bool {
    let inst = &m.insts[id as usize];
    let integer = m.int_bits(inst.ty) == Some(32);
    match inst.op {
        Op::Cast(Cast::Bitcast, v) => integer || m.int_bits(m.type_of(v)) == Some(32),
        Op::Cast(Cast::Trunc | Cast::SExt | Cast::ZExt, _) => integer,
        Op::Bin(Bin::Add | Bin::Sub | Bin::Or | Bin::And | Bin::Xor, a, b) => {
            integer && (m.int_k(a).is_some() || m.int_k(b).is_some())
        }
        Op::Bin(Bin::Shl | Bin::AShr | Bin::LShr, _, k) => {
            integer && matches!(m.int_k(k), Some((32, 0..=31)))
        }
        _ => false,
    }
}

#[derive(Clone, Copy)]
struct Use {
    block: usize,
    first: usize,
    last: usize,
}

fn observe(uses: &mut Vec<Use>, block: usize, pos: usize) {
    if let Some(at) = uses.last_mut()
        && at.block == block
    {
        at.last = pos;
    } else {
        uses.push(Use {
            block,
            first: pos,
            last: pos,
        });
    }
}

pub(super) fn rematerialize(m: &mut Module, sink: bool) -> usize {
    let tree = m.dominator_tree();
    let Some(region) = regions(&tree) else {
        return 0;
    };
    let mut allowed = vec![false; m.insts.len()];
    let mut uses: Vec<Vec<Use>> = vec![Vec::new(); m.insts.len()];
    for &b in &tree.order {
        for &i in &m.blocks[b].body {
            allowed[i as usize] = cheap(m, i);
        }
    }
    let mut pin = |v| {
        if let V::Inst(i) = v {
            allowed[i as usize] = false
        }
    };
    for md in &m.mds {
        if let MdDef::Value(_, v) = md {
            pin(*v);
        }
    }
    for &b in &tree.order {
        let block = &m.blocks[b];
        if let Some(Term::CondBr(v, ..)) = block.term {
            pin(v);
        }
        for &p in &block.phis {
            for_each_operand(&m.insts[p as usize].op, &mut pin);
        }
        for (pos, &i) in block.body.iter().enumerate() {
            let op = &m.insts[i as usize].op;
            // Pin heap indices and implicit lane readers, including
            // derivatives, together with all unfamiliar calls.
            let protected = matches!(op, Op::Call(f, _) if !matches!(
                m.funcs[*f as usize].name.as_str(),
                "dx.op.rawBufferLoad.f32" | "dx.op.bufferLoad.f32"
                    | "dx.op.rawBufferStore.f32" | "dx.op.textureLoad.f32"
                    | "dx.op.cbufferLoadLegacy.i32"
            ));
            for_each_operand(op, |v| {
                if protected {
                    pin(v);
                }
                if let V::Inst(d) = v {
                    observe(&mut uses[d as usize], b, pos);
                }
            });
        }
    }
    // Plan readers first. Do not move a producer if its own consumer
    // will move in this pass. Cloning is limited to three destinations.
    let mut moving = vec![false; m.insts.len()];
    let mut replacement = FxHashMap::default();
    let mut before: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
    let mut changes = 0;
    for &b in tree.order.iter().rev() {
        for (pos, &id) in m.blocks[b].body.iter().enumerate().rev() {
            let u = &uses[id as usize];
            if !allowed[id as usize]
                || u.is_empty()
                || u.len() > 3
                || u.iter().any(|site| region[site.block] != region[b])
                || (u.len() == 1 && u[0].block == b && (!sink || u[0].first < pos + 8))
            {
                continue;
            }
            let mut input = None;
            let inst = &m.insts[id as usize];
            for_each_operand(&inst.op, |v| {
                if let V::Inst(i) = v {
                    input = Some(i)
                }
            });
            let Some(input) = input else { continue };
            // Keep the base available independently. Otherwise the clone
            // merely trades one long live range for another.
            if !u.iter().all(|site| {
                uses[input as usize]
                    .iter()
                    .any(|use_| use_.block == site.block && use_.last >= site.first)
            }) {
                continue;
            }
            moving[id as usize] = true;
            allowed[input as usize] = false;
            for (n, site) in u.iter().enumerate() {
                let reader = m.blocks[site.block].body[site.first];
                let new = if n == 0 {
                    id
                } else {
                    let copy = m.insts.len() as u32;
                    m.insts.push(m.insts[id as usize].clone());
                    replacement.insert((site.block, id), V::Inst(copy));
                    copy
                };
                before.entry(reader).or_default().push(new);
            }
            changes += 1;
        }
    }
    if changes == 0 {
        return 0;
    }
    for &b in &tree.order {
        let body = std::mem::take(&mut m.blocks[b].body);
        m.blocks[b].body.reserve(body.len());
        for id in body {
            if moving[id as usize] {
                continue;
            }
            if let Some(prefix) = before.remove(&id) {
                m.blocks[b].body.extend(prefix.into_iter().rev());
            }
            map_operands(&mut m.insts[id as usize].op, |v| match v {
                V::Inst(i) => replacement.get(&(b, i)).copied().unwrap_or(v),
                _ => v,
            });
            m.blocks[b].body.push(id);
        }
    }
    debug_assert!(before.is_empty());
    changes
}
