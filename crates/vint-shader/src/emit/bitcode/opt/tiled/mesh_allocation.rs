//! Request the exact mesh output count as soon as the group has its header.
//!
//! The selected transforms pack two seven-bit counts minus one in a common
//! SRV word. Ordinary lowering broadcasts the request via two LDS words and
//! a group barrier at the end of the vertex work. Prove the header is the
//! same in every wave, that exactly one thread makes the request and that
//! the private LDS exchange has no other purpose. No resource access moves.

use super::{
    Bin, Cast, Const, DEAD, FIXED, FOLD, MdDef, Module, Op, REUSE, ROOT_CBV_SPACE, SLOT_SHIFTS,
    SLOT_TABLES, Term, Tree, TypeDef, V, for_each_operand, map_operands, pred,
    rows::{self, Check},
    successors,
};
use crate::emit::{
    self, by_hash, lower,
    shader::{Mesh, Shader, USER_DATA_SPACE},
    tuning,
};
use std::sync::OnceLock;

#[path = "mesh_exports.rs"]
mod exports;
#[path = "mesh_grouped.rs"]
mod grouped;
#[path = "mesh_indices.rs"]
mod indices;
#[path = "mesh_suffix.rs"]
mod suffix;
#[path = "mesh_outdoor.rs"]
mod outdoor;

// Seven audited transforms and six with byte-identical ordinary DXIL.
const PROGRAMS: [u64; 13] = [
    0x3595_cb5d_0495_7f19,
    0x3c06_7b19_9b10_fea2,
    0x53a2_a19c_f91c_6088,
    0x5bd9_5fde_c765_c0d6,
    0x649a_a1b6_4998_a5f2,
    0xb7a8_1f5b_96f4_ca93,
    0xb960_b305_bfb0_4b24,
    0xbb25_605b_faf6_2070,
    0xcf43_bdbf_c75c_9296,
    0xea2e_adde_5509_0b27,
    0xecfe_2f83_17bd_a619,
    0xef54_0905_3e14_aa82,
    0xfd3e_0589_0994_5af2,
];

// Additional depth, cascade, skinned and material producers selected by
// measured draw cost and low pixel activity. They need the same full proof.
const EXTENDED: [u64; 8] = [
    0x02df_3d73_364d_5969,
    0x0a2e_a81c_a59d_6510,
    0x29f7_805f_fefc_2e63,
    0x3033_2cf8_7c4e_0eae,
    0x377b_1b52_1f53_dee9,
    0x7923_14ea_e4f7_da77,
    0xdb87_5f50_a166_bd91,
    0xe2bf_b468_0f41_ceec,
];
const REQUIRED: u32 = DEAD | FOLD | REUSE | FIXED;

