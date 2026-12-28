//! Private companion layout for immutable table entries and raw-view biases.
//!
//! The caller points the existing t253 root SRV at retained list scratch.
//! Stage the exact t252 words after descriptor preparation. A bias is the
//! inline byte offset or a stable staged slot's mirrored adjustment. Never
//! snapshot mutable title descriptors or their payload data. Account for
//! every use of the old t253 root before changing any instruction.

use super::{
    Bin, Cast, Const, DEAD, Module, Op, ROOT_CBV_SPACE, SLOT_SHIFTS, SLOT_TABLES, V,
    for_each_operand, pred, rows::Check,
};
use crate::{
    emit::{
        UserData, by_hash,
        shader::{CONSTANTS_REACH, RAW_BYTE_LIMIT, USER_DATA_SPACE},
    },
    native::RootType,
};
use std::{cell::RefCell, collections::BTreeMap};

/// One entry in the private raw SRV. The first dword is the unmodified
/// list word. The optional second dword is the resolved byte adjustment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedWord {
    /// Title root parameter of the source table.
    pub slot: u8,
    /// Dword within that table, a multiple of eight.
    pub dword: u32,
    /// Supply the bias in the word immediately after the list word.
    pub needs_bias: bool,
    /// First output dword. Entries are contiguous in returned order.
    pub index: u32,
}

/// A private, host-decoded constant origin. Both descriptor bounds are
/// taken from this exact shader, independent of subsequent device setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ResolvedOrigin {
    /// Dword of the original list entry in the resolved packet.
    pub index: u32,
    /// Descriptor selected when the inline flag is set.
    pub inline_slot: u32,
    /// Inclusive descriptor clamp of the original handle.
    pub limit: u32,
}

impl ResolvedOrigin {
    /// Preserve the original wrapping shift. Reject an inline origin too
    /// large to prove that fixed byte addresses fit below the shader cap.
    pub fn resolve(self, value: u32) -> Option<[u32; 2]> {
        let (slot, offset) = if value >> 31 != 0 {
            (self.inline_slot, value << 4)
        } else {
            (value, 0)
        };
        (u64::from(offset) <= CONSTANTS_REACH).then_some([slot.min(self.limit), offset])
    }
}

/// Raw buffer roots reserved for literal reads of verified constant views.
/// These registers never appear in a cached general translation.
pub const CONSTANT_SRV: u8 = 225;
/// Maximum number of distinct constant views in one companion.
pub const CONSTANT_VIEWS: usize = 5;

/// Entry offset plus the highest byte read, including the last component.
/// A root SRV has no bounds. The host must prove that the complete range
/// is live before substituting the companion on each individual command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConstantView {
    /// Original descriptor lookup and signed inline selection.
    pub origin: ResolvedOrigin,
    /// Exclusive byte end relative to the resolved origin.
    pub end: u32,
}

#[derive(Default)]
pub(super) struct Payload {
    pub(super) views: Vec<ConstantView>,
    // Operation, root ordinal, byte address relative to that root.
    pub(super) sites: Vec<(u32, usize, u32)>,
}

struct Request {
    hash: u64,
    pixel: bool,
    user: Vec<UserData>,
    origins: bool,
    cbv: bool,
    payload: Option<Payload>,
    packet: Option<BTreeMap<u32, u32>>,
    result: Option<(Vec<ResolvedWord>, Vec<ResolvedOrigin>)>,
}

thread_local! {
    static REQUEST: RefCell<Option<Request>> = const { RefCell::new(None) };
}

/// Run one uncached translation on this thread. The caller pins the full
/// shader identity, checks the control bindings including its user-data
/// map and keeps the ordinary pipeline for any unresolved command.
pub fn with_resolved<R>(
    hash: u64,
    user: &[UserData],
    translate: impl FnOnce() -> R,
) -> Option<(R, Vec<ResolvedWord>)> {
    resolved(hash, user, false, false, translate).map(|(result, words, _)| (result, words))
}

/// Like [with_resolved], appending the exact descriptor and byte origin
/// for each proven constant lookup. The caller must reject the whole
/// command when any [ResolvedOrigin::resolve] fails.
pub fn with_resolved_origins<R>(
    hash: u64,
    user: &[UserData],
    translate: impl FnOnce() -> R,
) -> Option<(R, Vec<ResolvedWord>, Vec<ResolvedOrigin>)> {
    resolved(hash, user, true, false, translate)
}

/// Private root CBV for the staged immutable entries. This register is
/// appended only after the ordinary translation and original root agree.
pub const RESOLVED_CBV: u8 = 13;

/// As [with_resolved], using a read-only 256-byte-aligned CBV. The
/// caller may additionally request [with_resolved_origins] packing.
/// Both the returned DXIL and its host layout include the extra register.
pub fn with_resolved_cbv(
    hash: u64,
    user: &[UserData],
    origins: bool,
    translate: impl FnOnce() -> Option<crate::emit::HostShader>,
) -> Option<(
    crate::emit::HostShader,
    Vec<ResolvedWord>,
    Vec<ResolvedOrigin>,
)> {
    let (shader, words, offsets) = resolved(hash, user, origins, true, translate)?;
    let mut shader = shader?;
    if shader.root_cbvs.contains(&RESOLVED_CBV) {
        return None;
    }
    shader.root_cbvs.push(RESOLVED_CBV);
    Some((shader, words, offsets))
}

fn resolved<R>(
    hash: u64,
    user: &[UserData],
    origins: bool,
    cbv: bool,
    translate: impl FnOnce() -> R,
) -> Option<(R, Vec<ResolvedWord>, Vec<ResolvedOrigin>)> {
    request(hash, user, origins, cbv, false, translate)
        .map(|(shader, words, offsets, _)| (shader, words, offsets))
}

/// As [with_resolved_cbv], with independent, range-checked raw roots for
/// literal payload reads. Dynamic offsets stay on the bounded descriptor.
/// Keep the original host views, submission lifetimes and ordering.
pub fn with_constant_views(
    hash: u64,
    user: &[UserData],
    translate: impl FnOnce() -> Option<crate::emit::HostShader>,
) -> Option<(
    crate::emit::HostShader,
    Vec<ResolvedWord>,
    Vec<ConstantView>,
)> {
    let (shader, words, offsets, views) = request(hash, user, false, true, true, translate)?;
    let mut shader = shader?;
    if !offsets.is_empty() || shader.root_cbvs.contains(&RESOLVED_CBV) {
        return None;
    }
    shader.root_cbvs.push(RESOLVED_CBV);
    for ordinal in 0..views.len() {
        let register = CONSTANT_SRV + ordinal as u8;
        if shader.root_srvs.contains(&register) {
            return None;
        }
        shader.root_srvs.push(register);
    }
    Some((shader, words, views))
}

