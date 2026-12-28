//! The two halves of these grouped meshes need not request the same
//! vertex count. Keep the original flat-thread-zero LDS exchange intact,
//! including its invalid-count fallback, but finish it before the long
//! vertex transform. Leave all texture and vertex operations in place.

use super::{
    Bin, Check, Exchange, Mode, Module, Op, Term, Tree, V, by_hash, dominates, for_each_operand,
    pred, successors,
};
use super::{Const, MdDef, TypeDef};
use std::sync::OnceLock;

const PROGRAMS: [u64; 8] = [
    0x89a6_2261_7919_c92a,
    0x9037_76ba_469c_8bac,
    0x9b33_0a4c_15bc_3e97,
    0xa6a6_702e_5c2a_8ba9,
    0xadc5_c689_b055_2cc2,
    0xdf4b_2c77_98c1_4c90,
    0xfe66_0f2d_6d57_de76,
    0xff2a_fa5e_9a46_0ff0,
];

pub(super) fn variant(hash: u64) -> Option<Mode> {
    if PROGRAMS.binary_search(&hash).is_ok()
        || super::indices::PROGRAMS.binary_search(&hash).is_ok()
    {
        Some(Mode::Grouped)
    } else {
        super::variant(hash, Mode::Indices)
    }
}

// Only the reviewed new hooks differ in the selector for earlier modes.
// Keep their existing per-program keys. Any other change still alters
// the hash. New programs use the full sources, including this file.
pub(super) fn prior_key() -> &'static blake3::Hash {
    static KEY: OnceLock<blake3::Hash> = OnceLock::new();
    KEY.get_or_init(|| {
        let mut source = super::suffix::allocation_source().to_string();
        let newline = if source.contains("\r\n") { "\r\n" } else { "\n" };
        for hook in [
            "#[path = \"mesh_grouped.rs\"]\nmod grouped;\n",
            "    Grouped = 5,\n",
            "    if mode == Mode::Grouped {\n        return grouped::variant(hash);\n    }\n",
            "                Ok(\"5\") => Some(Mode::Grouped),\n",
            "    if mode == Mode::Grouped {\n        return grouped::feed(f);\n    }\n",
            "        self.checked_exchange(grouped::active())\n    }\n\n    fn checked_exchange(&self, grouped_mode: bool) -> Option<Exchange> {\n",
            "        if *base as usize + 1 != self.0.globals.len() {\n            return None;\n        }\n",
            "        let code = grouped_mode && m.globals.len() == 2;\n        if code {\n            grouped::constant_table(self)?;\n        }\n",
            "\n                            && !(code && matches!(op, Op::Gep(_, V::Global(1), _)))",
            "                    Op::Load(ptr) if code && grouped::constant_address(self, *ptr) => {}\n",
            "                && !grouped_mode\n",
            "                        name if grouped_mode && grouped::read(name, self.k(*args.first()?)?) => {}\n",
            "        if grouped_mode && !grouped::forward_tail(m, &tree, header) {\n            return None;\n        }\n",
            "        if mode == Mode::Grouped {\n            return grouped::run(&mut self.m, passes);\n        }\n",
        ] {
            source = source.replacen(&hook.replace('\n', newline), "", 1);
        }
        source = source
            .replacen("V::Global(base)", "V::Global(0)", 1)
            .replacen("&m.globals[usize::from(code)..]", "m.globals.as_slice()", 1)
            .replacen(
                &"\n                && !(code && grouped::unreachable_guard_exit(self, &tree, b))\n                && exit.replace(b).is_some()\n            {".replace('\n', newline),
                " && exit.replace(b).is_some() {",
                1,
            );
        source = source.replacen(
            "grouped::prior_key()",
            "blake3::hash(include_bytes!(\"mesh_allocation.rs\"))",
            1,
        );
        blake3::hash(source.as_bytes())
    })
}

pub(super) fn feed(f: &mut by_hash::Feed) -> bool {
    for source in [
        super::suffix::allocation_source().as_bytes(),
        super::suffix::indices_source().as_bytes(),
        super::suffix::grouped_source().as_bytes(),
    ] {
        f.list(blake3::hash(source).as_bytes(), |f, &b| f.u8(b));
    }
    true
}