fn compatible(options: u32) -> bool {
    // MESH_GUARDS can run a second DEAD after changing the control flow.
    // Here the unused barrier declaration and sole LDS global have both
    // been retired. Keep the original lowering for that combination.
    options & REQUIRED == REQUIRED && options & tuning::MESH_GUARDS == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Mode {
    Counts = 1,
    Exports = 2,
    Extended = 3,
    Indices = 4,
    Grouped = 5,
    Suffix = 6,
}

fn variant(hash: u64, mode: Mode) -> Option<Mode> {
    if mode == Mode::Suffix {
        return suffix::variant(hash);
    }
    if mode == Mode::Grouped {
        return grouped::variant(hash);
    }
    if PROGRAMS.binary_search(&hash).is_ok() {
        // Extending coverage does not change these thirteen translations
        // or their per-program rule keys.
        Some(if mode == Mode::Counts {
            mode
        } else {
            Mode::Exports
        })
    } else if matches!(mode, Mode::Extended | Mode::Indices)
        && EXTENDED.binary_search(&hash).is_ok()
    {
        Some(Mode::Extended)
    } else if mode == Mode::Indices && indices::PROGRAMS.binary_search(&hash).is_ok() {
        Some(Mode::Indices)
    } else {
        None
    }
}

fn selected(hash: u64) -> Option<Mode> {
    static MODE: OnceLock<Option<Mode>> = OnceLock::new();
    let mode =
        cfg!(test).then(|| *MODE.get_or_init(
            || match std::env::var("VINT_NATIVE_MESH_ALLOCATION").as_deref() {
                Ok("1") => Some(Mode::Counts),
                Ok("2") => Some(Mode::Exports),
                Ok("3") => Some(Mode::Extended),
                Ok("4") => Some(Mode::Indices),
                Ok("5") => Some(Mode::Grouped),
                Ok("6") => Some(Mode::Suffix),
                _ => None,
            },
        )).flatten().or_else(|| outdoor::mode(hash))?;
    let mode = variant(hash, mode)?;
    (compatible(emit::shader_opt() | tuning::extra(hash))
        && emit::host_is_amd_vendor()
        && lower::tiled_rdna())
    .then_some(mode)
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    let Some(mode) = selected(hash) else {
        return false;
    };
    outdoor::feed(hash, f);
    f.u64(15);
    f.u8(mode as u8);
    rows::feed(f);
    if mode == Mode::Suffix {
        return suffix::feed(f);
    }
    if mode == Mode::Grouped {
        return grouped::feed(f);
    }
    f.list(
        grouped::prior_key().as_bytes(),
        |f, &b| f.u8(b),
    );
    if matches!(mode, Mode::Exports | Mode::Extended) {
        f.list(
            blake3::hash(include_bytes!("mesh_exports.rs")).as_bytes(),
            |f, &b| f.u8(b),
        );
    }
    if mode == Mode::Indices {
        f.list(
            blake3::hash(suffix::indices_source().as_bytes()).as_bytes(),
            |f, &b| f.u8(b),
        );
    }
    true
}

#[derive(Clone, Copy)]
struct Site {
    block: usize,
    pos: usize,
    id: u32,
}

impl Site {
    fn before(self, other: Self) -> bool {
        self.block == other.block && self.pos < other.pos
    }
}

fn dominates(tree: &Tree, parent: usize, mut child: usize) -> bool {
    while parent != child {
        if tree.idom[child] == child || tree.idom[child] == usize::MAX {
            return false;
        }
        child = tree.idom[child];
    }
    true
}

// Verified only after rejecting all reachable back edges.
fn linear(m: &Module, mut block: usize, end: usize, avoid: Option<usize>) -> bool {
    while block != end {
        if avoid == Some(block) {
            return false;
        }
        let Some(Term::Br(next)) = m.blocks[block].term else {
            return false;
        };
        block = next;
    }
    true
}

struct Plan {
    at: usize,
    low: V,
    high: V,
    invalid: V,
    word: Site,
    flag: Site,
    set: Site,
    discard: [Site; 4],
}

struct Exchange {
    tree: Tree,
    header: usize,
    packed: V,
    invalid: V,
    word: Site,
    flag: Site,
    set: Site,
    writes_and_barrier: [Site; 4],
}

fn once(slot: &mut Option<Site>, site: Site) -> Option<()> {
    slot.replace(site).is_none().then_some(())
}

impl Check<'_> {
    fn mesh_lds_index(&self, pointer: V) -> Option<u32> {
        let Op::Gep(_, V::Global(base), indices) = self.op(pointer)? else {
            return None;
        };
        if *base as usize + 1 != self.0.globals.len() {
            return None;
        }
        let &[zero, slot] = indices.as_slice() else {
            return None;
        };
        (self.k(zero)? == 0).then_some(self.k(slot)?)
    }

    // Evaluate the guest's logical-thread expression for every physical
    // thread. Do not assume that a first active lane is thread zero.
    fn mesh_lane(&self, v: V, lane: u32, depth: u8) -> Option<u32> {
        if let Some(k) = self.k(v) {
            return Some(k);
        }
        if depth == 0 {
            return None;
        }
        let value = |x| self.mesh_lane(x, lane, depth - 1);
        Some(match *self.op(v)? {
            Op::Bin(op, a, b) => {
                let (a, b) = (value(a)?, value(b)?);
                match op {
                    Bin::Add => a.wrapping_add(b),
                    Bin::Sub => a.wrapping_sub(b),
                    Bin::Shl => a.checked_shl(b)?,
                    Bin::LShr => a.checked_shr(b)?,
                    Bin::And => a & b,
                    _ => return None,
                }
            }
            Op::Cmp(c, a, b) => {
                let (a, b) = (value(a)?, value(b)?);
                u32::from(match c {
                    pred::EQ => a == b,
                    pred::IULT => a < b,
                    pred::IUGE => a >= b,
                    _ => return None,
                })
            }
            Op::Select(c, a, b) => value(if value(c)? != 0 { a } else { b })?,
            Op::Call(..) => {
                if self.call(v, "dx.op.flattenedThreadIdInGroup.i32", 96) == Some(&[]) {
                    lane
                } else if let Some(&[x]) = self.call(v, "dx.op.unaryBits.i32", 31) {
                    value(x)?.count_ones()
                } else {
                    let &[width, offset, x] = self.call(v, "dx.op.tertiary.i32", 52)? else {
                        return None;
                    };
                    let (width, offset) = (self.k(width)?, self.k(offset)?);
                    if width == 0 || width >= 32 || offset > 32 - width {
                        return None;
                    }
                    (value(x)? >> offset) & ((1 << width) - 1)
                }
            }
            _ => return None,
        })
    }

    // Only a defined, uniformly addressed read can be the source of a
    // group-uniform word. Check the descriptor class, requested component
    // and unused offset. No writable handle or implicit derivative is
    // admissible. The SSA instruction doing the read stays in place.
    fn mesh_read(&self, read: V, lane: u32, known: impl Fn(V) -> bool) -> bool {
        if lane > 3 {
            return false;
        }
        if let Some(&[h, row]) = self.call(read, "dx.op.cbufferLoadLegacy.i32", 59) {
            return [48, 64].into_iter().any(|bytes| {
                self.root(h, &[13, bytes], 0, USER_DATA_SPACE, 2).is_some()
                    && self.k(row).is_some_and(|r| r < bytes / 16)
            });
        }
        let (id, address) = if let Some((h, addr)) = self.raw(read, 1) {
            if lane != 0 {
                return false;
            }
            if [SLOT_TABLES, SLOT_SHIFTS].iter().any(|&s| {
                self.root(h, &[11, 0], u32::from(s), ROOT_CBV_SPACE, 0)
                    .is_some()
            }) {
                return known(addr);
            }
            (self.annotated(h, &[11, 0]), addr)
        } else if let Some(&[h, addr, V::Const(offset)]) =
            self.call(read, "dx.op.bufferLoad.f32", 68)
        {
            if lane != 0 || !matches!(self.0.consts[offset as usize].1, Const::Undef) {
                return false;
            }
            (self.annotated(h, &[10, 1033]), addr)
        } else {
            return false;
        };
        let Some(&[idx, sampler, varying]) =
            id.and_then(|h| self.call(h, "dx.op.createHandleFromHeap", 218))
        else {
            return false;
        };
        self.0.int_k(sampler) == Some((1, 0))
            && self.0.int_k(varying) == Some((1, 0))
            && known(idx)
            && known(address)
    }

    // Use only atoms needed for the count slice. A wave operation is
    // group-uniform only when its *input* already has that property. A
    // phi needs uniform control over its incoming paths as well.
    fn mesh_uniform(&self, tree: &Tree, at: usize, word: V) -> bool {
        let mut uniform = vec![false; self.0.insts.len()];
        for &b in &tree.order {
            let block = &self.0.blocks[b];
            for &id in block.phis.iter().chain(&block.body) {
                let known = |v| match v {
                    V::Inst(i) => uniform[i as usize],
                    _ => self.0.int_k(v).is_some(),
                };
                let instruction = &self.0.insts[id as usize];
                let ok = match &instruction.op {
                    Op::Extract(read, lane) => self.mesh_read(*read, *lane, known),
                    Op::Cast(Cast::Bitcast, x) => known(*x),
                    Op::Phi(incoming) => {
                        !incoming.is_empty() && incoming.iter().all(|&(v, _)| known(v))
                    }
                    Op::Select(c, t, f) => known(*c) && known(*t) && known(*f),
                    Op::Cmp(32..=41, x, y) => known(*x) && known(*y),
                    Op::Bin(Bin::Shl | Bin::LShr, a, b) => {
                        known(*a) && self.k(*b).is_some_and(|k| k < 32)
                    }
                    Op::Bin(Bin::Add | Bin::Sub | Bin::Mul | Bin::And | Bin::Or, a, b) => {
                        matches!(self.0.types[instruction.ty.0 as usize], TypeDef::Int(32))
                            && known(*a)
                            && known(*b)
                    }
                    Op::Call(..) => {
                        let v = V::Inst(id);
                        matches!(self.call(v, "dx.op.groupId.i32", 94), Some(&[axis]) if self.k(axis) == Some(0))
                            || matches!(self.call(v, "dx.op.binary.i32", 40), Some(&[x,y]) if known(x) && known(y))
                            || matches!(self.call(v, "dx.op.waveReadLaneFirst.i32", 118), Some(&[x]) if known(x))
                    }
                    _ => false,
                };
                uniform[id as usize] = ok;
            }
            if b == at {
                return matches!(word, V::Inst(i) if uniform[i as usize]);
            }
            if let Some(Term::CondBr(test, ..)) = block.term
                && !matches!(test, V::Inst(i) if uniform[i as usize])
            {
                return false;
            }
        }
        false
    }

    fn mesh_broadcast_count(&self, value: V, invalid: V) -> Option<V> {
        let &[select] = self.call(value, "dx.op.waveReadLaneFirst.i32", 118)? else {
            return None;
        };
        let &Op::Select(test, one, count) = self.op(select)? else {
            return None;
        };
        (self.k(one)? == 1 && test == invalid).then_some(count)
    }

    // Each count will be proved to be a seven-bit field plus one. Therefore
    // a disjunction of "count == 0" and "128 < count" is always false.
    fn mesh_bad_count(&self, value: V, counts: [V; 2], depth: u8) -> bool {
        if depth == 0 {
            return false;
        }
        match self.op(value) {
            Some(&Op::Bin(Bin::Or, a, b)) => {
                self.mesh_bad_count(a, counts, depth - 1)
                    && self.mesh_bad_count(b, counts, depth - 1)
            }
            Some(&Op::Cmp(pred::EQ, x, z)) => counts.contains(&x) && self.k(z) == Some(0),
            Some(&Op::Cmp(pred::IULT, cap, x)) => counts.contains(&x) && self.k(cap) == Some(128),
            _ => false,
        }
    }

    fn mesh_header(&self, packed: V, invalid: V) -> Option<(V, V, V)> {
        let &Op::Bin(Bin::Or, shifted, vertices) = self.op(packed)? else {
            return None;
        };
        let primitives = self.bin(shifted, Bin::Shl, 12)?;
        let v = self.mesh_broadcast_count(vertices, invalid)?;
        let p = self.mesh_broadcast_count(primitives, invalid)?;
        let &Op::Cmp(pred::EQ, masked, one) = self.op(invalid)? else {
            return None;
        };
        let &Op::Bin(Bin::And, mask, lane) = self.op(masked)? else {
            return None;
        };
        let &[flag] = self.call(lane, "dx.op.waveReadLaneFirst.i32", 118)? else {
            return None;
        };
        let &Op::Select(bad, t, f) = self.op(flag)? else {
            return None;
        };
        if self.k(one)? != 1
            || self.k(mask)? != 1
            || self.k(t)? != 1
            || self.k(f)? != 0
            || !self.mesh_bad_count(bad, [v, p], 4)
        {
            return None;
        }
        let low = self.bin(v, Bin::Add, 1)?;
        let high = self.bin(p, Bin::Add, 1)?;
        let word = self.bin(low, Bin::And, 127)?;
        let &[width, offset, source] = self.call(high, "dx.op.tertiary.i32", 52)? else {
            return None;
        };
        (source == word && self.k(width)? == 7 && self.k(offset)? == 7).then_some((word, low, high))
    }

    fn mesh_limit(&self, capped: V) -> Option<V> {
        let &Op::Select(c, amount, cap) = self.op(capped)? else {
            return None;
        };
        if self.k(cap)? == 128
            && matches!(self.op(c), Some(&Op::Cmp(pred::IULT, a, b)) if (a,b) == (amount,cap))
        {
            self.bin(amount, Bin::And, 4095)
        } else {
            None
        }
    }

    fn exchange(&self) -> Option<Exchange> {
        if suffix::active() {
            return self.exchange_scope(true, true);
        }
        self.checked_exchange(grouped::active())
    }

    fn checked_exchange(&self, grouped_mode: bool) -> Option<Exchange> {
        self.exchange_scope(grouped_mode, false)
    }

    fn exchange_scope(&self, grouped_mode: bool, suffix_only: bool) -> Option<Exchange> {
        let m = self.0;
        let code = grouped_mode && m.globals.len() == 2;
        if code {
            grouped::constant_table(self)?;
        }
        let [lds] = &m.globals[usize::from(code)..] else {
            return None;
        };
        let TypeDef::Array(2, word_type) = m.types[lds.ty.0 as usize] else {
            return None;
        };
        if lds.space != 3
            || lds.init.is_some()
            || !matches!(m.types[word_type.0 as usize], TypeDef::Int(32))
            || m.mds
                .iter()
                .any(|md| matches!(md, MdDef::Value(_, V::Global(_))))
        {
            return None;
        }
        let tree = m.dominator_tree();
        let mut rank = vec![usize::MAX; m.blocks.len()];
        let (mut exit, mut barrier, mut set) = (None, None, None);
        let (mut request, mut clear, mut mark) = (None, None, None);
        let (mut word, mut flag) = (None, None);
        let mut exports = Vec::new();
        for (index, &b) in tree.order.iter().enumerate() {
            let block = &m.blocks[b];
            rank[b] = index;
            if successors(block.term)
                .iter()
                .any(|&next| rank[next] != usize::MAX)
                && !grouped_mode
            {
                return None;
            }
            if matches!(block.term?, Term::Ret)
                && !(code && grouped::unreachable_guard_exit(self, &tree, b))
                && exit.replace(b).is_some()
                && !suffix_only
            {
                return None;
            }
            for &i in block.phis.iter().chain(&block.body) {
                // No global pointer or element address escapes the two
                // recognized loads and three stores, even via a phi.
                let op = &m.insts[i as usize].op;
                let mut escapes = false;
                for_each_operand(op, |v| {
                    if matches!(v, V::Global(_)) {
                        escapes |= !matches!(op, Op::Gep(_, V::Global(0), _))
                            && !(code && matches!(op, Op::Gep(_, V::Global(1), _)));
                    } else if let V::Inst(j) = v
                        && matches!(m.types[m.insts[j as usize].ty.0 as usize], TypeDef::Ptr(..))
                    {
                        escapes |= !matches!(op, Op::Load(ptr) | Op::Store(ptr, _) if *ptr == v);
                    }
                });
                if escapes {
                    return None;
                }
            }
            for (pos, &id) in block.body.iter().enumerate() {
                let site = Site { block: b, pos, id };
                match &m.insts[id as usize].op {
                    Op::Store(ptr, value) => match (self.mesh_lds_index(*ptr)?, self.k(*value)) {
                        (0, _) => once(&mut request, site)?,
                        (1, Some(0)) => once(&mut clear, site)?,
                        (1, Some(1)) => once(&mut mark, site)?,
                        _ => return None,
                    },
                    Op::Load(ptr) if code && grouped::constant_address(self, *ptr) => {}
                    Op::Load(ptr) => match self.mesh_lds_index(*ptr)? {
                        0 => once(&mut word, site)?,
                        1 => once(&mut flag, site)?,
                        _ => return None,
                    },
                    Op::AtomicRmw(..) | Op::CmpXchg(..) => return None,
                    Op::Call(f, args) => match m.funcs[*f as usize].name.as_str() {
                        "dx.op.setMeshOutputCounts" => once(&mut set, site)?,
                        "dx.op.barrier" => once(&mut barrier, site)?,
                        "dx.op.emitIndices"
                        | "dx.op.storeVertexOutput.f32"
                        | "dx.op.storeVertexOutput.i32" => exports.push(site),
                        // No other effects, payloads, shared-memory users,
                        // implicit derivatives or exchanges are admissible.
                        // DXIL derivatives are also encoded as unary.f32.
                        "dx.op.unary.f32"
                            if matches!(
                                self.k(*args.first()?)?,
                                6 | 7 | 12 | 13 | 24 | 25 | 26 | 29
                            ) => {}
                        "dx.op.binary.i32"
                        | "dx.op.binary.f32"
                        | "dx.op.tertiary.i32"
                        | "dx.op.tertiary.f32"
                        | "dx.op.unary.i32"
                        | "dx.op.unaryBits.i32"
                        | "dx.op.legacyF16ToF32"
                        | "dx.op.createHandleFromBinding"
                        | "dx.op.createHandleFromHeap"
                        | "dx.op.annotateHandle"
                        | "dx.op.flattenedThreadIdInGroup.i32"
                        | "dx.op.groupId.i32"
                        | "dx.op.waveReadLaneFirst.i32"
                        | "dx.op.waveReadLaneFirst.f32"
                        | "dx.op.cbufferLoadLegacy.i32"
                        | "dx.op.rawBufferLoad.f32"
                        | "dx.op.bufferLoad.f32"
                        | "dx.op.getDimensions"
                        | "dx.op.textureLoad.f32"
                        | "dx.op.sampleLevel.f32" => {}
                        name if grouped_mode && grouped::read(name, self.k(*args.first()?)?) => {}
                        _ => return None,
                    },
                    _ => {}
                }
            }
        }
        let (exit, set, barrier) = (exit?, set?, barrier?);
        let (request, clear, mark) = (request?, clear?, mark?);
        let (word, flag) = (word?, flag?);
        let commit = barrier.block;
        let dominates = |a, b| dominates(&tree, a, b);
        let &[scope] = self.call(V::Inst(barrier.id), "dx.op.barrier", 80)? else {
            return None;
        };
        let &[v, p] = self.call(V::Inst(set.id), "dx.op.setMeshOutputCounts", 168)? else {
            return None;
        };
        if self.k(scope)? != 9
            || !request.before(clear)
            || !barrier.before(word)
            || !word.before(set)
            || !set.before(flag)
            || !suffix_only && !dominates(commit, exit)
            || self.mesh_limit(v)? != V::Inst(word.id)
            || self.bin(self.mesh_limit(p)?, Bin::LShr, 12)? != V::Inst(word.id)
            || exports.is_empty()
            || exports.iter().any(|&e| {
                if commit == e.block {
                    !set.before(e)
                } else {
                    !dominates(commit, e.block)
                }
            })
        {
            return None;
        }
        // Allow empty edge blocks. The requesting lane must take the only
        // route through the count store. The flag-setting arm is entered
        // only when the verified packed counts are invalid.
        let mut header = request.block;
        let (lane, yes, no) = loop {
            if tree.idom[header] == header {
                return None;
            }
            header = tree.idom[header];
            if let Term::CondBr(selector, yes, no) = m.blocks[header].term? {
                break (selector, yes, no);
            }
        };
        if grouped_mode && !grouped::forward_tail(m, &tree, header) {
            return None;
        }
        if suffix_only && !suffix::closed_tail(m, &tree, header, commit) {
            return None;
        }
        let mut check = request.block;
        while let Some(Term::Br(next)) = m.blocks[check].term {
            check = next;
        }
        let Term::CondBr(invalid, bad, good) = m.blocks[check].term? else {
            return None;
        };
        if !dominates(header, commit)
            || !dominates(request.block, mark.block)
            || !linear(m, yes, request.block, None)
            || !linear(m, no, commit, Some(request.block))
            || !linear(m, bad, mark.block, None)
            || !linear(m, mark.block, commit, None)
            || !linear(m, good, commit, Some(mark.block))
            || !(0..128).all(|t| self.mesh_lane(lane, t, 22) == Some(u32::from(t == 0)))
        {
            return None;
        }
        let Op::Store(_, packed) = m.insts[request.id as usize].op else {
            return None;
        };
        Some(Exchange {
            tree,
            header,
            packed,
            invalid,
            word,
            flag,
            set,
            writes_and_barrier: [request, clear, mark, barrier],
        })
    }

    fn allocation(&self) -> Option<Plan> {
        let m = self.0;
        let Exchange {
            tree,
            header,
            packed,
            invalid,
            word,
            flag,
            set,
            writes_and_barrier,
        } = self.exchange()?;
        let (source, low, high) = self.mesh_header(packed, invalid)?;
        let (V::Inst(x), V::Inst(y)) = (low, high) else {
            return None;
        };
        let at = *tree
            .order
            .iter()
            .find(|&&b| m.blocks[b].body.contains(&x) && m.blocks[b].body.contains(&y))?;
        // All reachable paths are acyclic. One return, both allocation
        // sites dominating it, and all exports dominated by the original
        // call imply exactly one request before any output on every path.
        if at == header || !dominates(&tree, at, header) || !self.mesh_uniform(&tree, at, source) {
            return None;
        }
        Some(Plan {
            at,
            low,
            high,
            invalid,
            word,
            flag,
            set,
            discard: writes_and_barrier,
        })
    }
}

