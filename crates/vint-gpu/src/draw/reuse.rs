//! Short path for a table which could be read directly without touching a
//! single entry. Every other case still goes through the full list builder.
use super::{Built, Counts, Reads};
use crate::tablefill::{self, N};
use std::sync::OnceLock;

static REUSED: crate::prof::Counter = crate::prof::Counter::new();

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var_os("VINT_TABLE_REUSE").is_some_and(|s| s == "1");
        if on {
            tracing::info!("Vint ready descriptor table reuse enabled");
        }
        on
    })
}

pub(super) fn take_reused() -> u64 {
    REUSED.take()
}

impl Built {
    /// Identity shared with the full path. set_table invalidates made on
    /// every new transient fill. Persistent entries have a write sequence.
    #[inline]
    pub(super) fn stands(&self, part: u64, list: u64, live: u64, heap: usize, writes: u64) -> bool {
        self.made
            && self.part == part
            && self.list == list
            && self.live == live
            && self.heap == heap
            && self.writes == writes
    }

    #[inline]
    pub(super) fn direct(
        &self,
        now: Counts,
        reads: Reads<'_>,
        reach: usize,
        slot_views: bool,
    ) -> bool {
        // A changed count can require new reads even if nothing was owed
        // at the prior bind. Never reuse the temporary state of a rebuild.
        if self.counts != now
            || reach > self.words.len()
            || !self.found.is_empty()
            || (slot_views && !self.bytes_bits.is_empty())
        {
            return false;
        }
        if self.owed != 0 {
            if self
                .owing
                .iter()
                .zip(reads.bits)
                .any(|(owe, named)| owe & named != 0)
            {
                return false;
            }
            for &k in reads.picks {
                if self
                    .owing
                    .get(k as usize / 64)
                    .is_some_and(|&word| word & (1 << (k % 64)) != 0)
                {
                    return false;
                }
            }
        }
        true
    }

    pub(super) fn note_direct(&self) {
        tablefill::add(N::Found, 1);
        if self.owed == 0 {
            tablefill::add(N::Skipped, 1);
        }
        REUSED.add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::ResourceType;

    fn made() -> Built {
        Built {
            made: true,
            part: 11,
            list: 32,
            live: 41,
            heap: 19,
            writes: 13,
            words: vec![0; 160],
            ..Built::default()
        }
    }

    #[test]
    fn table_reuse_requires_current_identity_and_readiness() {
        let mut b = made();
        assert!(b.stands(11, 32, 41, 19, 13));
        assert!(!b.stands(12, 32, 41, 19, 13));
        assert!(!b.stands(11, 33, 41, 19, 13));
        assert!(!b.stands(11, 32, 42, 19, 13));
        assert!(!b.stands(11, 32, 41, 20, 13));
        assert!(!b.stands(11, 32, 41, 19, 14));
        b.made = false;
        assert!(!b.stands(11, 32, 41, 19, 13));
        b.made = true;
        let r = Reads {
            named: &[],
            bits: &[],
            picks: &[],
        };
        assert!(b.direct(b.counts, r, 160, true));
        assert!(!b.direct(b.counts, r, 161, false));
        for c in [
            Counts {
                moved: 1,
                ..b.counts
            },
            Counts {
                buffers: 1,
                ..b.counts
            },
            Counts {
                textures: 1,
                ..b.counts
            },
            Counts {
                objects: 1,
                ..b.counts
            },
        ] {
            assert!(!b.direct(c, r, 0, false));
        }
        b.found.push(1);
        assert!(!b.direct(b.counts, r, 0, false));
        b.found.clear();
        b.bytes_bits.push(42);
        assert!(!b.direct(b.counts, r, 0, true));
        assert!(b.direct(b.counts, r, 0, false));
    }

    #[test]
    fn table_reuse_agrees_with_per_entry_walk_for_named_and_selected_bits() {
        let mut b = made();
        let mut seed = 23u32;
        for _ in 0..1024 {
            let mut next = || {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed
            };
            let mut names = vec![None; 160];
            let mut bits = [0u64; 3];
            let mut picks = Vec::new();
            b.owing = vec![0; 3];
            b.owed = 0;
            for i in 0..160 {
                if next() >> 28 == 0 {
                    names[i] = Some(ResourceType::Srv);
                    bits[i / 64] |= 1 << (i % 64);
                }
                if next() >> 28 == 0 {
                    picks.push(i as u32);
                }
                if next() >> 28 == 0 {
                    b.owing[i / 64] |= 1 << (i % 64);
                    b.owed += 1;
                }
            }
            let r = Reads {
                named: &names,
                bits: &bits,
                picks: &picks,
            };
            let paid = (0..160).all(|i| b.owing[i / 64] & (1 << (i % 64)) == 0 || !r.has(i as u32));
            assert_eq!(b.direct(b.counts, r, 160, false), paid);
        }
    }
}