// Exp, Frc, Log, and the original texture gathers. All stay in their
// original control flow. None is allowed inside the moved sequence.
pub(super) fn read(name: &str, opcode: u32) -> bool {
    matches!(
        (name, opcode),
        ("dx.op.unary.f32", 21..=23) | ("dx.op.textureGather.f32", 73)
    )
}

pub(super) fn active() -> bool {
    super::selected(by_hash::current_hash()) == Some(Mode::Grouped)
}

// Some wind programs have a module-local literal table before the
// exchange. Accept only the lowering's fully initialized i32 array in
// the generic address space. Every read must be bounded in that array.
// The shared pointer-use check still rejects casts, phi nodes, escaping
// pointers and atomics. All stores must address the final LDS global.
pub(super) fn constant_table(check: &Check<'_>) -> Option<()> {
    let m = check.0;
    let [code, _] = m.globals.as_slice() else {
        return None;
    };
    let TypeDef::Array(count, word) = m.types[code.ty.0 as usize] else {
        return None;
    };
    let (ty, Const::Aggregate(values)) = m.consts.get(code.init? as usize)? else {
        return None;
    };
    if code.space != 0
        || *ty != code.ty
        || count == 0
        || count as usize != values.len()
        || !matches!(m.types[word.0 as usize], TypeDef::Int(32))
        || !values.iter().all(|&i| check.k(V::Const(i)).is_some())
        || m.mds.iter().any(|md| {
            matches!(md, MdDef::Value(_, V::Inst(i))
            if matches!(m.types[m.insts[*i as usize].ty.0 as usize], TypeDef::Ptr(..)))
        })
    {
        return None;
    }
    Some(())
}

pub(super) fn constant_address(check: &Check<'_>, ptr: V) -> bool {
    let Some(Op::Gep(ty, V::Global(0), indices)) = check.op(ptr) else {
        return false;
    };
    let m = check.0;
    let TypeDef::Array(count, word) = m.types[ty.0 as usize] else {
        return false;
    };
    let &[zero, index] = indices.as_slice() else {
        return false;
    };
    if *ty != m.globals[0].ty
        || !matches!(m.types[m.type_of(ptr).0 as usize], TypeDef::Ptr(t, 0) if t == word)
        || check.k(zero) != Some(0)
    {
        return false;
    }
    if let Some(k) = check.k(index) {
        return k < count;
    }
    let Some(&Op::Select(test, last, inner)) = check.op(index) else {
        return false;
    };
    check.k(last) == count.checked_sub(1)
        && matches!(check.op(test), Some(&Op::Cmp(pred::IUGT, a, b)) if a == inner && b == last)
}

// The shared exchange recognizer follows empty edges in this suffix.
// Prove those walks terminate before inspecting the late request.
pub(super) fn forward_tail(m: &Module, tree: &Tree, header: usize) -> bool {
    let mut seen = vec![false; m.blocks.len()];
    let mut tail = false;
    for &b in &tree.order {
        seen[b] = true;
        tail |= b == header;
        if tail && successors(m.blocks[b].term).iter().any(|&next| seen[next]) {
            return false;
        }
    }
    tail
}