impl Plan {
    fn apply(self, m: &mut Module) {
        let (zero, one, twelve, valid) = (m.i32(0), m.i32(1), m.i32(12), m.bool(false));
        let vertices = m.bin(self.at, Bin::Add, self.low, one);
        let primitives = m.bin(self.at, Bin::Add, self.high, one);
        for site in self.discard.into_iter().chain([self.set]) {
            m.blocks[site.block].body.retain(|&i| i != site.id);
        }
        let Op::Call(_, ref mut args) = m.insts[self.set.id as usize].op else {
            unreachable!()
        };
        args[1] = vertices;
        args[2] = primitives;
        m.blocks[self.at].body.push(self.set.id);
        // Even an extra use of the packed request sees the original bits.
        // Keep every other operation in its original block. Ordinary
        // cleanup removes the unreachable degenerate index export.
        let shifted = m.bin(self.at, Bin::Shl, primitives, twelve);
        let packed = m.bin(self.at, Bin::Or, shifted, vertices);
        let replace = |v| {
            if v == V::Inst(self.word.id) {
                packed
            } else if v == V::Inst(self.flag.id) {
                zero
            } else if v == self.invalid {
                valid
            } else {
                v
            }
        };
        for block in &mut m.blocks {
            for &i in block.phis.iter().chain(&block.body) {
                map_operands(&mut m.insts[i as usize].op, replace);
            }
            if let Some(Term::CondBr(ref mut condition, ..)) = block.term {
                *condition = replace(*condition);
            }
        }
    }
}

