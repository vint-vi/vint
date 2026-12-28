//! Private companion for CS_ApplyCombinedDeferred. Static point sampler
//! s1 and a single exposed mip on each of B[2..=4] make the implicit
//! gradients irrelevant. The GPU side must establish both facts, using
//! the immutable staged descriptors of this dispatch.

use super::{Cast, Const, DEAD, Module, Op, V, rows::Check};
use crate::emit::by_hash;
use std::cell::Cell;

const SHADER: u64 = 0x5772_4872_8544_d74b;
thread_local! {
    static REQUEST: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Translate one private variant. Never cache it as an ordinary shader.
/// The caller must verify the pinned root, sampler and single-mip views.
pub fn with_deferred_level<R>(translate: impl FnOnce() -> R) -> Option<R> {
    if REQUEST.get().is_some() {
        return None;
    }
    struct Scope;
    impl Drop for Scope {
        fn drop(&mut self) {
            REQUEST.set(None);
        }
    }
    let _scope = Scope;
    REQUEST.set(Some(false));
    let result = translate();
    (REQUEST.get() == Some(true)).then_some(result)
}

impl Check<'_> {
    fn deferred_slot(&self, args: &[V]) -> Option<usize> {
        let &[
            opcode,
            handle,
            sampler,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            _,
            V::Const(clamp),
        ] = args
        else {
            return None;
        };
        if self.k(opcode)? != 63 || !matches!(self.0.consts[clamp as usize].1, Const::Undef) {
            return None;
        }
        self.root(sampler, &[14, 0], 1, 0, 3)?;
        let raw = self.annotated(handle, &[2, 1033])?;
        let &[idx, kind, vary] = self.call(raw, "dx.op.createHandleFromHeap", 218)? else {
            return None;
        };
        if self.0.int_k(kind)? != (1, 0) || self.0.int_k(vary)? != (1, 0) {
            return None;
        }
        let (word, limit) = self.min(idx)?;
        if limit != 999_999 {
            return None;
        }
        let &Op::Cast(Cast::Bitcast, wave) = self.op(word)? else {
            return None;
        };
        let &[value] = self.call(wave, "dx.op.waveReadLaneFirst.f32", 118)? else {
            return None;
        };
        match self
            .table_word(value, 1, 24)
            .or_else(|| self.table_word(value, 1, 32))?
        {
            (1, 64) => Some(0),
            (1, 96) => Some(1),
            (1, 128) => Some(2),
            _ => None,
        }
    }

    fn deferred_plan(&self) -> Option<(u32, Vec<u32>)> {
        let mut level = None;
        let mut sites = Vec::new();
        let mut counts = [0; 3];
        for &i in self.0.blocks.iter().flat_map(|b| &b.body) {
            let Op::Call(f, args) = &self.0.insts[i as usize].op else {
                continue;
            };
            match self.0.funcs[*f as usize].name.as_str() {
                "dx.op.sampleLevel.f32" if args.len() == 11 && self.k(args[0])? == 62 => {
                    level = Some(*f)
                }
                "dx.op.sampleGrad.f32" => {
                    counts[self.deferred_slot(args)?] += 1;
                    sites.push(i);
                }
                _ => {}
            }
        }
        (counts == [14, 14, 14]).then_some((level?, sites))
    }
}