fn request<R>(
    hash: u64,
    user: &[UserData],
    origins: bool,
    cbv: bool,
    payload: bool,
    translate: impl FnOnce() -> R,
) -> Option<(R, Vec<ResolvedWord>, Vec<ResolvedOrigin>, Vec<ConstantView>)> {
    let pixel = match hash {
        0x48e7_4d16_cbfa_45e3
        | 0x21e7_1a82_55a2_3fba
        | 0xe3bc_c531_6b65_b7b0
        | 0xa944_b2f7_3276_0372
        | 0x1702_071f_810b_ed34
        | 0x1cd9_bc63_4417_a981 => true,
        0x87df_9971_1607_dd60
        | 0x915e_d81e_a580_a276
        | 0x5cf0_0dc3_9042_edaf
        | 0x39f0_e9ae_b156_a61c
        | 0x2dc3_64df_5d32_78b8
        | 0x8cb2_7ccf_2d50_c606
        | 0xf22a_76fc_b967_ee59
        | 0x6608_1415_3af4_3185 => false,
        _ => return None,
    };
    if REQUEST.with_borrow(Option::is_some) {
        return None;
    }
    struct Scope;
    impl Drop for Scope {
        fn drop(&mut self) {
            REQUEST.replace(None);
        }
    }
    let _scope = Scope;
    REQUEST.replace(Some(Request {
        hash,
        pixel,
        user: user.to_vec(),
        origins,
        cbv,
        payload: payload.then(Payload::default),
        packet: None,
        result: None,
    }));
    let shader = translate();
    let request = REQUEST.take()?;
    // A CBV request is complete only after the shader consumed its map.
    if request.packet.is_some() {
        return None;
    }
    let (words, origins) = request.result?;
    let views = if let Some(payload) = request.payload {
        if !payload.sites.is_empty() || payload.views.is_empty() {
            return None;
        }
        payload.views
    } else {
        Vec::new()
    };
    Some((shader, words, origins, views))
}

#[path = "checker_rows.rs"]
mod checker_rows;
pub use checker_rows::{CHECKER_REACH, with_checker_rows};

type Key = (u8, u32);

struct Plan {
    words: Vec<ResolvedWord>,
    // The unique creation and annotation of the t253 root SRV.
    handle: [u32; 2],
    // (t252 load, layout entry, also used for a bias)
    tables: Vec<(u32, usize, bool)>,
    // (retired t253 load, its only extract, paired t252 load)
    shifts: Vec<(u32, u32, u32)>,
}

fn inst(v: V) -> Option<u32> {
    match v {
        V::Inst(i) => Some(i),
        _ => None,
    }
}

