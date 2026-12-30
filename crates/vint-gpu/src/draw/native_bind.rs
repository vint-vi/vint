//! Prepare compute root-word sources without retaining any live bindings.
use super::{Root, RootType};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use vint_shader::emit::{USER_GROUP_BASE, USER_MEMORY_BASE, UserData};

static FILLED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static CHECKED: AtomicU64 = AtomicU64::new(0);
static DIFFERENT: AtomicU64 = AtomicU64::new(0);

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) && *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_BIND").is_some_and(|s| s == "1"))
}

pub(crate) fn report() {
    if enabled() || crate::native_pass::audit() {
        tracing::info!(
            filled = FILLED.load(Relaxed),
            live_fallback = REFUSED.load(Relaxed),
            compared = CHECKED.load(Relaxed),
            mismatches = DIFFERENT.load(Relaxed),
            "native compute root blocks (eligible layouts)"
        );
    }
}

struct CopyRun {
    slot: u8,
    src: usize,
    dst: usize,
    len: usize,
}

/// Only offsets into the current bind survive pipeline preparation. In
/// particular, a refill at an unchanged descriptor handle must still flow
/// through stage_lists and use that bind's current placement.
pub(crate) struct Layout {
    tables: Vec<(u8, u8, u8)>, // slot, position in made, destination
    constants: Vec<CopyRun>,
    memory: Option<usize>,
    len: usize,
}

impl Layout {
    pub(crate) fn plan(host: &vint_shader::emit::HostShader, slots: &[u8]) -> Option<Box<Self>> {
        if host.stage != vint_shader::HwStage::Cs
            || !(enabled() || crate::native_pass::audit())
            || !host.root_srvs.contains(&vint_shader::emit::SLOT_TABLES)
        {
            return None;
        }
        Self::compile(&host.user_data, slots).map(Box::new)
    }

    fn compile(words: &[UserData], slots: &[u8]) -> Option<Self> {
        let mut layout = Self {
            tables: Vec::new(),
            constants: Vec::new(),
            memory: None,
            len: 0,
        };
        for w in words {
            let dst = w.index as usize;
            if dst < layout.len || dst >= 32 {
                return None;
            }
            layout.len = dst + 1;
            match w.root {
                RootType::Table => {
                    let at = slots.binary_search(&w.slot).ok()?;
                    layout.tables.push((w.slot, at as u8, dst as u8));
                }
                RootType::Constants => {
                    let src = w.dword as usize;
                    if let Some(last) = layout.constants.last_mut()
                        && last.slot == w.slot
                        && last.src + last.len == src
                        && last.dst + last.len == dst
                    {
                        last.len += 1;
                    } else {
                        layout.constants.push(CopyRun {
                            slot: w.slot,
                            src,
                            dst,
                            len: 1,
                        });
                    }
                }
                RootType::Other(USER_MEMORY_BASE) if layout.memory.is_none() => {
                    layout.memory = Some(dst)
                }
                // The zero-initialised base is patched by the split dispatch itself.
                RootType::Other(USER_GROUP_BASE) => (),
                _ => return None,
            }
        }
        (!layout.tables.is_empty()).then_some(layout)
    }

    /// All sources must be valid before any output is written. Missing
    /// tables can shift every subsequent position, including sampler tables.
    fn fill(&self, roots: &[Root], made: &[(u8, u32)], memory: u32, out: &mut [u32]) -> bool {
        if self.len > out.len() {
            return false;
        }
        for &(slot, at, _) in &self.tables {
            let Some(&(live, base)) = made.get(at as usize) else {
                return false;
            };
            if live != slot || base == u32::MAX {
                return false;
            }
        }
        for r in &self.constants {
            let Some(Root::Constants(c)) = roots.get(r.slot as usize) else {
                return false;
            };
            if c.len() < r.src + r.len {
                return false;
            }
        }
        for &(.., at, dst) in &self.tables {
            out[dst as usize] = made[at as usize].1;
        }
        for r in &self.constants {
            let Root::Constants(c) = &roots[r.slot as usize] else {
                unreachable!()
            };
            out[r.dst..r.dst + r.len].copy_from_slice(&c[r.src..r.src + r.len]);
        }
        if let Some(i) = self.memory {
            out[i] = memory;
        }
        true
    }

    pub(super) fn apply(
        &self,
        roots: &[Root],
        made: &[(u8, u32)],
        memory: u32,
        out: &mut [u32],
    ) -> bool {
        let ok = self.fill(roots, made, memory, out);
        if ok { &FILLED } else { &REFUSED }.fetch_add(1, Relaxed);
        ok
    }