// The original lowering inserts a fresh, bounded counter for each loop.
// Require the exact induction and the edge polarity, including the two
// forms in which a guest condition can end the loop earlier. There must
// be no other entrance, backedge or reset of the counter.
fn bounded_backedge(check: &Check<'_>, tree: &Tree, head: usize, latch: usize) -> Option<()> {
    let m = check.0;
    let Term::CondBr(test, yes, no) = m.blocks[latch].term? else {
        return None;
    };
    if yes == no || !dominates(tree, head, latch) {
        return None;
    }
    let (limit, cmp) = if yes == head {
        let limit = match check.op(test)? {
            &Op::Bin(Bin::And, _, bound) => bound,
            _ => test,
        };
        (limit, pred::IULT)
    } else if no == head {
        let limit = match check.op(test)? {
            &Op::Bin(Bin::Or, _, bound) => bound,
            _ => test,
        };
        (limit, pred::IUGE)
    } else {
        return None;
    };
    let &Op::Cmp(op, next @ V::Inst(step), cap) = check.op(limit)? else {
        return None;
    };
    if op != cmp || check.k(cap)? != 256 || !m.blocks[latch].body.contains(&step) {
        return None;
    }
    let counter @ V::Inst(phi) = check.bin(next, Bin::Add, 1)? else {
        return None;
    };
    let Op::Phi(values) = check.op(counter)? else {
        return None;
    };
    let &[(seed, from), (update, back)] = values.as_slice() else {
        return None;
    };
    let incoming = &tree.preds[head];
    (m.blocks[head].phis.contains(&phi)
        && check.k(seed)? == 0
        && update == next
        && back == latch
        && from != back
        && incoming.len() == 2
        && incoming.contains(&from)
        && incoming.contains(&back))
    .then_some(())
}

// Wind shaders have a second return on the lowering's 256-iteration
// safety guard. The guest loop skips zero and exits after exactly 1..255
// iterations, before that guard can fire. Preserve both guards, all
// branches and the return in the output. Ignore only the impossible edge
// when proving that the original single request postdominates entry.
pub(super) fn unreachable_guard_exit(check: &Check<'_>, tree: &Tree, exit: usize) -> bool {
    let block = &check.0.blocks[exit];
    matches!(block.term, Some(Term::Ret))
        && block.body.is_empty()
        && block.phis.is_empty()
        && !tree.preds[exit].is_empty()
        && tree.preds[exit]
            .iter()
            .all(|&latch| guarded_latch(check, tree, latch, exit).is_some())
}

fn guarded_latch(check: &Check<'_>, tree: &Tree, latch: usize, exit: usize) -> Option<()> {
    let m = check.0;
    let Term::CondBr(safety, head, abort) = m.blocks[latch].term? else {
        return None;
    };
    // In this case the latch has only a direct unsigned cap test. An
    // additional guest predicate here could take the return at any time.
    if abort != exit || !matches!(check.op(safety)?, Op::Cmp(pred::IULT, ..)) {
        return None;
    }
    bounded_backedge(check, tree, head, latch)?;
    let &[body] = tree.preds[latch].as_slice() else {
        return None;
    };
    let Term::CondBr(done, leave, again) = m.blocks[body].term? else {
        return None;
    };
    let &Op::Cmp(pred::EQ, next @ V::Inst(step), limit @ V::Inst(bound)) = check.op(done)? else {
        return None;
    };
    let guest @ V::Inst(phi) = check.bin(next, Bin::Add, 1)? else {
        return None;
    };
    let Op::Phi(values) = check.op(guest)? else {
        return None;
    };
    let &[(seed, start), (update, back)] = values.as_slice() else {
        return None;
    };
    let &[gate] = tree.preds[start].as_slice() else {
        return None;
    };
    let Term::CondBr(empty, skip, enter) = m.blocks[gate].term? else {
        return None;
    };
    let &Op::Cmp(pred::EQ, tested, zero) = check.op(empty)? else {
        return None;
    };
    // Same 32-bit bound in the entry test and every iteration. Both
    // counters start at zero on the sole entry edge, and both advance
    // exactly once per backedge. Neither can wrap before equality.
    check.bin(limit, Bin::LShr, 24)?;
    let &definition = tree
        .order
        .iter()
        .find(|&&b| m.blocks[b].body.contains(&bound))?;
    (again == latch
        && leave != latch
        && m.blocks[head].body.contains(&step)
        && m.blocks[head].phis.contains(&phi)
        && check.k(seed)? == 0
        && update == next
        && back == latch
        && start != latch
        && tree.preds[head].contains(&start)
        && matches!(m.blocks[start].term, Some(Term::Br(t)) if t == head)
        && enter == start
        && skip != start
        && tested == limit
        && check.k(zero)? == 0
        && dominates(tree, definition, gate)
        && matches!(m.types[m.type_of(limit).0 as usize], TypeDef::Int(32))
        && matches!(m.types[m.type_of(next).0 as usize], TypeDef::Int(32))
        && dominates(tree, gate, head)
        && dominates(tree, head, body))
    .then_some(())
}