impl Check<'_> {
    // One canonical root SRV per slot. Reject an overlapping range, a
    // second annotation, or a handle escaping into any other operation.
    fn resolved_roots(&self, uses: &[u8]) -> Option<[[u32; 2]; 2]> {
        let mut bindings = [None; 2];
        let mut roots = [None; 2];
        for (block, b) in self.0.blocks.iter().enumerate() {
            for &i in &b.body {
                let v = V::Inst(i);
                let Op::Call(f, _) = self.op(v)? else {
                    continue;
                };
                let name = self.0.funcs[*f as usize].name.as_str();
                if name == "dx.op.createHandle" {
                    return None;
                }
                if name == "dx.op.createHandleFromBinding" {
                    let &[V::Const(desc), ..] = self.call(v, name, 217)? else {
                        return None;
                    };
                    let Const::Aggregate(fields) = &self.0.consts[desc as usize].1 else {
                        return None;
                    };
                    let &[lo, hi, space, kind] = fields.as_slice() else {
                        return None;
                    };
                    if self.k(V::Const(space))? != ROOT_CBV_SPACE
                        || self.0.int_k(V::Const(kind))? != (8, 0)
                    {
                        continue;
                    }
                    let lo = self.k(V::Const(lo))?;
                    let hi = self.k(V::Const(hi))?;
                    for (j, slot) in [SLOT_TABLES, SLOT_SHIFTS].into_iter().enumerate() {
                        if (lo..=hi).contains(&u32::from(slot))
                            && (block != 0
                                || uses[i as usize] != 1
                                || bindings[j].replace(i).is_some())
                        {
                            return None;
                        }
                    }
                } else if name == "dx.op.annotateHandle" {
                    for (j, slot) in [SLOT_TABLES, SLOT_SHIFTS].into_iter().enumerate() {
                        if self
                            .root(v, &[11, 0], u32::from(slot), ROOT_CBV_SPACE, 0)
                            .is_some()
                            && (block != 0 || roots[j].replace(i).is_some())
                        {
                            return None;
                        }
                    }
                }
            }
        }
        Some([[bindings[0]?, roots[0]?], [bindings[1]?, roots[1]?]])
    }

    // Match the actual b0 read and its exact user-data mapping. Offset zero
    // can lose its add in FOLD. Never infer a root slot from a row number.
    pub(super) fn resolved_key(&self, addr: V, user: &[UserData], bytes: u32) -> Option<Key> {
        let entry = self.bin(self.unclamped(addr)?, Bin::Shl, 2)?;
        let addr = self.bin(entry, Bin::LShr, 5)?;
        let (base, byte) = match *self.op(addr)? {
            Op::Bin(Bin::Add, base, offset) => (base, self.k(offset)?),
            _ => (addr, 0),
        };
        if byte % 32 != 0 {
            return None;
        }
        let &Op::Extract(load, lane @ 0..=3) = self.op(base)? else {
            return None;
        };
        let &[buffer, row] = self.call(load, "dx.op.cbufferLoadLegacy.i32", 59)? else {
            return None;
        };
        self.root(buffer, &[13, bytes], 0, USER_DATA_SPACE, 2)?;
        let index = self.k(row)?.checked_mul(4)?.checked_add(lane)?;
        let mut matching = user.iter().filter(|u| u.index == index);
        let u = matching.next()?;
        if matching.next().is_some() || u.root != RootType::Table || u.dword != 0 {
            return None;
        }
        Some((u.slot, byte / 4))
    }

    // Preserve the optional first-lane hint on a compute extract. The
    // pixel form must include helpers directly, without such a hint.
    pub(super) fn resolved_extract(&self, word: V, pixel: bool) -> Option<(u32, u32, Option<u32>)> {
        let &Op::Cast(Cast::Bitcast, bits) = self.op(word)? else {
            return None;
        };
        let (x, hint) = match self.call(bits, "dx.op.waveReadLaneFirst.f32", 118) {
            None => (bits, None),
            Some(&[x]) if !pixel => (x, Some(inst(bits)?)),
            _ => return None,
        };
        let &Op::Extract(V::Inst(load), 0) = self.op(x)? else {
            return None;
        };
        Some((load, inst(x)?, hint))
    }

    // Only a listed shift can be replaced by the host-resolved value.
    // A direct use of t253 on an inline index would instead see the shift
    // table's last entry. Check both the select and its complete use chain.
    fn resolved_shift(
        &self,
        result: V,
        shifts: V,
        pixel: bool,
        uses: &[u8],
    ) -> Option<(u32, u32, u32)> {
        let &Op::Select(test, inline, ordinary) = self.op(result)? else {
            return None;
        };
        let word = self.bin(inline, Bin::Shl, 4)?;
        let &Op::Cmp(pred::NE, high, z) = self.op(test)? else {
            return None;
        };
        if self.k(z)? != 0 || self.bin(high, Bin::LShr, 31)? != word {
            return None;
        }
        let (load, extract, hint) = self.resolved_extract(ordinary, pixel)?;
        let (handle, addr) = self.raw(V::Inst(load), 1)?;
        let bounded = self.bin(self.unclamped(addr)?, Bin::Shl, 2)?;
        if handle != shifts
            || self.min(bounded)? != (word, 2_097_151)
            || uses[load as usize] != 1
            || uses[extract as usize] != 1
            || uses[inst(ordinary)? as usize] != 1
            || hint.is_some_and(|i| uses[i as usize] != 1)
        {
            return None;
        }
        let (table, _, _) = self.resolved_extract(word, pixel)?;
        Some((load, extract, table))
    }

    fn resolved_plan(&self, user: &[UserData], pixel: bool) -> Option<Plan> {
        let size = user.iter().map(|u| u.index).max()?;
        if size >= 64 {
            return None;
        }
        let bytes = ((size + 1) * 4).next_multiple_of(16);
        let uses = self.uses();
        let [[_, table], handle] = self.resolved_roots(&uses)?;
        let shifts = V::Inst(handle[1]);
        let mut reads = BTreeMap::new();
        let mut extracts = vec![0usize; self.0.insts.len()];
        let mut pairs = Vec::new();
        for &i in self.0.blocks.iter().flat_map(|b| &b.body) {
            let v = V::Inst(i);
            match *self.op(v)? {
                Op::Extract(V::Inst(load), 0) => extracts[load as usize] += 1,
                Op::Select(..) => {
                    if let Some(pair) = self.resolved_shift(v, shifts, pixel, &uses) {
                        pairs.push(pair);
                    }
                }
                Op::Call(..) => {
                    if let Some((h, addr)) = self.raw(v, 1)
                        && h == V::Inst(table)
                    {
                        let key = self.resolved_key(addr, user, bytes)?;
                        reads.insert(i, (key, false));
                    }
                }
                _ => {}
            }
        }
        // The split dispatch 6608 reads its t253 root 281 times. Recount
        // saturated counters exactly, including phis and branch conditions.
        // No additional access through the old root can survive the swap.
        let exact = |i: u32, n: usize| {
            let count = uses[i as usize];
            if count != u8::MAX || n < usize::from(u8::MAX) {
                return n != 0 && n == usize::from(count);
            }
            let mut total = 0usize;
            let mut visit = |v| total += usize::from(v == V::Inst(i));
            for block in &self.0.blocks {
                for &id in block.phis.iter().chain(&block.body) {
                    for_each_operand(&self.0.insts[id as usize].op, &mut visit);
                }
                if let Some(super::Term::CondBr(cond, ..)) = block.term {
                    visit(cond);
                }
            }
            n == total
        };
        if !exact(table, reads.len()) || !exact(handle[1], pairs.len()) {
            return None;
        }
        for &(_, _, raw) in &pairs {
            reads.get_mut(&raw)?.1 = true;
        }
        let mut layout = BTreeMap::<Key, bool>::new();
        for (&i, &(key, paired)) in &reads {
            if !exact(i, extracts[i as usize]) {
                return None;
            }
            *layout.entry(key).or_default() |= paired;
        }
        let mut index = 0;
        let mut words = Vec::with_capacity(layout.len());
        let mut entries = BTreeMap::new();
        for ((slot, dword), needs_bias) in layout {
            entries.insert((slot, dword), words.len());
            words.push(ResolvedWord {
                slot,
                dword,
                needs_bias,
                index,
            });
            index += 1 + u32::from(needs_bias);
        }
        let tables = reads
            .into_iter()
            .map(|(raw, (key, paired))| (raw, entries[&key], paired))
            .collect();
        Some(Plan {
            words,
            handle,
            tables,
            shifts: pairs,
        })
    }
}

// A t252 word may feed several distinct first-lane reads, e.g. on both
// arms of a branch. Keep each hint in its original block. Replacing the
// loaded slot is legal only when every use is one of the checked decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Decode {
    load: u32,
    extract: u32,
    hint: Option<u32>,
    word: u32,
    base: u32,
    bounded: u32,
    inline_slot: u32,
    limit: u32,
}

#[derive(Default)]
struct OriginPlan {
    // Original table load -> appended dword, plus the exact decodes.
    loads: BTreeMap<u32, (u32, Vec<Decode>)>,
    // Fixed raw read -> original address before its redundant clamp.
    direct: Vec<(u32, V)>,
    // Constant reads proven to have literal offsets from these origins.
    payload: Vec<(u32, u32, u32, u32)>,
    origins: Vec<ResolvedOrigin>,
}

