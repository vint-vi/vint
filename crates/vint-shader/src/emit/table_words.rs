//! A direct, named table access reads a word the CPU has just assembled.
//! Pass the most frequently used ones as compute root constants. Keep the
//! list binding and its full resource preparation, including for the fallback.

use super::{
    BTreeMap, Bin, Fields, Lower, Lowered, NULL, Operand, Reg, ResourceType, Role, RootType, Site,
    Source, Term, Val, pred,
};
use crate::emit::bitcode::V;
use crate::emit::{OPT_TABLE_SHIFTS, USER_TABLE_ACTIVE, USER_TABLE_ENTRY, USER_TABLE_SHIFT};

#[derive(Clone, Copy)]
pub(super) struct Promoted {
    pub(super) selected: V,
    listed: V,
    slow: usize,
    body: usize,
    shift: Option<V>,
}

// Bound root traffic as well as signature size. A table parameter and the
// other root views still need space. Count every view at its worst cost.
const MAX_ENTRIES: usize = 12;

fn fits_root(dwords: u32, views: usize) -> bool {
    dwords <= 64 && dwords.next_multiple_of(4) as usize + 2 * views <= 64
}

pub(super) fn fits(l: &Lowered) -> bool {
    fits_root(
        l.user_data
            .iter()
            .map(|u| u.index + 1)
            .max()
            .unwrap_or_default(),
        l.root_cbvs.len() + l.root_srvs.len() + l.root_uavs.len(),
    )
}

impl Lower<'_> {
    /// Accept only the original user SGPR plus an immediate byte offset.
    /// No phis, selects, derived base addresses or implicit sampler strides.
    pub(super) fn table_key(&self, load: Site, first: u8) -> Option<(usize, u32)> {
        let a = self.scalar.get(&load)?;
        let rp = self.x.native.layout.get(a.param)?;
        if rp.root != RootType::Table
            || a.dynamic.is_some()
            || u32::from(rp.user_data) < self.user_first()
        {
            return None;
        }
        let li = &self.x.p.blocks[load.0].insts[load.1];
        let Fields::Smem {
            base: Operand::Scalar { code, .. },
            soffset: Operand::Scalar { code: NULL, .. },
            offset,
            ..
        } = &li.fields
        else {
            return None;
        };
        if self.params.get(&li.read(Reg::S(*code))?) != Some(&(a.param, 0))
            || *offset as u32 != a.offset
        {
            return None;
        }
        let byte = a.offset.checked_add(4 * u32::from(first))?;
        if byte % 32 != 0 || byte / 32 >= (1 << 14) {
            return None;
        }
        Some((a.param, byte))
    }

    pub(super) fn table_prologue(&mut self) {
        let mut counts = BTreeMap::<_, usize>::new();
        for desc in &self.x.res.descriptors {
            if desc.role == Role::Resource
                && let Source::Loaded { load, first } = desc.source
                && let Some(key) = self.table_key(load, first)
            {
                *counts.entry(key).or_default() += 1;
            }
        }
        let mut picks: Vec<_> = counts
            .into_iter()
            .filter(|&((param, byte), _)| {
                let slot = self.x.native.layout[param].slot;
                self.x.native.used.iter().any(|u| {
                    u.root == RootType::Table
                        && u.slot == slot
                        && u.kind != ResourceType::Sampler
                        && u.table_offset_dwords == byte / 4
                })
            })
            .collect();
        if picks.is_empty() {
            return;
        }
        picks.sort_unstable_by_key(|&(key, count)| (std::cmp::Reverse(count), key));
        picks.truncate(MAX_ENTRIES);

        // One uniform branch for the entire group of reads. If any word
        // was unavailable, use the exact list addresses for all of them.
        // Only the immutable, bounds-checked table SRV is read here. All
        // operations on the resources themselves stay at the original site.
        let entry = self.s.entry;
        let slow = self.s.m.new_block();
        let body = self.s.m.new_block();
        let enabled = self.host_word(RootType::Other(USER_TABLE_ACTIVE), 0, 0);
        let zero = self.s.m.i32(0);
        let direct = self.s.m.cmp(entry, pred::NE, enabled, zero);
        self.s.m.terminate(entry, Term::CondBr(direct, body, slow));
        self.cur = slow;
        for ((param, byte), _) in picks {
            let slot = self.x.native.layout[param].slot;
            let word = self.host_word(RootType::Other(USER_TABLE_ENTRY), slot, byte / 4);
            let Val::I32(base) = self.user(param, 0) else {
                unreachable!()
            };
            let offset = self.s.m.i32(byte);
            let addr = self.s.m.bin(slow, Bin::Add, base, offset);
            let listed = self.heap_slot(RootType::Table, addr, false);
            let v = self.s.m.phi(body, self.s.t.i32);
            self.s.m.set_phi(v, vec![(word, entry), (listed, slow)]);
            self.table_words.insert(
                (param, byte),
                Promoted {
                    selected: v,
                    listed,
                    slow,
                    body,
                    shift: None,
                },
            );
        }
        self.s.m.terminate(slow, Term::Br(body));
        self.cur = body;
    }

    /// Only raw accesses need this word. Populate both sides of the
    /// prologue on first use, even if the access itself is in a loop.
    /// The slow path still obtains the original list and bounded shift.
    /// Neither path moves an operation on the resource.
    pub(super) fn promoted_shift(&mut self, src: &Source, load: Site, first: u8) -> Option<V> {
        if self.table_words.is_empty() || crate::emit::tuning::options() & OPT_TABLE_SHIFTS == 0 {
            return None;
        }
        let key @ (param, byte) = self.table_key(load, first)?;
        let p = *self.table_words.get(&key)?;
        if let Some(v) = p.shift {
            return Some(v);
        }
        let slot = self.x.native.layout[param].slot;
        let fast = self.host_word(RootType::Other(USER_TABLE_SHIFT), slot, byte / 4);
        let saved = self.cur;
        self.cur = p.slow;
        let slow = self.listed_shift(src, p.listed);
        self.cur = saved;
        let v = self.s.m.phi(p.body, self.s.t.i32);
        self.s
            .m
            .set_phi(v, vec![(fast, self.s.entry), (slow, p.slow)]);
        self.table_words.get_mut(&key)?.shift = Some(v);
        Some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::fits_root;

    #[test]
    fn accounts_for_cbuffer_padding_and_root_views() {
        assert!(fits_root(60, 2));
        assert!(!fits_root(61, 1));
        assert!(!fits_root(60, 3));
        assert!(fits_root(61, 0));
        assert!(!fits_root(65, 0));
    }
}
