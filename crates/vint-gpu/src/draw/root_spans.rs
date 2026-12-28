//! Root constants, in DWORDs. Only the locations are known at pipeline
//! creation. Read the title's current values on every bind.

use super::{Arg, Had, Root, RootType};
use std::ops::Range;
use std::sync::OnceLock;
use vint_shader::emit::UserData;

#[inline]
pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VINT_ROOT_SPANS").is_some_and(|s| s == "1"))
}

struct Run {
    slot: u8,
    src: usize,
    dst: usize,
    len: usize,
}

pub(crate) struct Runs {
    copies: Vec<Run>,
    tables: Vec<(u8, usize, usize)>,
    geometry: bool,
    dynamic: Vec<UserData>,
}

impl Runs {
    pub(crate) fn plan(host: &vint_shader::emit::HostShader, slots: &[u8]) -> Option<Box<Self>> {
        let geometry = host.stage != vint_shader::HwStage::Cs && crate::runtime_v9::geometry();
        if !enabled() && !geometry {
            return None;
        }
        let lists = host.root_srvs.contains(&vint_shader::emit::SLOT_TABLES);
        Self::compile(&host.user_data, geometry, if lists { slots } else { &[] }).map(Box::new)
    }

    #[cfg(test)]
    fn collect(words: &[UserData]) -> Option<Self> {
        Self::compile(words, false, &[])
    }

    fn compile(words: &[UserData], geometry: bool, slots: &[u8]) -> Option<Self> {
        // A strictly increasing destination proves that extracting the
        // copies cannot reorder overlapping writes, including host words.
        if !words.windows(2).all(|w| w[0].index < w[1].index) {
            return None;
        }
        let mut copies = Vec::new();
        let mut tables = Vec::new();
        let mut dynamic = Vec::new();
        let mut i = 0;
        while let Some(&u) = words.get(i) {
            let mut len = 1;
            if u.root == RootType::Constants {
                while let Some(v) = words.get(i + len)
                    && v.root == u.root
                    && v.slot == u.slot
                    && u.index.checked_add(len as u32) == Some(v.index)
                    && u.dword.checked_add(len as u32) == Some(v.dword)
                {
                    len += 1;
                }
            }
            if geometry && u.root == RootType::Table && let Ok(at) = slots.binary_search(&u.slot) {
                tables.push((u.slot, at, u.index as usize));
            } else if len > 1 {
                copies.push(Run {
                    slot: u.slot,
                    src: u.dword as usize,
                    dst: u.index as usize,
                    len,
                });
            } else {
                dynamic.push(u);
            }
            i += len;
        }
        (!copies.is_empty() || !tables.is_empty()).then_some(Self {
            copies, tables, dynamic, geometry,
        })
    }