// Every cycle contains a retreating edge in reverse postorder. Require
// strictly disjoint bounded intervals inside the original active arm.
// The unique exit, request and barrier then postdominate the early test
// on all executions, including lanes that skip the entire transform.
fn vertex_loops(check: &Check<'_>, x: &Exchange, early: usize) -> Option<()> {
    let tree = &x.tree;
    let m = check.0;
    let Term::CondBr(_, active, skip) = m.blocks[early].term? else {
        return None;
    };
    if active == skip || tree.preds[active] != [early] || tree.preds[skip] != [early] {
        return None;
    }
    let mut rank = vec![usize::MAX; m.blocks.len()];
    let mut last = None;
    for (i, &b) in tree.order.iter().enumerate() {
        rank[b] = i;
        for &next in successors(m.blocks[b].term).iter() {
            if rank[next] > i {
                continue;
            }
            if last.is_some_and(|end| rank[next] <= end)
                || !dominates(tree, active, next)
                || next == active
                || rank[x.header] != usize::MAX
            {
                return None;
            }
            bounded_backedge(check, tree, next, b)?;
            last = Some(i);
        }
    }
    Some(())
}

pub(super) fn run(m: &mut Module, passes: u32) -> u32 {
    m.optimise(passes);
    let check = Check(m);
    if let Some(join) = check.index_join() {
        if let Some(plan) = check.exchange().and_then(|x| advance(&check, &x)) {
            plan.apply(m);
        } else if super::indices::PROGRAMS
            .binary_search(&by_hash::current_hash())
            .is_err()
        {
            return passes;
        }
        // On the seven original mode-4 programs keep the already proven
        // index join even if an allocation cannot be advanced.
        join.apply(m);
    }
    passes
}

struct Advance {
    early: usize,
    header: usize,
    commit: usize,
    prefix: usize,
}

// The old and new blocks reconverge on either side of a divergent
// transform. Only repeat reads of already wave-uniform values may cross
// that work. The validity bit depends exclusively on the two original
// broadcasts, so neither the flag nor either fallback count depends on
// which active lane supplies the three reads at this point.
fn validity_read(check: &Check<'_>, invalid: V, counts: [V; 2]) -> Option<V> {
    let &Op::Cmp(pred::EQ, masked, one) = check.op(invalid)? else {
        return None;
    };
    let &Op::Bin(Bin::And, mask, lane) = check.op(masked)? else {
        return None;
    };
    let &[bit] = check.call(lane, "dx.op.waveReadLaneFirst.i32", 118)? else {
        return None;
    };
    let &Op::Select(bad, yes, no) = check.op(bit)? else {
        return None;
    };
    (check.k(one)? == 1
        && check.k(mask)? == 1
        && check.k(yes)? == 1
        && check.k(no)? == 0
        && check.mesh_bad_count(bad, counts, 4))
    .then_some(lane)
}