    /// Diagnostics always send the ordinary result. Check every eligible
    /// block on the same live inputs without a second resource preparation.
    pub(super) fn compare(
        &self,
        roots: &[Root],
        made: &[(u8, u32)],
        memory: u32,
        reference: &[u32],
        shader: &str,
    ) {
        let mut words = [0; 32];
        let Some(out) = words.get_mut(..reference.len()) else {
            return;
        };
        if !self.fill(roots, made, memory, out) {
            REFUSED.fetch_add(1, Relaxed);
            return;
        }
        CHECKED.fetch_add(1, Relaxed);
        if out != reference && DIFFERENT.fetch_add(1, Relaxed) == 0 {
            tracing::warn!(
                shader,
                "native compute binding mismatch, ordinary values retained"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draw::SmallWords;

    fn word(index: u32, slot: u8, root: RootType, dword: u32) -> UserData {
        UserData {
            index,
            slot,
            root,
            dword,
        }
    }

    #[test]
    fn native_bind_matches_general() {
        let words = [
            word(0, 1, RootType::Constants, 2),
            word(1, 1, RootType::Constants, 3),
            word(3, 6, RootType::Table, 0),
            word(4, 2, RootType::Table, 0),
            word(6, 0, RootType::Other(USER_MEMORY_BASE), 0),
            word(7, 0, RootType::Other(USER_GROUP_BASE), 0),
        ];
        let layout = Layout::compile(&words, &[2, 6]).unwrap();
        for i in [0, 1, 15] {
            let mut block = SmallWords::default();
            block.write_at(2, &[42, i]);
            let roots = [Root::None, Root::Constants(block)];
            let made = [(2, i * 8), (6, 1024 + i * 8)];
            let mut out = [0; 8];
            assert!(layout.fill(&roots, &made, 9 + i, &mut out));
            assert_eq!(out, [42, i, 0, 1024 + i * 8, i * 8, 0, 9 + i, 0]);
            for bad in [&made[..1], &[(2, 3), (7, 4)], &[(2, 3), (6, u32::MAX)]] {
                let mut untouched = [0; 8];
                assert!(!layout.fill(&roots, bad, 0, &mut untouched));
                assert_eq!(untouched, [0; 8]);
            }
            assert!(!layout.fill(&roots[..1], &made, 0, &mut [0; 8]));
            assert!(!layout.fill(&roots, &made, 0, &mut [0; 4]));
        }
        assert!(Layout::compile(&words, &[2]).is_none());
        assert!(Layout::compile(&[words[2], words[2]], &[6]).is_none());
        assert!(
            Layout::compile(
                &[
                    words[2],
                    word(
                        5,
                        1,
                        RootType::Other(vint_shader::emit::USER_TABLE_ACTIVE),
                        0
                    )
                ],
                &[6]
            )
            .is_none()
        );
    }

    #[test]
    fn native_bind_rechecks_refilled_tables_and_short_parameters_before_writing() {
        // Both blur directions share this shape. The placements can
        // change without a change in either title table handle.
        let words = [
            word(4, 0, RootType::Table, 0),
            word(5, 1, RootType::Table, 0),
            word(6, 2, RootType::Constants, 0),
        ];
        let layout = Layout::compile(&words, &[0, 1]).unwrap();
        let mut roots = [Root::Table(32), Root::Table(64), Root::None];
        for (level, made) in [
            (0, [(0, 32), (1, 128)]),
            (4, [(0, 320), (1, 64)]),
            (2, [(0, 0), (1, 32)]),
        ] {
            let mut block = SmallWords::default();
            block.write_at(0, &[level]);
            roots[2] = Root::Constants(block);
            let mut expected = [0; 8];
            for w in words {
                expected[w.index as usize] = match (&roots[w.slot as usize], w.root) {
                    (Root::Table(_), RootType::Table) => {
                        made.iter().find(|&&(slot, _)| slot == w.slot).unwrap().1
                    }
                    (Root::Constants(c), RootType::Constants) => c[w.dword as usize],
                    _ => panic!("invalid reference input"),
                };
            }
            let mut out = [0; 8];
            assert!(layout.fill(&roots, &made, 0, &mut out));
            assert_eq!(out, expected);
            assert!(!layout.fill(&roots, &[made[1], made[0]], 0, &mut out));
            for missing in [Root::Constants(SmallWords::default()), Root::Table(128)] {
                roots[2] = missing;
                let mut untouched = [42; 8];
                assert!(!layout.fill(&roots, &made, 0, &mut untouched));
                assert_eq!(untouched, [42; 8]);
            }
        }
        assert!(Layout::compile(&[word(32, 0, RootType::Table, 0)], &[0]).is_none());
    }
}