    // Cache the immutable shader layout only. Table placement can change
    // after a refill, sampler omission or a new scratch chunk. Always use
    // this bind's bases. On a mismatch the ordinary loop overwrites every
    // destination touched here (strictly increasing, non-overlapping).
    pub(super) fn bind(&self, roots: &[Root], made: &[(u8,u32)], out: &mut [u32]) -> Option<&[UserData]> {
        let result = self.fill(roots, out).and_then(|rest| {
            for &(slot, at, dst) in &self.tables {
                let &(live, base) = made.get(at)?;
                if live != slot || base == u32::MAX {
                    return None;
                }
                *out.get_mut(dst)? = base;
            }
            Some(rest)
        });
        if self.geometry && crate::play_profile::active() {
            use crate::runtime_v9::{GEOMETRY_REUSED, GEOMETRY_MISSES};
            let counter = if result.is_some() { &GEOMETRY_REUSED } else { &GEOMETRY_MISSES };
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        result
    }

    /// On a missing or short parameter replay the ordinary loop, which
    /// writes every one of these constants, including the missing zeros.
    #[inline]
    pub(super) fn fill(&self, roots: &[Root], out: &mut [u32]) -> Option<&[UserData]> {
        for r in &self.copies {
            let Root::Constants(words) = roots.get(r.slot as usize)? else {
                return None;
            };
            let src = words.get(r.src..r.src + r.len)?;
            out.get_mut(r.dst..r.dst + r.len)?.copy_from_slice(src);
        }
        Some(&self.dynamic)
    }
}

impl Had {
    /// A single command covers the first through last differing DWORD,
    /// including any unchanged words between. Unknown parameters (signature
    /// changes, cuts, external writes) always receive the full block.
    #[inline]
    pub(super) fn update_constants(&mut self, values: &[u32], spans: bool) -> Option<Range<usize>> {
        if self.kind == Arg::Constants as u8 && self.words.len() == values.len() {
            if &*self.words == values {
                return None;
            }
            if spans {
                let mut start = 0;
                let mut end = values.len();
                while self.words[start] == values[start] {
                    start += 1;
                }
                while self.words[end - 1] == values[end - 1] {
                    end -= 1;
                }
                self.words[start..end].copy_from_slice(&values[start..end]);
                return Some(start..end);
            }
        }
        self.kind = Arg::Constants as u8;
        self.words.clear();
        self.words.write_at(0, values);
        Some(0..values.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::{Sent, SmallWords};

    #[test]
    fn runtime_v9_geometry_layout_revalidates_live_placements() {
        let table = UserData { root: RootType::Table, index: 2, slot: 4, dword: 0 };
        let other = UserData { root: RootType::Other(99), index: 3, ..table };
        let runs = Runs::compile(&[table,other], true, &[1,4]).unwrap();
        let mut out = [0;4];
        for base in [7,13] {
            assert_eq!(runs.bind(&[], &[(1,0),(4,base)], &mut out), Some([other].as_slice()));
            assert_eq!(out, [0,0,base,0]);
        }
        assert!(runs.bind(&[], &[(4,7)], &mut out).is_none());
        assert!(runs.bind(&[], &[(1,0),(5,7)], &mut out).is_none());
        assert!(runs.bind(&[], &[(1,0),(4,u32::MAX)], &mut out).is_none());
        assert!(Runs::compile(&[table,table], true, &[4]).is_none());
    }

    #[test]
    fn spans_follow_current_constants_and_keep_dynamic_words() {
        let word = |index, slot, dword| UserData {
            index,
            slot,
            dword,
            root: RootType::Constants,
        };
        let table = UserData {
            root: RootType::Table,
            ..word(4, 0, 0)
        };
        let words = [
            word(1, 1, 2),
            word(2, 1, 3),
            table,
            word(6, 2, 0),
            word(7, 2, 1),
        ];
        let runs = Runs::collect(&words).unwrap();
        let constants = |at, words: &[u32]| {
            let mut values = SmallWords::default();
            values.write_at(at, words);
            Root::Constants(values)
        };
        let mut roots = vec![Root::None, constants(2, &[42, 7]), Root::None];
        let mut out = [0; 8];
        assert!(runs.fill(&roots, &mut out).is_none());
        roots[2] = constants(0, &[1]);
        assert!(runs.fill(&roots, &mut out).is_none());
        for n in [1, 20] {
            roots[2] = constants(0, &[n, 8]);
            assert_eq!(runs.fill(&roots, &mut out).unwrap(), &[table]);
            assert_eq!(out, [0, 42, 7, 0, 0, 0, n, 8]);
        }
        assert!(Runs::collect(&[words[0], words[1], words[1]]).is_none());
        assert!(Runs::collect(&[word(0, 1, 0), word(1, 2, 1)]).is_none());
        assert!(Runs::collect(&[word(0, 1, 0), word(1, 1, 2)]).is_none());
    }

    #[test]
    fn changed_span_replays_the_full_parameter_across_invalidation_and_resize() {
        for compute in [false, true] {
            let mut sent = Sent::default();
            for len in [4, 16, 20, 64, 8] {
                let mut next = vec![0; len];
                let had = sent.at(compute, 3);
                assert_eq!(had.update_constants(&next, true), Some(0..len));
                let mut gpu = next.clone();
                for (a, b) in [(0, 0), (len - 1, len - 1), (1, len - 2), (0, len - 1)] {
                    next[a] += 1;
                    next[b] += 1;
                    let range = had.update_constants(&next, true).unwrap();
                    assert_eq!(range, a..b + 1);
                    gpu[range.clone()].copy_from_slice(&next[range]);
                    assert_eq!(gpu, next);
                    assert_eq!(had.update_constants(&next, true), None);
                }
                next[1] += 1;
                assert_eq!(had.update_constants(&next, false), Some(0..len));
                sent.forget(compute, 3);
                assert_eq!(
                    sent.at(compute, 3).update_constants(&next, true),
                    Some(0..len)
                );
                sent.begin(compute);
                assert_eq!(
                    sent.at(compute, 3).update_constants(&next, true),
                    Some(0..len)
                );
            }
        }
    }
}