impl Shader {
    fn mesh_allocation_shape(&self) -> bool {
        matches!(
            self.mesh,
            Some(Mesh {
                max_vertices: 128,
                max_primitives: 128,
                topology: 2
            })
        ) && self.threads == Some([128, 1, 1])
            && self.lds_dwords == 2
            && self.root_uavs.is_empty()
            && !self.coherent_views
            && !self.ordered_views
    }

    pub(in crate::emit) fn stage_mesh_allocation(&mut self, passes: u32, early: u32) -> u32 {
        if early != 0 || !self.mesh_allocation_shape() || passes & REQUIRED != REQUIRED {
            return early;
        }
        let Some(mode) = selected(by_hash::current_hash()) else {
            return early;
        };
        outdoor::compact(by_hash::current_hash(), &mut self.m);
        if mode == Mode::Grouped {
            return grouped::run(&mut self.m, passes);
        }
        if mode == Mode::Indices || mode == Mode::Suffix {
            self.m.optimise(passes);
            if let Some(plan) = Check(&self.m).index_join() {
                plan.apply(&mut self.m);
            }
            return passes;
        }
        // Preserve ordinary cleanup exactly on a miss, keeping declaration
        // indices intact until the last run through DEAD.
        self.m.optimise(passes & !DEAD);
        if let Some(plan) = Check(&self.m).allocation() {
            if mode != Mode::Counts
                && let Some(stores) = plan.vertex_exports(&self.m)
            {
                stores.apply(&mut self.m);
            }
            plan.apply(&mut self.m);
            self.m.optimise(passes);
            // The sole global was the two-word exchange. No user remains
            // after DEAD and the validator refuses an unused declaration.
            self.m.globals.clear();
            self.lds_dwords = 0;
            passes
        } else {
            passes & !DEAD
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::bitcode::Attr;

    fn first(s: &mut Shader, block: usize, x: V) -> V {
        s.op(
            block,
            "waveReadLaneFirst.i32",
            Attr::ReadOnly,
            s.t.i32,
            118,
            &[x],
        )
    }

    fn limit(m: &mut Module, b: usize, x: V, cap: u32) -> V {
        let (mask, bound) = (m.i32(4095), m.i32(cap));
        let x = m.bin(b, Bin::And, x, mask);
        let below = m.cmp(b, pred::IULT, x, bound);
        m.select(b, below, x, bound)
    }

    pub(super) fn fixture(change: &str) -> (Shader, V) {
        let mut s = Shader::new(false);
        s.threads = Some([128, 1, 1]);
        s.mesh = Some(Mesh {
            max_vertices: 128,
            max_primitives: 128,
            topology: 2,
        });
        s.lds_dwords = 2;
        let lds = s.lds();
        let b = s.entry;
        let (zero, one, seven, twelve) = (s.m.i32(0), s.m.i32(1), s.m.i32(7), s.m.i32(12));
        let (mask, cap) = (
            s.m.i32(if change == "field" { 255 } else { 127 }),
            s.m.i32(128),
        );
        let flat = s.op(
            b,
            "flattenedThreadIdInGroup.i32",
            Attr::ReadNone,
            s.t.i32,
            96,
            &[],
        );
        let group = s.op(b, "groupId.i32", Attr::ReadNone, s.t.i32, 94, &[zero]);
        let header = s.m.new_block();
        let request = s.m.new_block();
        let mark = s.m.new_block();
        let commit = s.m.new_block();
        let dummy = s.m.new_block();
        let real = s.m.new_block();
        let exit = s.m.new_block();
        let input = if change == "different waves" {
            flat
        } else {
            group
        };
        let word = first(&mut s, b, input);
        let low = s.m.bin(b, Bin::And, word, mask);
        let high = s.op(
            b,
            "tertiary.i32",
            Attr::ReadNone,
            s.t.i32,
            52,
            &[seven, seven, word],
        );
        let v = s.m.bin(b, Bin::Add, low, one);
        if change == "derivative" {
            let x = s.m.f32(0);
            s.op(b, "unary.f32", Attr::ReadNone, s.t.f32, 6, &[x]);
            s.op(b, "unary.f32", Attr::ReadNone, s.t.f32, 83, &[x]);
        }
        if change == "first export" {
            s.op(
                b,
                "emitIndices",
                Attr::NoUnwind,
                s.t.void,
                169,
                &[flat, zero, zero, zero],
            );
        }
        if change == "early exit" {
            let first = s.m.cmp(b, pred::EQ, group, zero);
            s.m.terminate(b, Term::CondBr(first, exit, header));
        } else {
            s.m.terminate(b, Term::Br(header));
        }
        let p = s.m.bin(header, Bin::Add, high, one);
        let bad = s.m.cmp(
            header,
            pred::IULT,
            if change == "invalid" { one } else { cap },
            p,
        );
        let bit = s.m.select(header, bad, one, zero);
        let bit = first(&mut s, header, bit);
        let bit = s.m.bin(header, Bin::And, one, bit);
        let invalid = s.m.cmp(header, pred::EQ, bit, one);
        let sv = s.m.select(header, invalid, one, v);
        let sp = s.m.select(header, invalid, one, p);
        let sv = first(&mut s, header, sv);
        let sp = first(&mut s, header, sp);
        let selector = if change == "writer" { group } else { flat };
        let is_writer = s.m.cmp(header, pred::EQ, zero, selector);
        s.m.terminate(header, Term::CondBr(is_writer, request, commit));
        let shift = s.m.bin(request, Bin::Shl, sp, twelve);
        let both = s.m.bin(request, Bin::Or, shift, sv);
        let counts = s.m.element(request, lds, zero);
        let flag = s.m.element(request, lds, one);
        s.m.store(request, counts, both);
        s.m.store(request, flag, zero);
        if change == "other LDS" {
            s.m.store(request, counts, zero);
        }
        s.m.terminate(
            request,
            if change == "inverse" {
                Term::CondBr(invalid, commit, mark)
            } else {
                Term::CondBr(invalid, mark, commit)
            },
        );
        s.m.store(mark, flag, one);
        s.m.terminate(mark, Term::Br(commit));
        let scope = s.m.i32(if change == "UAV" { 15 } else { 9 });
        s.op(commit, "barrier", Attr::NoDuplicate, s.t.void, 80, &[scope]);
        let counts = s.m.element(commit, lds, zero);
        let loaded = s.m.load(commit, counts);
        let shifted = s.m.bin(commit, Bin::LShr, loaded, twelve);
        let vertices = limit(
            &mut s.m,
            commit,
            loaded,
            if change == "cap" { 127 } else { 128 },
        );
        let primitives = limit(&mut s.m, commit, shifted, 128);
        s.op(
            commit,
            "setMeshOutputCounts",
            Attr::NoUnwind,
            s.t.void,
            168,
            &[vertices, primitives],
        );
        let flag = s.m.element(commit, lds, one);
        let flag = s.m.load(commit, flag);
        let exported = s.m.cmp(commit, pred::NE, flag, zero);
        s.m.terminate(commit, Term::CondBr(exported, dummy, real));
        s.op(
            dummy,
            "emitIndices",
            Attr::NoUnwind,
            s.t.void,
            169,
            &[flat, zero, zero, zero],
        );
        s.m.terminate(dummy, Term::Br(real));
        s.op(
            real,
            "emitIndices",
            Attr::NoUnwind,
            s.t.void,
            169,
            &[flat, zero, one, seven],
        );
        s.m.terminate(real, Term::Br(if change == "loop" { header } else { exit }));
        s.m.terminate(exit, Term::Ret);
        (s, word)
    }

    #[test]
    fn overlapping_mesh_guards_use_the_ordinary_translation_and_key() {
        assert!(compatible(200959));
        assert!(compatible(196863));
        assert!(!compatible(196863 | tuning::MESH_GUARDS));
        assert!(!compatible(200959 | 8192));
        assert!(!compatible(REQUIRED & !DEAD));
    }

    #[test]
    fn extended_coverage_keeps_exact_mode_two_on_the_original_programs() {
        for id in PROGRAMS {
            assert_eq!(variant(id, Mode::Counts), Some(Mode::Counts));
            assert_eq!(variant(id, Mode::Exports), Some(Mode::Exports));
            assert_eq!(variant(id, Mode::Extended), Some(Mode::Exports));
            assert_eq!(variant(id, Mode::Indices), Some(Mode::Exports));
        }
        for id in EXTENDED {
            assert_eq!(variant(id, Mode::Counts), None);
            assert_eq!(variant(id, Mode::Exports), None);
            assert_eq!(variant(id, Mode::Extended), Some(Mode::Extended));
            assert_eq!(variant(id, Mode::Indices), Some(Mode::Extended));
        }
        for id in indices::PROGRAMS {
            assert_eq!(variant(id, Mode::Counts), None);
            assert_eq!(variant(id, Mode::Exports), None);
            assert_eq!(variant(id, Mode::Extended), None);
            assert_eq!(variant(id, Mode::Indices), Some(Mode::Indices));
        }
        for mode in [Mode::Counts, Mode::Exports, Mode::Extended] {
            assert_eq!(variant(0, mode), None);
            assert_eq!(variant(0x3a08_7a87_f2a2_ad3c, mode), None);
            assert_eq!(variant(0xdf4b_2c77_98c1_4c90, mode), None);
        }
    }

    #[test]
    fn group_header_requires_a_complete_row_of_the_declared_user_buffer() {
        for (bytes, row, valid) in [
            (48, 2, true),
            (48, 3, false),
            (64, 3, true),
            (64, 4, false),
            (32, 1, false),
            (52, 2, false),
        ] {
            let mut s = Shader::new(false);
            let e = s.entry;
            let handle = s.user_data_handle();
            let &[cb, _] = Check(&s.m)
                .call(handle, "dx.op.annotateHandle", 216)
                .unwrap()
            else {
                panic!()
            };
            let h = s.annotate(e, cb, 13, bytes);
            let r = s.m.i32(row);
            let user = s.op(
                e,
                "cbufferLoadLegacy.i32",
                Attr::ReadOnly,
                s.t.cbuf_ret,
                59,
                &[h, r],
            );
            assert_eq!(
                Check(&s.m).mesh_read(user, 3, |_| false),
                valid,
                "{bytes} {row}"
            );
        }
    }

    #[test]
    fn preserves_each_header_and_allocates_once_before_all_exports() {
        let (mut s, word) = fixture("");
        assert!(s.mesh_allocation_shape());
        let m = &mut s.m;
        let plan = Check(m).allocation().unwrap();
        let set = plan.set;
        assert_ne!(set.block, plan.at);
        assert_eq!(plan.at, s.entry);
        plan.apply(m);
        let &[v, p] = Check(m)
            .call(V::Inst(set.id), "dx.op.setMeshOutputCounts", 168)
            .unwrap()
        else {
            panic!()
        };
        // Exercise the actual new count expressions using the evaluator's
        // input word for every pair, with high metadata bits also present.
        let V::Inst(source) = word else { panic!() };
        let original = m.insts[source as usize].op.clone();
        let thread = m.blocks[s.entry].body[0];
        m.insts[source as usize].op = m.insts[thread as usize].op.clone();
        for bits in 0..(1 << 14) {
            let header = bits | 0xa5a5_c000;
            let packed = 1 + (bits & 127) + (((bits >> 7) + 1) << 12);
            assert_eq!(
                Check(m).mesh_lane(v, header, 6),
                Some((packed & 4095).min(128))
            );
            assert_eq!(
                Check(m).mesh_lane(p, header, 6),
                Some(((packed >> 12) & 4095).min(128))
            );
        }
        m.insts[source as usize].op = original;
        m.optimise(REQUIRED);
        let names = m
            .blocks
            .iter()
            .flat_map(|b| &b.body)
            .filter_map(|&i| match m.insts[i as usize].op {
                Op::Call(f, _) => Some(m.funcs[f as usize].name.as_str()),
                Op::Load(_) | Op::Store(..) => panic!("LDS access survived"),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(!names.contains(&"dx.op.barrier"));
        assert_eq!(
            names
                .iter()
                .filter(|&&n| n == "dx.op.setMeshOutputCounts")
                .count(),
            1
        );
        assert_eq!(
            names.iter().filter(|&&n| n == "dx.op.emitIndices").count(),
            1
        );
        assert!(m.blocks[s.entry].body.contains(&set.id));
    }

    #[test]
    fn uniform_data_requires_uniform_address_control_and_a_live_component() {
        for change in ["", "thread", "wave", "branch", "mask", "root", "metadata"] {
            let (mut s, _) = fixture("");
            let b = s.entry;
            let (flat, group) = (
                V::Inst(s.m.blocks[b].body[0]),
                V::Inst(s.m.blocks[b].body[1]),
            );
            let source = match change {
                "thread" => flat,
                "wave" => first(&mut s, b, flat),
                _ => group,
            };
            let slot = if change == "root" { 1 } else { SLOT_TABLES };
            let h = s.root_srv_handle(slot);
            let (two, four) = (s.m.i32(2), s.m.i32(4));
            let address = s.m.bin(b, Bin::Shl, source, two);
            let args = [h, address, s.m.undef(s.t.i32), s.m.i8(1), four];
            let x = s.op(
                b,
                "rawBufferLoad.f32",
                Attr::ReadOnly,
                s.t.res_ret,
                139,
                &args,
            );
            let x = s.m.extract(b, x, u32::from(change == "mask"));
            let word = s.m.cast(b, Cast::Bitcast, x, s.t.i32);
            let left = s.m.new_block();
            let right = s.m.new_block();
            let at = s.m.new_block();
            let guard = if change == "branch" { flat } else { group };
            let test = s.m.cmp(b, pred::EQ, guard, two);
            let old = s.m.blocks[b]
                .term
                .replace(Term::CondBr(test, left, right))
                .unwrap();
            s.m.terminate(left, Term::Br(at));
            s.m.terminate(right, Term::Br(at));
            s.m.terminate(at, old);
            let tree = s.m.dominator_tree();
            assert_eq!(
                Check(&s.m).mesh_uniform(&tree, at, word),
                matches!(change, "" | "metadata"),
                "{change}"
            );
            if change == "metadata" {
                s.m.md_value(V::Global(0));
                assert!(Check(&s.m).allocation().is_none());
            }
        }
    }

    #[test]
    fn refuses_nonuniform_counts_unproven_effects_and_other_paths() {
        for change in [
            "different waves",
            "writer",
            "field",
            "cap",
            "invalid",
            "inverse",
            "early exit",
            "loop",
            "other LDS",
            "first export",
            "derivative",
            "UAV",
        ] {
            let (s, _) = fixture(change);
            assert!(Check(&s.m).allocation().is_none(), "{change}");
        }
        let (mut s, _) = fixture("");
        s.threads = Some([64, 1, 1]);
        assert!(!s.mesh_allocation_shape());
        s.threads = Some([128, 1, 1]);
        s.mesh.as_mut().unwrap().max_vertices = 64;
        assert!(!s.mesh_allocation_shape());
    }
}
