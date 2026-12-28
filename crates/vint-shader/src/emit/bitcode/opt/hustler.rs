//! AMD per-program optimization profiles. Adapted from Macko Hustler AMD
//! beta-8 (651340dc), crates/larp-shader/src/emit/{by_hash,bitcode/opt}.rs,
//! GPL-3.0-or-later, with the profile table from frizzynero's Whiskey.
//!
//! Keep VINT's alias proof, precise floating point and resource contracts.
//! The selector never opts unlisted programs into an automatic heuristic.
//! Explicit Standard and NoHoist are the ordinary VINT policy. VINT does
//! not speculatively hoist descriptor or memory reads in its base pass.

use super::{Bin, DEAD, Effect, FIXED, InstSet, LOADS, Module, Op, REUSE, V};
use crate::emit::{self, by_hash};
use std::sync::OnceLock;

mod loads;
mod motion;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum Profile {
    Standard,
    NoHoist,
    NoHoistWide,
    NoFixed,
    WideLoads,
    LoopOnlyDescWide,
    RematOnly,
    BalancedRemat,
    BalancedRematWide,
    BalancedSinkRemat,
    Aggressive,
    AggressiveRemat,
    AggressiveSinkRemat,
    AggressiveSinkRematWide,
}
use Profile::*;

const PROGRAMS: &[(u64, Profile)] = include!("hustler/programs.rs");

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Scope {
    #[default]
    Global,
    FixedLocal,
    PressureLocal,
    BlockLocal,
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
struct Policy {
    scope: Scope,
    wide: bool,
    remat: bool,
    sink: bool,
    loop_descriptors: bool,
}

fn policy(hash: u64, amd: bool, enabled: bool) -> Option<(Profile, Policy)> {
    if !enabled || !amd {
        return None;
    }
    let p = PROGRAMS[PROGRAMS.binary_search_by_key(&hash, |pair| pair.0).ok()?].1;
    let mut scope = match p {
        Standard | NoHoist => return None,
        NoFixed => Scope::FixedLocal,
        BalancedRemat | BalancedRematWide | BalancedSinkRemat => Scope::PressureLocal,
        Aggressive | AggressiveRemat | AggressiveSinkRemat | AggressiveSinkRematWide => {
            Scope::BlockLocal
        }
        _ => Scope::Global,
    };
    // The checker and tiled material companions match the optimized IR to
    // prove their host slot and offset maps. Keep the original value numbers
    // until those checks finish. Late rematerialization still shortens the
    // lifetime of shared expressions on both routes.
    if matches!(
        hash,
        0x5cf0_0dc3_9042_edaf
            | 0x48e7_4d16_cbfa_45e3
            | 0xa944_b2f7_3276_0372
            | 0x1cd9_bc63_4417_a981
    ) {
        scope = Scope::Global;
    }
    let wide = matches!(
        p,
        WideLoads | NoHoistWide | LoopOnlyDescWide | BalancedRematWide | AggressiveSinkRematWide
    );
    let sink = matches!(
        p,
        BalancedSinkRemat | AggressiveSinkRemat | AggressiveSinkRematWide
    );
    let remat = sink
        || matches!(
            p,
            RematOnly | BalancedRemat | BalancedRematWide | AggressiveRemat
        );
    Some((
        p,
        Policy {
            scope,
            wide,
            remat,
            sink,
            loop_descriptors: p == LoopOnlyDescWide,
        },
    ))
}

fn selected(hash: u64) -> Option<(Profile, Policy)> {
    static ON: OnceLock<bool> = OnceLock::new();
    let enabled = *ON.get_or_init(|| std::env::var("VINT_HUSTLER_PROFILES").as_deref() == Ok("1"));
    if !enabled || emit::shader_opt() & (DEAD | REUSE) != DEAD | REUSE {
        return None;
    }
    policy(hash, emit::host_is_amd_vendor(), enabled)
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    let Some((profile, _)) = selected(hash) else {
        return false;
    };
    f.u64(0x4855_5354_4c45_5201);
    f.u8(profile as u8);
    for source in [
        include_bytes!("hustler.rs").as_slice(),
        include_bytes!("hustler/motion.rs").as_slice(),
        include_bytes!("hustler/loads.rs").as_slice(),
    ] {
        f.list(blake3::hash(source).as_bytes(), |f, &b| f.u8(b));
    }
    true
}

// Value numbering retains VINT's dominance, heap-index and side-effect
// checks. Only the lifetime of the table used to find a hit changes.
#[derive(Default)]
pub(super) struct Scoped {
    scope: Scope,
    block: Option<usize>,
    values: InstSet,
    undo: Vec<(u64, u32)>,
}

type Tables<'a> = (&'a mut InstSet, &'a mut Vec<(u64, u32)>);

impl Scoped {
    pub(super) fn current() -> Self {
        Self {
            scope: selected(by_hash::current_hash()).map_or(Scope::Global, |(_, p)| p.scope),
            ..Self::default()
        }
    }

    #[inline]
    pub(super) fn table<'a>(
        &'a mut self,
        m: &Module,
        block: usize,
        i: u32,
        class: Effect,
        global: &'a mut InstSet,
        undo: &'a mut Vec<(u64, u32)>,
    ) -> Tables<'a> {
        if self.scope == Scope::Global || !self.scope.local(m, i, class) {
            return (global, undo);
        }
        if self.block != Some(block) {
            self.block = Some(block);
            self.values.clear();
            self.undo.clear();
        }
        (&mut self.values, &mut self.undo)
    }
}

impl Scope {
    fn local(self, m: &Module, i: u32, class: Effect) -> bool {
        if self == Scope::BlockLocal || class == Effect::Reads {
            return true;
        }
        let pressure = self == Scope::PressureLocal;
        let local_call = |f: u32| match m.funcs[f as usize].name.as_str() {
            "dx.op.createHandleFromHeap" | "dx.op.annotateHandle" => pressure,
            "dx.op.cbufferLoadLegacy.i32" | "dx.op.rawBufferLoad.f32" | "dx.op.bufferLoad.f32" => {
                true
            }
            _ => false,
        };
        match m.insts[i as usize].op {
            Op::Call(f, _) => local_call(f),
            Op::Extract(V::Inst(src), _) => {
                matches!(m.insts[src as usize].op, Op::Call(f, _) if local_call(f))
            }
            Op::Bin(
                Bin::Add
                | Bin::Sub
                | Bin::Or
                | Bin::And
                | Bin::Xor
                | Bin::Shl
                | Bin::LShr
                | Bin::AShr,
                a,
                b,
            ) => pressure && (m.int_k(a).is_some() || m.int_k(b).is_some()),
            _ => false,
        }
    }
}

impl Module {
    pub(crate) fn hustler_profile(&mut self, passes: u32) {
        let Some((_, policy)) = selected(by_hash::current_hash()) else {
            return;
        };
        if passes & (DEAD | REUSE) != DEAD | REUSE || self.blocks.is_empty() {
            return;
        }
        if policy.wide && passes & LOADS != 0 {
            loads::coalesce(self);
        }
        if policy.loop_descriptors && passes & FIXED != 0 {
            motion::loop_descriptors(self);
        }
        if policy.remat {
            motion::rematerialize(self, policy.sink);
        }
    }
}