fn advance(check: &Check<'_>, x: &Exchange) -> Option<Advance> {
    let m = check.0;
    let header = x.header;
    let commit = x.set.block;
    let [request, clear, mark, barrier] = x.writes_and_barrier;
    let preds = &x.tree.preds;

    // The two original wave values are already available together at the
    // branch into the transform. Their definitions and the branch operands
    // do not move. Bounded single-exit control and dominance ensure every
    // lane reaches both the old and the new exchange exactly once.
    let &Op::Bin(Bin::Or, shifted, vertices) = check.op(x.packed)? else {
        return None;
    };
    let primitives = check.bin(shifted, Bin::Shl, 12)?;
    let counts = [
        check.mesh_broadcast_count(vertices, x.invalid)?,
        check.mesh_broadcast_count(primitives, x.invalid)?,
    ];
    if counts[0] == counts[1] {
        return None;
    }
    for count in counts {
        let &[_] = check.call(count, "dx.op.waveReadLaneFirst.i32", 118)? else {
            return None;
        };
    }
    let moved = [
        validity_read(check, x.invalid, counts)?,
        vertices,
        primitives,
    ];
    if !moved
        .iter()
        .all(|v| matches!(v, V::Inst(id) if m.blocks[header].body.contains(id)))
    {
        return None;
    }
    let early = x.tree.order.iter().copied().find(|&b| {
        counts
            .iter()
            .all(|v| matches!(v, V::Inst(i) if m.blocks[b].body.contains(i)))
    })?;
    if early == header
        || !dominates(&x.tree, early, header)
        || !matches!(m.blocks[early].term, Some(Term::CondBr(..)))
        || !m.blocks[commit].phis.is_empty()
        || request.block != clear.block
        || barrier.pos != 0
    {
        return None;
    }
    vertex_loops(check, x, early)?;
    // The three outgoing edges change predecessor identity. Preserve
    // every phi by declining any target that would need a new edge label.
    for block in [early, header, commit] {
        if successors(m.blocks[block].term)
            .iter()
            .any(|&b| !m.blocks[b].phis.is_empty())
        {
            return None;
        }
    }
    let Term::CondBr(_, writer, skip) = m.blocks[header].term? else {
        return None;
    };
    let Term::CondBr(invalid, bad, good) = m.blocks[writer].term? else {
        return None;
    };
    let goes_to_commit = |b: usize| matches!(m.blocks[b].term, Some(Term::Br(v)) if v == commit);
    let empty = |b: usize, from: usize| {
        b == commit
            || (preds[b] == [from]
                && m.blocks[b].body.is_empty()
                && m.blocks[b].phis.is_empty()
                && goes_to_commit(b))
    };
    if writer != request.block
        || bad != mark.block
        || invalid != x.invalid
        || preds[writer] != [header]
        || preds[bad] != [writer]
        || !m.blocks[bad].phis.is_empty()
        || !goes_to_commit(bad)
        || !empty(skip, header)
        || !empty(good, writer)
        || preds[commit].len() != 3
    {
        return None;
    }
    let prefix = x.flag.pos + 1;
    let mut ready = vec![false; m.insts.len()];
    let mut b = early;
    loop {
        for &id in m.blocks[b].phis.iter().chain(&m.blocks[b].body) {
            ready[id as usize] = true;
        }
        if x.tree.idom[b] == b {
            break;
        }
        b = x.tree.idom[b];
    }
    // Check all dependencies, including branch selectors. In particular a
    // triangle-index phi in the old header is not available before the
    // transform. Only the count arithmetic, three LDS stores, one barrier,
    // two LDS reads and count call may cross the vertex work.
    for (b, ids) in [
        (header, m.blocks[header].body.as_slice()),
        (writer, m.blocks[writer].body.as_slice()),
        (bad, m.blocks[bad].body.as_slice()),
        (commit, m.blocks[commit].body.get(..prefix)?),
    ] {
        for &id in ids {
            let op = &m.insts[id as usize].op;
            match op {
                Op::Bin(Bin::And | Bin::Or | Bin::LShr | Bin::Shl, ..)
                | Op::Cmp(..)
                | Op::Select(..)
                | Op::Store(..) => {}
                Op::Gep(..) if check.mesh_lds_index(V::Inst(id)).is_some() => {}
                Op::Load(..) if id == x.word.id || id == x.flag.id => {}
                Op::Call(..) if id == barrier.id || id == x.set.id => {}
                Op::Call(..) if b == header && moved.contains(&V::Inst(id)) => {}
                _ => return None,
            }
            let mut valid = true;
            for_each_operand(op, |v| {
                if let V::Inst(i) = v {
                    valid &= ready[i as usize];
                }
            });
            if !valid {
                return None;
            }
            ready[id as usize] = true;
        }
        if b != commit
            && let Some(Term::CondBr(V::Inst(i), ..)) = m.blocks[b].term
            && !ready[i as usize]
        {
            return None;
        }
    }
    Some(Advance {
        early,
        header,
        commit,
        prefix,
    })
}