impl Check<'_> {
    fn origin_decode(&self, base: V, handle: V, pixel: bool, uses: &[u8]) -> Option<Decode> {
        let (word, ordinary) = self.descriptor(base, handle)?;
        let (load, extract, hint) = self.resolved_extract(word, pixel)?;
        let &Op::Select(test, scaled, _) = self.op(base)? else {
            return None;
        };
        let &Op::Cmp(_, high, _) = self.op(test)? else {
            return None;
        };
        let handle = self.annotated(handle, &[11, 0])?;
        let &[bounded, ..] = self.call(handle, "dx.op.createHandleFromHeap", 218)? else {
            return None;
        };
        let (selected, limit) = self.min(bounded)?;
        let &Op::Select(_, inline, _) = self.op(selected)? else {
            return None;
        };
        // The only users of the undecoded word are its high-bit test,
        // scaled offset and slot select. Neither intermediate may escape.
        // A decoded byte origin and the clamped slot remain bit-exact.
        if self.k(ordinary)? != 0
            || uses[load as usize] != 1
            || hint.is_some_and(|h| uses[h as usize] != 1)
            || uses[inst(word)? as usize] != 3
            || uses[inst(high)? as usize] != 1
            || uses[inst(test)? as usize] != 2
            || uses[inst(scaled)? as usize] != 1
            || uses[inst(selected)? as usize] != 1
        {
            return None;
        }
        Some(Decode {
            load,
            extract,
            hint,
            word: inst(word)?,
            base: inst(base)?,
            bounded: inst(bounded)?,
            inline_slot: self.k(inline)?,
            limit,
        })
    }

    fn origins(&self, plan: &Plan, pixel: bool) -> OriginPlan {
        let mut result = OriginPlan::default();
        let uses = self.uses();
        // The old shift pairs and constant decodes are disjoint. Exclude
        // a whole layout entry if any lookup also resolves a shift.
        let indices: BTreeMap<_, _> = plan
            .tables
            .iter()
            .filter_map(|&(load, n, _)| {
                let word = plan.words[n];
                (!word.needs_bias).then_some((load, word.index))
            })
            .collect();
        let mut rows = BTreeMap::<u32, BTreeMap<u32, Decode>>::new();
        let mut direct = Vec::new();
        for &id in self.0.blocks.iter().flat_map(|b| &b.body) {
            let v = V::Inst(id);
            let Some(((handle, addr), mask)) = [15, 7, 3, 1]
                .into_iter()
                .find_map(|mask| self.raw(v, mask).map(|read| (read, mask)))
            else {
                continue;
            };
            let Some(byte) = self.unclamped(addr) else {
                continue;
            };
            let terms = match self.op(byte) {
                Some(&Op::Bin(Bin::Add, a, b)) => [(a, self.k(b)), (b, self.k(a))],
                _ => [(byte, Some(0)), (byte, None)],
            };
            for (base, offset) in terms {
                let Some(site) = self.origin_decode(base, handle, pixel, &uses) else {
                    continue;
                };
                if !indices.contains_key(&site.load) {
                    continue;
                }
                rows.entry(site.load).or_default().insert(site.word, site);
                // Replacing only this raw operation's address preserves all
                // other uses of the min, including dynamic offsets, large
                // literals and additions that may wrap. Keep the view mask.
                if let Some(k) =
                    offset.filter(|&k| u64::from(k) + CONSTANTS_REACH <= u64::from(RAW_BYTE_LIMIT))
                {
                    if addr != byte {
                        direct.push((site.load, id, byte));
                    }
                    if k.is_multiple_of(4) {
                        result
                            .payload
                            .push((site.load, id, k, k + mask.count_ones() * 4));
                    }
                }
                break;
            }
        }
        let first = plan
            .words
            .iter()
            .map(|w| 1 + u32::from(w.needs_bias))
            .sum::<u32>();
        let mut offsets = BTreeMap::new();
        for (load, decodes) in rows {
            let d = decodes.values().next().unwrap();
            let count = uses[d.extract as usize];
            // One per distinct word with a single-use hint (or direct cast).
            // A shared payload, status read or saturated use count must fail.
            if count == u8::MAX
                || usize::from(count) != decodes.len()
                || decodes.values().any(|s| {
                    (s.extract, s.inline_slot, s.limit) != (d.extract, d.inline_slot, d.limit)
                })
            {
                continue;
            }
            let origin = ResolvedOrigin {
                index: indices[&load],
                inline_slot: d.inline_slot,
                limit: d.limit,
            };
            let offset = *offsets.entry(origin).or_insert_with(|| {
                let offset = first + 2 * result.origins.len() as u32;
                result.origins.push(origin);
                offset
            });
            result
                .loads
                .insert(load, (offset, decodes.into_values().collect()));
        }
        result.direct = direct
            .into_iter()
            .filter_map(|(load, id, byte)| result.loads.contains_key(&load).then_some((id, byte)))
            .collect();
        result
    }
}

impl Module {
    fn resolve_origins(&mut self, origins: &OriginPlan) {
        if origins.loads.is_empty() {
            return;
        }
        let mut after = BTreeMap::new();
        for (_, decodes) in origins.loads.values() {
            let site = decodes[0];
            let mut extract = self.insts[site.extract as usize].clone();
            extract.op = Op::Extract(V::Inst(site.load), 1);
            let y = self.insts.len() as u32;
            self.insts.push(extract);
            after.insert(site.extract, y);
            for &d in decodes {
                let mut offset = V::Inst(y);
                if let Some(h) = d.hint {
                    let mut wave = self.insts[h as usize].clone();
                    let Op::Call(_, args) = &mut wave.op else {
                        unreachable!()
                    };
                    args[1] = offset;
                    let id = self.insts.len() as u32;
                    after.insert(h, id);
                    self.insts.push(wave);
                    offset = V::Inst(id);
                }
                self.insts[d.base as usize].op = Op::Cast(Cast::Bitcast, offset);
                self.insts[d.bounded as usize].op = self.insts[d.word as usize].op.clone();
            }
        }
        for &(id, byte) in &origins.direct {
            let Op::Call(_, args) = &mut self.insts[id as usize].op else {
                unreachable!()
            };
            args[2] = byte;
        }
        // Insert the extra extract and any first-lane operation immediately
        // after their originals. No operation crosses a mask or branch.
        for b in &mut self.blocks {
            let old = std::mem::take(&mut b.body);
            for id in old {
                b.body.push(id);
                if let Some(&extra) = after.get(&id) {
                    b.body.push(extra)
                }
            }
        }
    }
}

impl Module {
    pub(in crate::emit) fn resolved(&mut self, pixel: bool, compute: bool, passes: u32) {
        REQUEST.with_borrow_mut(|request| {
            let Some(r) = request else { return };
            let hash = std::mem::take(&mut r.hash);
            r.result = None;
            if hash == 0
                || hash != by_hash::current_hash()
                || pixel != r.pixel
                || compute == pixel
                || passes & DEAD == 0
            {
                return;
            }
            if let Some(plan) = Check(self).resolved_plan(&r.user, pixel) {
                if let Some(payload) = &mut r.payload {
                    let proof = Check(self).origins(&plan, pixel);
                    let first = plan
                        .words
                        .iter()
                        .map(|w| 1 + u32::from(w.needs_bias))
                        .sum::<u32>();
                    let mut grouped = BTreeMap::new();
                    for (load, id, byte, end) in proof.payload {
                        let Some(&(pair, _)) = proof.loads.get(&load) else {
                            continue;
                        };
                        let origin = proof.origins[((pair - first) / 2) as usize];
                        grouped
                            .entry(origin)
                            .or_insert_with(Vec::new)
                            .push((id, byte, end));
                    }
                    // Bound root cost even if another shader layout is admitted.
                    // Give the most frequently referenced views priority.
                    let mut grouped: Vec<_> = grouped.into_iter().collect();
                    grouped.sort_by_key(|(_, reads)| std::cmp::Reverse(reads.len()));
                    for (origin, reads) in grouped.into_iter().take(CONSTANT_VIEWS) {
                        let index = payload.views.len();
                        let end = reads.iter().map(|r| r.2).max().unwrap();
                        payload.views.push(ConstantView { origin, end });
                        for (id, byte, _) in reads {
                            payload.sites.push((id, index, byte));
                        }
                    }
                }
                let origins = if r.origins {
                    Check(self).origins(&plan, pixel)
                } else {
                    OriginPlan::default()
                };
                if r.cbv {
                    r.packet = Some(
                        plan.tables
                            .iter()
                            .map(|&(load, index, _)| {
                                let word = origins
                                    .loads
                                    .get(&load)
                                    .map_or(plan.words[index].index, |&(base, _)| base);
                                (load, word)
                            })
                            .collect(),
                    );
                }
                let table = V::Inst(plan.handle[1]);
                let words = self.resolve_inputs(plan, &origins);
                checker_rows::apply(self, hash, table, &words);
                r.result = Some((words, origins.origins));
            }
        });
    }