impl Module {
    pub(in crate::emit) fn deferred_level(&mut self, passes: u32) {
        if REQUEST.get() != Some(false) || by_hash::current_hash() != SHADER || passes & DEAD == 0 {
            return;
        }
        let Some((level, sites)) = Check(self).deferred_plan() else {
            return;
        };
        let code = self.i32(62);
        let lod = self.f32(0);
        for i in sites {
            let Op::Call(f, args) = &mut self.insts[i as usize].op else {
                unreachable!()
            };
            // Preserve resource, sampler, UV, offset and execution mask.
            *f = level;
            args[0] = code;
            args.truncate(10);
            args.push(lod);
        }
        self.optimise(DEAD);
        REQUEST.set(Some(true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{
        bitcode::{Attr, Bin, Term},
        shader::{SLOT_TABLES, Shader},
    };

    // Small IR fixture with the same table address chain as the pinned CS.
    // A side-effecting sink keeps every sample live through DEAD.
    fn fixture(change: &str) -> Module {
        let mut s = Shader::new(false);
        let b = s.entry;
        let z = s.m.i32(0);
        let one = s.m.i32(1);
        let two = s.m.i32(2);
        let five = s.m.i32(5);
        let no = s.m.bool(false);
        let cbv = s.m.i8(2);
        let bind = s.m.aggregate(s.t.bind, &[z, z, z, cbv]);
        let root = s.op(
            b,
            "createHandleFromBinding",
            Attr::ReadNone,
            s.t.handle,
            217,
            &[bind, z, no],
        );
        let cb = s.annotate(b, root, 13, 32);
        let row = s.op(
            b,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            s.t.cbuf_ret,
            59,
            &[cb, one],
        );
        let base = s.m.extract(b, row, u32::from(change != "table"));
        let lists = s.root_srv_handle(SLOT_TABLES);
        let sampler = s.sampler_handle(b, u32::from(change != "sampler"));
        let uv = s.m.f32(0.375f32.to_bits());
        let u = s.m.undef(s.t.f32);
        let unused = s.m.undef(s.t.i32);
        let dx = s.op(
            b,
            "waveReadLaneAt.f32",
            Attr::NoUnwind,
            s.t.f32,
            117,
            &[uv, one],
        );
        for offset in [64, 96, 128] {
            let last = offset == 128;
            let bytes = s.m.i32(if last && change == "entry" {
                160
            } else {
                offset
            });
            let sum = s.m.bin(b, Bin::Add, base, bytes);
            let index = s.m.bin(b, Bin::LShr, sum, five);
            let at = s.m.bin(b, Bin::Shl, index, two);
            let args = [lists, at, unused, s.m.i8(1), s.m.i32(4)];
            let load = s.op(
                b,
                "rawBufferLoad.f32",
                Attr::ReadOnly,
                s.t.res_ret,
                139,
                &args,
            );
            let word = s.m.extract(b, load, 0);
            let first = s.op(
                b,
                "waveReadLaneFirst.f32",
                Attr::NoUnwind,
                s.t.f32,
                118,
                &[word],
            );
            let slot = s.m.cast(b, Cast::Bitcast, first, s.t.i32);
            let limit = s.m.i32(if last && change == "limit" {
                4095
            } else {
                999_999
            });
            let slot = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[slot, limit]);
            let varying = s.m.bool(last && change == "varying");
            let h = s.op(
                b,
                "createHandleFromHeap",
                Attr::ReadNone,
                s.t.handle,
                218,
                &[slot, no, varying],
            );
            let h = s.annotate(b, h, 2, 1033);
            let args = [h, sampler, uv, uv, u, u, one, z, unused, uv];
            if !last && change != "no level" {
                s.op(b, "sampleLevel.f32", Attr::ReadOnly, s.t.res_ret, 62, &args);
            }
            let mut args = args[..9].to_vec();
            let clamp = if last && change == "clamp" { uv } else { u };
            args.extend([dx, dx, u, dx, dx, u, clamp]);
            let count = if last && change == "missing" { 13 } else { 14 };
            for _ in 0..count {
                let sample = s.op(b, "sampleGrad.f32", Attr::ReadOnly, s.t.res_ret, 63, &args);
                s.op(b, "testSink", Attr::NoUnwind, s.t.i32, 0, &[sample]);
            }
        }
        s.m.terminate(b, Term::Ret);
        s.m
    }

    #[test]
    fn deferred_rewrites_all_sites_preserving_their_handles_uvs_and_offsets() {
        let mut m = fixture("");
        let (_, sites) = Check(&m).deferred_plan().unwrap();
        assert_eq!(sites.len(), 42);
        let expected = sites
            .iter()
            .map(|&i| {
                let Op::Call(_, args) = &m.insts[i as usize].op else {
                    panic!()
                };
                (i, args[1..10].to_vec())
            })
            .collect::<Vec<_>>();
        assert!(with_deferred_level(|| m.deferred_level(DEAD)).is_none());
        let _hash = by_hash::enter_hash(SHADER);
        m.deferred_level(DEAD);
        assert!(Check(&m).deferred_plan().is_some());
        assert!(with_deferred_level(|| m.deferred_level(0)).is_none());
        assert!(with_deferred_level(|| m.deferred_level(DEAD)).is_some());
        let zero = m.f32(0);
        for (i, prefix) in expected {
            assert!(m.blocks.iter().any(|b| b.body.contains(&i)));
            let Op::Call(f, args) = &m.insts[i as usize].op else {
                panic!()
            };
            assert_eq!(m.funcs[*f as usize].name, "dx.op.sampleLevel.f32");
            assert_eq!(Check(&m).k(args[0]), Some(62));
            assert_eq!(args[1..10], prefix);
            assert_eq!(&args[10..], &[zero]);
        }
        assert!(!m.blocks.iter().flat_map(|b| &b.body).any(|&i|
            matches!(m.insts[i as usize].op, Op::Call(f, _) if m.funcs[f as usize].name == "dx.op.waveReadLaneAt.f32")
        ));
    }

    #[test]
    fn deferred_rejects_unproven_sites_before_any_rewrite() {
        let _hash = by_hash::enter_hash(SHADER);
        for case in [
            "table", "entry", "sampler", "limit", "varying", "missing", "clamp", "no level",
        ] {
            let mut m = fixture(case);
            let before = m.insts.len();
            assert!(
                with_deferred_level(|| m.deferred_level(DEAD)).is_none(),
                "{case}"
            );
            assert_eq!(m.insts.len(), before, "{case}");
        }
    }

    #[test]
    fn only_a_completed_translation_consumes_a_private_request() {
        assert!(
            with_deferred_level(|| {
                assert!(with_deferred_level(|| ()).is_none());
            })
            .is_none()
        );
        assert_eq!(REQUEST.get(), None);
        assert_eq!(
            with_deferred_level(|| {
                REQUEST.set(Some(true));
                42
            }),
            Some(42)
        );
        assert_eq!(REQUEST.get(), None);
    }
}