impl Advance {
    fn apply(self, m: &mut Module) {
        let Self {
            early,
            header,
            commit,
            prefix,
        } = self;
        let transform = m.blocks[early].term;
        let exports = m.blocks[commit].term;
        let request = std::mem::take(&mut m.blocks[header].body);
        m.blocks[early].body.extend(request);
        m.blocks[early].term = m.blocks[header].term;
        m.blocks[commit].term = transform;
        m.blocks[header].body = m.blocks[commit].body.split_off(prefix);
        m.blocks[header].term = exports;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{map_operands, pred, tests::fixture};
    use super::*;
    use crate::emit::bitcode::Attr;

    #[test]
    fn grouped_keeps_earlier_variants_and_selects_only_new_meshes() {
        for id in PROGRAMS {
            assert_eq!(super::super::variant(id, Mode::Indices), None);
            assert_eq!(
                super::super::variant(id, Mode::Grouped),
                Some(Mode::Grouped)
            );
        }
        for id in super::super::indices::PROGRAMS {
            assert_eq!(
                super::super::variant(id, Mode::Indices),
                Some(Mode::Indices)
            );
            assert_eq!(variant(id), Some(Mode::Grouped));
        }
        for id in super::super::PROGRAMS
            .into_iter()
            .chain(super::super::EXTENDED)
            .chain([0])
        {
            assert_eq!(variant(id), super::super::variant(id, Mode::Indices));
        }
    }

    #[test]
    fn grouped_accepts_only_bounded_immutable_table_reads() {
        for change in [
            "literal",
            "clamp",
            "write",
            "unbounded",
            "outside",
            "mutable",
            "space",
            "escape",
        ] {
            let (mut shader, _) = fixture("invalid");
            let b = shader.entry;
            let m = &mut shader.m;
            for inst in &mut m.insts {
                map_operands(&mut inst.op, |v| {
                    if v == V::Global(0) { V::Global(1) } else { v }
                });
            }
            let zero = m.i32(0);
            let one = m.i32(1);
            let two = m.i32(2);
            let array = m.array(2, shader.t.i32);
            let words = m.aggregate(array, &[zero, one]);
            m.constant_global("code", words);
            m.globals.swap(0, 1);
            let raw = m.bin(b, Bin::Add, one, two);
            let test = m.cmp(b, pred::IUGT, raw, one);
            let at = match change {
                "literal" => zero,
                "outside" => two,
                "unbounded" => raw,
                _ => m.select(b, test, one, raw),
            };
            let p = m.element(b, V::Global(0), at);
            m.load(b, p);
            match change {
                "mutable" => m.globals[0].init = None,
                "space" => m.globals[0].space = 3,
                "write" => m.store(b, p, zero),
                "escape" => {
                    m.select(b, test, p, p);
                }
                _ => {}
            }
            assert!(Check(m).checked_exchange(false).is_none());
            assert_eq!(
                Check(m).checked_exchange(true).is_some(),
                matches!(change, "clamp" | "literal"),
                "{change}"
            );
        }
    }

    #[test]
    fn grouped_only_discounts_the_unreachable_guard_return() {
        use crate::emit::shader::Shader;
        for change in [
            "exact",
            "zero enters",
            "nonzero skips",
            "other bound",
            "wide",
            "off by one",
            "reset",
            "wrap",
            "wrong polarity",
            "extra exit",
            "abort effect",
            "early abort",
        ] {
            let mut shader = Shader::new(false);
            let m = &mut shader.m;
            let gate = shader.entry;
            let start = m.new_block();
            let head = m.new_block();
            let body = m.new_block();
            let latch = m.new_block();
            let exit = m.new_block();
            let abort = m.new_block();
            let zero = m.i32(0);
            let one = m.i32(1);
            let source = m.i32(u32::MAX);
            let shift = m.i32(if change == "wide" { 23 } else { 24 });
            let limit = m.bin(gate, Bin::LShr, source, shift);
            let empty = m.cmp(
                gate,
                pred::EQ,
                limit,
                if change == "zero enters" { one } else { zero },
            );
            let guest = m.phi(head, shader.t.i32);
            let guard = m.phi(head, shader.t.i32);
            let next = m.bin(
                head,
                Bin::Add,
                guest,
                if change == "wrap" { source } else { one },
            );
            let bound = if change == "other bound" {
                source
            } else {
                limit
            };
            let done = m.cmp(body, pred::EQ, next, bound);
            let tick = m.bin(latch, Bin::Add, guard, one);
            let cap = m.i32(256);
            let safe = m.cmp(latch, pred::IULT, tick, cap);
            let test = if change == "early abort" {
                m.bin(latch, Bin::And, empty, safe)
            } else {
                safe
            };
            let seed = if change == "off by one" { one } else { zero };
            let update = if change == "reset" { zero } else { next };
            m.set_phi(guest, vec![(seed, start), (update, latch)]);
            m.set_phi(guard, vec![(zero, start), (tick, latch)]);
            m.terminate(
                gate,
                match change {
                    "nonzero skips" => Term::CondBr(empty, start, exit),
                    "extra exit" => Term::CondBr(empty, abort, start),
                    _ => Term::CondBr(empty, exit, start),
                },
            );
            m.terminate(start, Term::Br(head));
            m.terminate(head, Term::Br(body));
            m.terminate(
                body,
                if change == "wrong polarity" {
                    Term::CondBr(done, latch, exit)
                } else {
                    Term::CondBr(done, exit, latch)
                },
            );
            m.terminate(latch, Term::CondBr(test, head, abort));
            if change == "abort effect" {
                m.bin(abort, Bin::Add, zero, one);
            }
            m.terminate(abort, Term::Ret);
            m.terminate(exit, Term::Ret);
            let tree = m.dominator_tree();
            assert_eq!(
                unreachable_guard_exit(&Check(m), &tree, abort),
                change == "exact",
                "{change}"
            );
            assert!(!unreachable_guard_exit(&Check(m), &tree, exit));
        }
    }

    #[test]
    fn grouped_requires_an_unavoidable_bound_on_every_retreating_edge() {
        use crate::emit::shader::Shader;
        for change in [
            "direct",
            "early break",
            "opposite",
            "wrap",
            "step",
            "seed",
            "reset",
            "polarity",
            "ignored",
            "wider",
            "unconditional",
        ] {
            let mut shader = Shader::new(false);
            let m = &mut shader.m;
            let start = shader.entry;
            let head = m.new_block();
            let latch = m.new_block();
            let end = m.new_block();
            let zero = m.i32(0);
            let one = m.i32(1);
            let cap = m.i32(if change == "wider" { 257 } else { 256 });
            let seed = if change == "seed" { one } else { zero };
            let step = match change {
                "wrap" => m.i32(u32::MAX),
                "step" => zero,
                _ => one,
            };
            let counter = m.phi(head, shader.t.i32);
            let next = m.bin(latch, Bin::Add, counter, step);
            let carried = if change == "reset" { zero } else { next };
            m.set_phi(counter, vec![(seed, start), (carried, latch)]);
            let again = m.cmp(latch, pred::IULT, next, cap);
            let stop = m.cmp(latch, pred::IUGE, next, cap);
            let guest = m.cmp(latch, pred::EQ, next, one);
            let test = match change {
                "early break" => m.bin(latch, Bin::And, guest, again),
                "opposite" => m.bin(latch, Bin::Or, guest, stop),
                "ignored" => m.bin(latch, Bin::Or, guest, again),
                _ => again,
            };
            m.terminate(start, Term::Br(head));
            m.terminate(head, Term::Br(latch));
            m.terminate(
                latch,
                match change {
                    "unconditional" => Term::Br(head),
                    "polarity" | "opposite" => Term::CondBr(test, end, head),
                    _ => Term::CondBr(test, head, end),
                },
            );
            m.terminate(end, Term::Ret);
            let tree = m.dominator_tree();
            assert!(!forward_tail(m, &tree, head));
            assert_eq!(
                bounded_backedge(&Check(m), &tree, head, latch).is_some(),
                matches!(change, "direct" | "early break" | "opposite"),
                "{change}"
            );
        }
    }

    #[test]
    fn grouped_preserves_thread_zero_and_rejects_unavailable_operands() {
        for change in [
            "",
            "late",
            "edge",
            "other call",
            "extra wave",
            "varying bit",
            "raw count",
            "invalid",
        ] {
            let (mut s, _) = fixture(if change == "invalid" { change } else { "" });
            let early = s.entry;
            let c = Check(&s.m);
            let x = c.exchange().unwrap();
            let header = x.header;
            let commit = x.set.block;
            let &Op::Bin(Bin::Or, shifted, vertices) = c.op(x.packed).unwrap() else {
                panic!()
            };
            let primitives = c.bin(shifted, Bin::Shl, 12).unwrap();
            let raw = [vertices, primitives].map(|v| c.mesh_broadcast_count(v, x.invalid).unwrap());
            let count = s.m.blocks[header].body.remove(0);
            assert_eq!(V::Inst(count), raw[1]);
            s.m.blocks[early].body.push(count);
            let first = raw.map(|v| {
                s.op(
                    early,
                    "waveReadLaneFirst.i32",
                    Attr::ReadOnly,
                    s.t.i32,
                    118,
                    &[v],
                )
            });
            let m = &mut s.m;
            for &id in &m.blocks[header].body {
                map_operands(&mut m.insts[id as usize].op, |v| {
                    raw.iter().position(|&r| r == v).map_or(v, |k| first[k])
                });
            }
            if change == "varying bit" {
                let V::Inst(id) = validity_read(&Check(m), x.invalid, first).unwrap() else {
                    unreachable!()
                };
                let Op::Call(_, args) = &mut m.insts[id as usize].op else {
                    unreachable!()
                };
                args[1] = raw[0];
            } else if change == "raw count" {
                // An available lane-local value is not a count broadcast.
                let id = m.blocks[header].body[0];
                map_operands(&mut m.insts[id as usize].op, |v| {
                    if v == first[1] { raw[1] } else { v }
                });
            }
            let active = m.new_block();
            let skip = m.new_block();
            let guard = m.cmp(early, pred::IULT, first[0], first[1]);
            m.terminate(early, Term::CondBr(guard, active, skip));
            m.terminate(active, Term::Br(header));
            m.terminate(skip, Term::Br(header));
            let phi = m.phi(header, s.t.i32);
            m.set_phi(phi, vec![(first[0], active), (first[1], skip)]);
            if change == "late" {
                m.cmp(header, pred::EQ, first[0], phi);
            } else if change == "edge" {
                let p = m.phi(active, s.t.i32);
                m.set_phi(p, vec![(first[0], early)]);
            } else if change == "other call" {
                let z = m.f32(0);
                s.op(header, "unary.f32", Attr::ReadNone, s.t.f32, 6, &[z]);
            } else if change == "extra wave" {
                s.op(
                    header,
                    "waveReadLaneFirst.i32",
                    Attr::ReadOnly,
                    s.t.i32,
                    118,
                    &[raw[0]],
                );
            }
            let m = &mut s.m;
            let c = Check(m);
            let x = c.exchange().unwrap();
            let plan = advance(&c, &x);
            if !change.is_empty() {
                assert!(plan.is_none(), "{change}");
                continue;
            }
            plan.unwrap().apply(m);
            let after = Check(m).exchange().unwrap();
            assert_eq!(after.header, early);
            assert_eq!(after.invalid, x.invalid);
            assert_eq!(after.packed, x.packed);
            assert_eq!(after.set.id, x.set.id);
            assert!(dominates(&after.tree, commit, active));
            assert!(dominates(&after.tree, commit, skip));
            assert_eq!(m.blocks[header].phis.len(), 1);
            assert_eq!(
                after.writes_and_barrier.map(|s| s.id),
                x.writes_and_barrier.map(|s| s.id)
            );
        }
    }
}