    fn resolve_inputs(&mut self, plan: Plan, origins: &OriginPlan) -> Vec<ResolvedWord> {
        let Plan {
            words,
            handle,
            tables,
            shifts,
        } = plan;
        // Both operations have only literal inputs except the annotation's
        // own handle. They must dominate even the first t252 lookup.
        let entry = &mut self.blocks[0].body;
        entry.retain(|i| !handle.contains(i));
        entry.splice(0..0, handle);
        for (load, n, paired) in tables {
            let origin = origins.loads.get(&load);
            let addr = self.i32(origin.map_or(words[n].index, |&(i, _)| i) * 4);
            let mask = self.i8(if paired || origin.is_some() { 3 } else { 1 });
            let Op::Call(_, args) = &mut self.insts[load as usize].op else {
                unreachable!()
            };
            args[1] = V::Inst(handle[1]);
            args[2] = addr;
            args[4] = mask;
        }
        let mut retired = vec![false; self.insts.len()];
        for (load, extract, table) in shifts {
            retired[load as usize] = true;
            self.insts[extract as usize].op = Op::Extract(V::Inst(table), 1);
        }
        // Only remove the replaced reads. The ordinary optimizer already
        // pruned declarations, and inactive instructions may have stale
        // function IDs. No callback into the whole-module optimizer here.
        for b in &mut self.blocks {
            b.body.retain(|&i| !retired[i as usize]);
        }
        self.resolve_origins(origins);
        words
    }
}

impl crate::emit::shader::Shader {
    pub(in crate::emit) fn resolved_views(&mut self, passes: u32) {
        self.m.resolved(
            self.pixel,
            self.threads.is_some() && self.mesh.is_none(),
            passes,
        );
        let reads = REQUEST.with_borrow_mut(|req| req.as_mut()?.packet.take());
        if let Some(reads) = reads {
            let packet_ok = self.resolve_cbv(&reads);
            REQUEST.with_borrow_mut(|r| {
                let r = r.as_mut().unwrap();
                if !packet_ok || r.payload.as_mut().is_some_and(|p| !self.bind_payload(p)) {
                    r.result = None;
                }
            });
        }
    }

    pub(super) fn bind_payload(&mut self, payload: &mut Payload) -> bool {
        if payload.views.is_empty()
            || payload.views.len() > CONSTANT_VIEWS
            || payload.sites.is_empty()
        {
            return false;
        }
        let mut roots = Vec::new();
        let first = self.m.blocks[self.entry].body.len();
        for index in 0..payload.views.len() {
            let register = CONSTANT_SRV + index as u8;
            if self.root_srvs.iter().any(|&(slot, _)| slot == register) {
                return false;
            }
            roots.push(self.root_srv_handle(register));
        }
        let header = self.m.blocks[self.entry].body.split_off(first);
        self.m.blocks[self.entry].body.splice(0..0, header);
        for (id, root, relative) in payload.sites.drain(..) {
            let byte = self.m.i32(relative);
            let Op::Call(_, args) = &mut self.m.insts[id as usize].op else {
                return false;
            };
            // Keep the original block, mask, alignment, data type and
            // first-lane operations. The descriptor, not its data, is fixed.
            args[1] = roots[root];
            args[2] = byte;
        }
        true
    }

