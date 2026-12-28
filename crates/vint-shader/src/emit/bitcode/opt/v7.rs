//! Exact i32 address and packed attribute reductions. The mesh path
//! precedes ordinary cleanup. Lighting changes are scoped to an uncached
//! companion whose root layout and ordinary translation are verified.
use super::super::{DEAD, FIXED, LOADS, REUSE};
use super::{Bin, HostShader, LightingKernel, Module, Op, V, by_hash, emit};
use std::cell::Cell;
use std::sync::OnceLock;

pub(in crate::emit::bitcode::opt) fn geometry() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VINT_V7_GEOMETRY").is_some_and(|v| v == "1"))
}

pub(in crate::emit::bitcode::opt) fn feed(f: &mut by_hash::Feed) {
    for bytes in [
        include_bytes!("v7.rs").as_slice(),
        include_bytes!("tiled/mesh_outdoor.rs").as_slice(),
    ] {
        f.list(blake3::hash(bytes).as_bytes(), |f, &b| f.u8(b));
    }
}

pub(in crate::emit::bitcode::opt) fn original() -> &'static blake3::Hash {
    static KEY: OnceLock<blake3::Hash> = OnceLock::new();
    KEY.get_or_init(|| {
        let src = include_str!("tiled/mesh_outdoor.rs");
        let nl = if src.contains("\r\n") { "\r\n" } else { "\n" };
        let old = src.replacen(" || (outdoor(hash) && super::super::placement::v7::geometry())", "", 1)
            .replacen(&"if outdoor(hash) && super::super::placement::v7::geometry() {\n        super::super::placement::v7::feed(f);\n    } else if v6(hash)".replace('\n',nl), "if v6(hash)",1)
            .replacen("super::super::placement::v7::original().as_bytes()", "blake3::hash(include_bytes!(\"mesh_outdoor.rs\")).as_bytes()",1)
            .replacen(&"if outdoor(hash) && super::super::placement::v7::geometry() {\n        rewrite(m);\n        m.v7_addresses();\n    } else if v6(hash)".replace('\n',nl),"if v6(hash)",1);
        blake3::hash(old.as_bytes())
    })
}

thread_local! {
    static TRIAL: Cell<(bool,bool)> = const { Cell::new((false,false)) };
}

impl HostShader {
    pub fn lighting_v7(
        &self,
        input: &[u8],
        probe: bool,
        addresses: bool,
        history: bool,
    ) -> Option<Vec<u8>> {
        if !emit::host_is_amd_vendor() || !(addresses || history) {
            return None;
        }
        struct Restore((bool, bool));
        impl Drop for Restore {
            fn drop(&mut self) {
                TRIAL.set(self.0);
            }
        }
        let _restore = Restore(TRIAL.replace((addresses, history)));
        if !probe {
            return self.ray_companion(input);
        }
        let mut candidate = super::lighting_kernel_placed(input, LightingKernel::Probe).ok()?;
        let dxil = std::mem::replace(&mut candidate.dxil, self.dxil.clone());
        (&candidate == self).then_some(dxil)
    }
}

// Fold adjacent constant operations without changing their other users.
// Mask bits shifted out of the result are immaterial. No floating-point
// reassociation, shift by the word width, or speculative resource access.
fn fold(inner: Bin, a: u32, outer: Bin, b: u32) -> Option<(Bin, u32)> {
    use Bin::*;
    Some(match (inner, outer) {
        (Mul, Mul) => (Mul, a.wrapping_mul(b)),
        (Mul, Shl) if b < 32 => (Mul, a << b),
        (Shl, Mul) if a < 32 => (Mul, b << a),
        (And, LShr) if b < 32 && (a >> b) == (u32::MAX >> b) => (LShr, b),
        (And, Shl) if b < 32 && (a << b) == (u32::MAX << b) => (Shl, b),
        (Or, LShr) | (Xor, LShr) if b < 32 && a >> b == 0 => (LShr, b),
        (Or, Shl) | (Xor, Shl) if b < 32 && a << b == 0 => (Shl, b),
        (And, And) => (And, a & b),
        (Or, Or) => (Or, a | b),
        (Add, Add) => (Add, a.wrapping_add(b)),
        (Sub, Sub) => (Sub, a.wrapping_add(b)),
        (Add, Sub) => (Add, a.wrapping_sub(b)),
        (Sub, Add) => (Add, b.wrapping_sub(a)),
        _ => return None,
    })
}

impl Module {
    pub(in crate::emit::bitcode::opt) fn v7_addresses(&mut self) {
        let ty = self.int(32);
        for block in 0..self.blocks.len() {
            for n in 0..self.blocks[block].body.len() {
                let i = self.blocks[block].body[n] as usize;
                if self.insts[i].ty != ty {
                    continue;
                }
                let Op::Bin(mut op, mut x, mut y) = self.insts[i].op else {
                    continue;
                };
                // Order commutative pairs identically to expose reuse
                // across independently lowered wind and attribute expressions.
                if matches!(op, Bin::Add | Bin::Mul | Bin::Or | Bin::Xor | Bin::And) && x < y {
                    std::mem::swap(&mut x, &mut y);
                }
                if let V::Inst(j) = x
                    && let Op::Bin(inner, base, a) = self.insts[j as usize].op
                    && let Some((32, a)) = self.int_k(a)
                    && let Some((32, b)) = self.int_k(y)
                    && let Some((combined, k)) = fold(inner, a as u32, op, b as u32)
                {
                    op = combined;
                    x = base;
                    y = self.i32(k);
                }
                self.insts[i].op = Op::Bin(op, x, y);
            }
        }
    }

    pub(super) fn v7_lighting(&mut self, passes: u32) {
        let (addresses, history) = TRIAL.get();
        if !addresses && !history {
            return;
        }
        if addresses {
            self.v7_addresses();
        }
        // Placement makes formerly separate neighbourhood accesses share
        // operands. Allow the normal effect-aware load pass to recheck
        // coincident reads after placement, retaining all memory barriers.
        let mask = REUSE | FIXED | if history { LOADS } else { 0 };
        if self.merge(passes & mask) && passes & DEAD != 0 {
            self.drop_dead();
        }
    }
}

#[test]
fn runtime_v7_packed_boundaries() {
    use Bin::*;
    for k in 0..32 {
        let mask = u32::MAX << k;
        assert_eq!(fold(And, mask, LShr, k), Some((LShr, k)));
        assert_eq!(fold(Or, !mask, LShr, k), Some((LShr, k)));
        assert_eq!(fold(And, mask ^ (1 << k), LShr, k), None);
        for v in [0, 1, 0x12345678, u32::MAX] {
            assert_eq!((v & mask) >> k, v >> k);
            assert_eq!((v | !mask) >> k, v >> k);
        }
    }
    assert_eq!(fold(Mul, 3, Shl, 32), None);
    assert_eq!(fold(Mul, u32::MAX, Shl, 1), Some((Mul, u32::MAX - 1)));
    assert_eq!(fold(And, u32::MAX, AShr, 1), None);
}