    // The proof in resolved_plan allows only component-zero extracts of
    // table loads. All component-one uses here were constructed above from
    // the same packet. Replace each extract in place, including pairs
    // straddling two 16-byte rows. Never move a load past a control edge.
    fn resolve_cbv(&mut self, reads: &BTreeMap<u32, u32>) -> bool {
        use crate::emit::bitcode::Attr;

        if reads.is_empty() || self.root_cbvs.iter().any(|&(slot, _)| slot == RESOLVED_CBV) {
            return false;
        }
        let start = self.m.blocks[self.entry].body.len();
        let cbv = self.root_cbv_handle(RESOLVED_CBV);
        let prefix = self.m.blocks[self.entry].body.split_off(start);
        self.m.blocks[self.entry].body.splice(0..0, prefix);
        for block in 0..self.m.blocks.len() {
            let body = std::mem::take(&mut self.m.blocks[block].body);
            self.m.blocks[block].body.reserve(body.len());
            let mut rows = BTreeMap::new();
            for id in body {
                if reads.contains_key(&id) {
                    continue;
                }
                if let Op::Extract(V::Inst(load), lane) = self.m.insts[id as usize].op
                    && let Some(&index) = reads.get(&load)
                {
                    let dword = index + lane;
                    let row = *rows.entry(dword / 4).or_insert_with(|| {
                        let ri = self.m.i32(dword / 4);
                        self.op(
                            block,
                            "cbufferLoadLegacy.i32",
                            Attr::ReadOnly,
                            self.t.cbuf_ret,
                            59,
                            &[cbv, ri],
                        )
                    });
                    let bits = self.m.extract(block, row, dword % 4);
                    self.m.insts[id as usize].op = Op::Cast(Cast::Bitcast, bits);
                }
                self.m.blocks[block].body.push(id);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{
        bitcode::{Attr, Term},
        shader::Shader,
    };

    const PS: u64 = 0x48e7_4d16_cbfa_45e3;
    const CS: u64 = 0x87df_9971_1607_dd60;
    const USERS: [UserData; 2] = [
        UserData {
            index: 8,
            slot: 7,
            root: RootType::Table,
            dword: 0,
        },
        UserData {
            index: 9,
            slot: 3,
            root: RootType::Table,
            dword: 0,
        },
    ];

    fn raw(s: &mut Shader, handle: V, address: V, mask: u8, hint: bool) -> (V, V) {
        let args = [
            handle,
            address,
            s.m.undef(s.t.i32),
            s.m.i8(mask),
            s.m.i32(4),
        ];
        let load = s.op(
            s.entry,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &args,
        );
        let mut x = s.m.extract(s.entry, load, 0);
        if hint {
            x = s.op(
                s.entry,
                "waveReadLaneFirst.f32",
                Attr::NoUnwind,
                s.t.f32,
                118,
                &[x],
            );
        }
        let word = s.m.cast(s.entry, Cast::Bitcast, x, s.t.i32);
        (load, word)
    }

    fn limit(s: &mut Shader, addr: V, k: u32) -> V {
        let k = s.m.i32(k);
        s.op(
            s.entry,
            "binary.i32",
            Attr::ReadNone,
            s.t.i32,
            40,
            &[addr, k],
        )
    }

    fn fixture(change: &str, hint: bool) -> Module {
        fixture_shader(change, hint).m
    }

    fn fixture_shader(change: &str, hint: bool) -> Shader {
        let mut s = Shader::new(!hint);
        let e = s.entry;
        let (zero, two, five) = (s.m.i32(0), s.m.i32(2), s.m.i32(5));
        let kind = s.m.i8(2);
        let bind = s.m.aggregate(s.t.bind, &[zero, zero, zero, kind]);
        let varying = s.m.bool(change == "varying base");
        let cb = s.op(
            e,
            "createHandleFromBinding",
            Attr::ReadNone,
            s.t.handle,
            217,
            &[bind, zero, varying],
        );
        let cb = s.annotate(e, cb, 13, if change == "cb size" { 32 } else { 48 });
        let data = s.op(
            e,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            s.t.cbuf_ret,
            59,
            &[cb, two],
        );
        let a = s.m.extract(e, data, 0);
        let b = s.m.extract(e, data, 1);
        let off = s.m.i32(if change == "unaligned" { 130 } else { 128 });
        let added =
            s.m.bin(e, Bin::Add, a, if change == "dynamic" { b } else { off });
        let tables = s.root_srv_handle(if change == "table binding" {
            250
        } else {
            SLOT_TABLES
        });
        let mut words = Vec::new();
        for base in [added, b, added] {
            let ix = s.m.bin(e, Bin::LShr, base, five);
            let addr = s.m.bin(e, Bin::Shl, ix, two);
            // Shader::op supplies the raw byte limit on each address.
            let (load, word) = raw(
                &mut s,
                tables,
                addr,
                if change == "mask" { 3 } else { 1 },
                hint,
            );
            if change == "status" {
                s.m.extract(e, load, 4);
            }
            words.push(word);
        }
        let shifts = s.root_srv_handle(if change == "shift binding" {
            251
        } else {
            SLOT_SHIFTS
        });
        let k = if change == "wrong last" {
            2_097_150
        } else {
            2_097_151
        };
        let index = limit(
            &mut s,
            if change == "different word" {
                words[1]
            } else {
                words[0]
            },
            k,
        );
        let addr = s.m.bin(e, Bin::Shl, index, two);
        let addr = if change == "wrong cap" {
            limit(&mut s, addr, 4)
        } else {
            addr
        };
        let (_, shift) = raw(&mut s, shifts, addr, 1, hint);
        let bit = s.m.i32(31);
        let high = s.m.bin(e, Bin::LShr, words[0], bit);
        let test = s.m.cmp(e, pred::NE, high, zero);
        let scale = s.m.i32(if change == "inline" { 3 } else { 4 });
        let inline = s.m.bin(e, Bin::Shl, words[0], scale);
        let bias = s.m.select(e, test, inline, shift);
        if change.starts_with("many shifts") {
            for _ in 1..281 {
                let (_, extra) = raw(&mut s, shifts, addr, 1, hint);
                s.m.select(e, test, inline, extra);
            }
            if change == "many shifts plus dynamic" {
                raw(&mut s, shifts, a, 1, hint);
            }
        }
        if change == "shift escapes" {
            s.m.bin(e, Bin::Add, shift, zero);
        }
        if change == "unmatched shift" {
            raw(&mut s, shifts, a, 1, false);
        }
        if change == "handle escapes" {
            s.m.select(e, test, shifts, tables);
        }
        let payload = if change.starts_with("origin") {
            let word = words[1];
            let high = s.m.bin(e, Bin::LShr, word, bit);
            let test = s.m.cmp(e, pred::NE, high, zero);
            let shared = s.m.i32(667);
            let slot = s.m.select(e, test, shared, word);
            let scaled = s.m.bin(e, Bin::Shl, word, scale);
            let base = s.m.select(
                e,
                test,
                scaled,
                if change == "origin bias" { two } else { zero },
            );
            let idx = limit(&mut s, slot, 999);
            let flag = s.m.bool(false);
            let h = s.op(
                e,
                "createHandleFromHeap",
                Attr::ReadOnly,
                s.t.handle,
                218,
                &[idx, flag, flag],
            );
            let handle = s.annotate(e, h, 11, 0);
            if change == "origin extra word" {
                s.m.bin(e, Bin::And, word, five);
            }
            if change == "origin extra test" {
                s.m.select(e, test, five, two);
            }
            if change == "origin extra slot" {
                s.m.bin(e, Bin::And, slot, five);
            }
            if change == "origin extra offset" {
                s.m.bin(e, Bin::And, scaled, five);
            }
            if change == "origin extra extract" {
                let (_, extract, _) = Check(&s.m).resolved_extract(word, !hint).unwrap();
                s.m.cast(e, Cast::Bitcast, V::Inst(extract), s.t.i32);
            }
            for byte in [
                0xffc0,
                0xffc4,
                RAW_BYTE_LIMIT,
                RAW_BYTE_LIMIT + 4,
                u32::MAX - 3,
            ] {
                let k = s.m.i32(byte);
                let address = s.m.bin(e, Bin::Add, base, k);
                raw(&mut s, handle, address, 15, hint);
            }
            let address = s.m.bin(e, Bin::Add, off, base);
            raw(&mut s, handle, address, 15, hint);
            let address = s.m.bin(e, Bin::Add, b, base);
            raw(&mut s, handle, address, 3, hint);
            raw(&mut s, handle, base, 1, hint).1
        } else {
            words[1]
        };
        let result = s.m.bin(e, Bin::Xor, bias, payload);
        s.m.bin(e, Bin::Xor, result, words[2]);
        s.m.terminate(e, Term::Ret);
        s
    }

    #[test]
    fn literal_views_prove_every_component_and_leave_the_dynamic_reads_bounded() {
        for (hash, pixel) in [(PS, true), (CS, false)] {
            let _scope = by_hash::enter_hash(hash);
            for change in [
                "origin",
                "origin bias",
                "origin extra word",
                "origin extra extract",
                "origin extra test",
                "origin extra slot",
                "origin extra offset",
                "occupied",
                "unconsumed",
            ] {
                let mut shader = fixture_shader(
                    if change.starts_with("origin") {
                        change
                    } else {
                        "origin"
                    },
                    !pixel,
                );
                if !pixel {
                    shader.threads = Some([8, 8, 1]);
                }
                if change == "occupied" {
                    shader.root_srv_handle(CONSTANT_SRV);
                }
                let result = request(hash, &USERS, false, true, true, || {
                    if change == "unconsumed" {
                        shader.m.resolved(pixel, !pixel, DEAD);
                    } else {
                        shader.resolved_views(DEAD);
                    }
                });
                if change != "origin" {
                    assert!(result.is_none(), "{change}");
                    continue;
                }
                let (_, words, offsets, views) = result.unwrap();
                assert!(offsets.is_empty());
                assert_eq!(words.len(), 2);
                assert_eq!(
                    views,
                    [ConstantView {
                        origin: ResolvedOrigin {
                            index: 0,
                            inline_slot: 667,
                            limit: 999
                        },
                        end: 0xffd0,
                    }]
                );
                let srv = shader
                    .root_srvs
                    .iter()
                    .find(|e| e.0 == CONSTANT_SRV)
                    .unwrap()
                    .1;
                let check = Check(&shader.m);
                let mut literal = Vec::new();
                let mut untouched = 0;
                for &id in &shader.m.blocks[0].body {
                    for mask in [1, 3, 15] {
                        if let Some((handle, addr)) = check.raw(V::Inst(id), mask) {
                            if handle == srv {
                                literal.push((mask, check.k(addr).unwrap()));
                            } else {
                                untouched += 1;
                            }
                        }
                    }
                }
                assert_eq!(literal, [(15, 0xffc0), (15, 128), (1, 0)]);
                assert_eq!(untouched, 5);
            }
        }
    }

    #[test]
    fn cbv_plans_preserve_offsets_and_avoid_rebinding_occupied_slots() {
        for (hash, pixel) in [(PS, true), (CS, false)] {
            let _scope = by_hash::enter_hash(hash);
            for origins in [false, true] {
                let mut original = fixture("origin", !pixel);
                let (_, words, bases) = resolved(hash, &USERS, origins, false, || {
                    original.resolved(pixel, !pixel, DEAD);
                })
                .unwrap();
                for occupied in [false, true] {
                    let mut shader = fixture_shader("origin", !pixel);
                    if !pixel {
                        shader.threads = Some([8, 8, 1]);
                    }
                    if occupied {
                        shader.root_cbv_handle(RESOLVED_CBV);
                    }
                    let result = resolved(hash, &USERS, origins, true, || {
                        shader.resolved_views(DEAD);
                    });
                    if occupied {
                        assert!(result.is_none());
                        continue;
                    }
                    let (_, packet, offsets) = result.unwrap();
                    assert_eq!(packet, words);
                    assert_eq!(offsets, bases);
                    let cb = shader
                        .root_cbvs
                        .iter()
                        .find(|x| x.0 == RESOLVED_CBV)
                        .unwrap()
                        .1;
                    let srv = shader
                        .root_srvs
                        .iter()
                        .find(|x| x.0 == SLOT_SHIFTS)
                        .unwrap()
                        .1;
                    let check = Check(&shader.m);
                    let mut loaded = Vec::new();
                    for &i in &shader.m.blocks[0].body {
                        let v = V::Inst(i);
                        if let Some(&[h, row]) = check.call(v, "dx.op.cbufferLoadLegacy.i32", 59)
                            && h == cb
                        {
                            assert!(!loaded.contains(&row));
                            loaded.push(row);
                        }
                        for mask in [1, 3] {
                            assert!(!matches!(check.raw(v, mask), Some((h, _)) if h == srv));
                        }
                    }
                    assert!(!loaded.is_empty());
                }
            }
        }
    }

    #[test]
    fn cbv_packet_pair_straddles_rows_without_extra_or_misaligned_reads() {
        let mut s = Shader::new(true);
        let e = s.entry;
        let srv = s.root_srv_handle(SLOT_SHIFTS);
        let addr = s.m.i32(12);
        let (load, x) = raw(&mut s, srv, addr, 3, false);
        let y = s.m.extract(e, load, 1);
        let Op::Cast(_, x) = s.m.insts[inst(x).unwrap() as usize].op else {
            panic!()
        };
        assert!(s.resolve_cbv(&BTreeMap::from([(inst(load).unwrap(), 3)])));
        for (v, col, index) in [(x, 3, 0), (y, 0, 1)] {
            let expected = s.m.i32(index);
            let check = Check(&s.m);
            let &Op::Cast(Cast::Bitcast, component) = check.op(v).unwrap() else {
                panic!()
            };
            let &Op::Extract(row, lane) = check.op(component).unwrap() else {
                panic!()
            };
            assert_eq!(lane, col);
            assert_eq!(
                check.call(row, "dx.op.cbufferLoadLegacy.i32", 59).unwrap()[1],
                expected
            );
        }
    }

    #[test]
    fn constant_origins_preserve_hints_and_dynamic_or_large_limits() {
        for (hash, pixel) in [(PS, true), (CS, false)] {
            let _scope = by_hash::enter_hash(hash);
            let mut m = fixture("origin", !pixel);
            let hints = |m: &Module| {
                m.blocks
                    .iter()
                    .flat_map(|b| b.body.iter())
                    .filter(|&&i| {
                        Check(m)
                            .call(V::Inst(i), "dx.op.waveReadLaneFirst.f32", 118)
                            .is_some()
                    })
                    .count()
            };
            let before = hints(&m);
            let (_, words, origins) =
                with_resolved_origins(hash, &USERS, || m.resolved(pixel, !pixel, DEAD)).unwrap();
            assert_eq!(
                origins,
                [ResolvedOrigin {
                    index: 0,
                    inline_slot: 667,
                    limit: 999
                }]
            );
            assert_eq!(words.len(), 2);
            assert_eq!(hints(&m), before + usize::from(!pixel));
            let check = Check(&m);
            let mut caps = Vec::new();
            let mut pair = false;
            for &i in &m.blocks[0].body {
                for mask in [1, 3, 15] {
                    let Some((h, addr)) = check.raw(V::Inst(i), mask) else {
                        continue;
                    };
                    if check
                        .root(h, &[11, 0], u32::from(SLOT_SHIFTS), ROOT_CBV_SPACE, 0)
                        .is_some()
                    {
                        pair |= mask == 3 && check.k(addr) == Some(12);
                    } else {
                        caps.push(check.min(addr).map(|(_, cap)| cap));
                    }
                }
            }
            assert!(pair);
            let cap = Some(RAW_BYTE_LIMIT);
            assert_eq!(caps, [None, cap, cap, cap, cap, None, cap, None]);
        }
    }

    #[test]
    fn origin_projection_keeps_the_original_bits_and_cap() {
        let origin = ResolvedOrigin {
            index: 7,
            inline_slot: 606_783,
            limit: 999_999,
        };
        for value in [
            0,
            1,
            999_999,
            1_000_000,
            0x7fff_ffff,
            0x8000_0000,
            0x8000_0033,
            0x87ff_f000,
            0x87ff_f001,
            0x8800_0000,
            0xf000_0001,
            u32::MAX,
        ] {
            let (slot, bias) = if value & 0x8000_0000 != 0 {
                (606_783, value << 4)
            } else {
                (value, 0)
            };
            let Some([idx, offset]) = origin.resolve(value) else {
                assert!(u64::from(bias) > CONSTANTS_REACH);
                continue;
            };
            assert_eq!(idx, slot.min(999_999));
            for k in [
                0,
                4,
                32,
                0xffbc,
                0xffc0,
                0xffc4,
                RAW_BYTE_LIMIT,
                RAW_BYTE_LIMIT + 16,
                u32::MAX - 3,
            ] {
                let old = bias.wrapping_add(k).min(RAW_BYTE_LIMIT);
                let actual = if u64::from(k) + CONSTANTS_REACH <= u64::from(RAW_BYTE_LIMIT) {
                    offset.checked_add(k).unwrap()
                } else {
                    offset.wrapping_add(k).min(RAW_BYTE_LIMIT)
                };
                assert_eq!(old, actual, "entry {value:x}, offset {k:x}");
            }
        }
    }

    #[test]
    fn constant_origins_decline_mixed_consumers() {
        for (hash, pixel) in [(PS, true), (CS, false)] {
            let _scope = by_hash::enter_hash(hash);
            for why in [
                "origin bias",
                "origin extra word",
                "origin extra test",
                "origin extra offset",
                "origin extra slot",
                "origin extra extract",
            ] {
                let mut m = fixture(why, !pixel);
                let (_, _, origins) =
                    with_resolved_origins(hash, &USERS, || m.resolved(pixel, !pixel, DEAD))
                        .unwrap();
                assert!(origins.is_empty(), "{why}");
            }
        }
    }

    #[test]
    fn fixed_entries_pair_their_exact_bias_and_deduplicate_the_layout() {
        for (hash, pixel) in [(PS, true), (CS, false)] {
            let _scope = by_hash::enter_hash(hash);
            let mut m = fixture("", !pixel);
            let (_, layout) =
                with_resolved(hash, &USERS, || m.resolved(pixel, !pixel, DEAD)).unwrap();
            assert_eq!(
                layout,
                [
                    ResolvedWord {
                        slot: 3,
                        dword: 0,
                        needs_bias: false,
                        index: 0
                    },
                    ResolvedWord {
                        slot: 7,
                        dword: 32,
                        needs_bias: true,
                        index: 1
                    },
                ]
            );
            let check = Check(&m);
            let body = &m.blocks[0].body;
            let h = V::Inst(body[1]);
            check.root(h, &[11, 0], 253, 1, 0).unwrap();
            let reads: Vec<_> = body
                .iter()
                .filter_map(|&i| {
                    let v = V::Inst(i);
                    let &[handle, addr, _, mask, _] =
                        check.call(v, "dx.op.rawBufferLoad.f32", 139)?
                    else {
                        panic!()
                    };
                    assert_eq!(handle, h);
                    Some((i, check.k(addr).unwrap(), m.int_k(mask).unwrap().1))
                })
                .collect();
            assert_eq!(
                reads
                    .iter()
                    .map(|&(_, addr, mask)| (addr, mask))
                    .collect::<Vec<_>>(),
                [(4, 3), (0, 1), (4, 1)]
            );
            assert!(body.iter().any(|&i| matches!(m.insts[i as usize].op, Op::Extract(V::Inst(load),1) if load==reads[0].0)));
            let hints = body
                .iter()
                .filter(|&&i| {
                    check
                        .call(V::Inst(i), "dx.op.waveReadLaneFirst.f32", 118)
                        .is_some()
                })
                .count();
            assert_eq!(hints, if pixel { 0 } else { 4 });
        }
    }

    #[test]
    fn saturated_root_counts_still_check_every_single_access() {
        let valid = fixture("many shifts", true);
        let plan = Check(&valid).resolved_plan(&USERS, false).unwrap();
        assert_eq!(plan.shifts.len(), 281);
        assert_eq!(plan.words.len(), 2);
        let unexpected = fixture("many shifts plus dynamic", true);
        assert!(Check(&unexpected).resolved_plan(&USERS, false).is_none());
    }

    #[test]
    fn incomplete_or_ambiguous_bindings_refuse_the_entire_companion() {
        let _scope = by_hash::enter_hash(PS);
        for change in [
            "table binding",
            "shift binding",
            "varying base",
            "cb size",
            "dynamic",
            "unaligned",
            "mask",
            "status",
            "wrong last",
            "different word",
            "wrong cap",
            "inline",
            "shift escapes",
            "unmatched shift",
            "handle escapes",
            "helper hint",
        ] {
            let mut m = fixture(change, change == "helper hint");
            let before = m.blocks[0].body.clone();
            assert!(
                with_resolved(PS, &USERS, || m.resolved(true, false, DEAD)).is_none(),
                "{change}"
            );
            assert_eq!(m.blocks[0].body, before);
        }
        let mut m = fixture("", false);
        let mut users = USERS;
        users[1].root = RootType::Constants;
        assert!(with_resolved(PS, &users, || m.resolved(true, false, DEAD)).is_none());
        assert!(with_resolved(PS, &USERS[..1], || m.resolved(true, false, DEAD)).is_none());
        let duplicate = [USERS[0], USERS[1], USERS[0]];
        assert!(with_resolved(PS, &duplicate, || m.resolved(true, false, DEAD)).is_none());
    }

    #[test]
    fn only_one_matching_uncached_translation_can_publish_the_layout() {
        let _scope = by_hash::enter_hash(PS);
        let mut m = fixture("", false);
        let before = m.blocks[0].body.clone();
        m.resolved(true, false, DEAD);
        assert!(with_resolved(PS ^ 1, &USERS, || panic!("unsupported")).is_none());
        assert!(with_resolved(CS, &USERS, || m.resolved(false, true, DEAD)).is_none());
        assert!(with_resolved(PS, &USERS, || m.resolved(false, true, DEAD)).is_none());
        assert!(with_resolved(PS, &USERS, || m.resolved(true, false, 0)).is_none());
        assert_eq!(m.blocks[0].body, before);
        assert!(
            with_resolved(PS, &USERS, || {
                assert!(with_resolved(PS, &USERS, || panic!("nested")).is_none());
                m.resolved(true, false, DEAD);
                m.resolved(true, false, DEAD);
            })
            .is_none()
        );
        assert!(REQUEST.with_borrow(Option::is_none));
    }
}
