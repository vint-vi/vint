//! Prove individual legacy multiply zero checks redundant on selected
//! translations. No finite-data assumption for an input, load or bitcast.
//! Keep the product and all its uses as emitted. In particular, never
//! introduce a fused multiply-add or infer that a zero's sign is unused.

use super::{
    Bin, Cast, DEAD, FOLD, Module, Op, REUSE, Term, TypeDef, V, for_each_operand, map_operands,
    pred, resolve,
};
use crate::emit::{self, by_hash, lower};
use std::sync::OnceLock;

#[cfg(any(test, feature = "product-probe"))]
#[path = "products_probe.rs"]
mod probe;
#[cfg(feature = "product-probe")]
pub use probe::products_probe;

const TARGETS: [u64; 8] = [
    0x5cf0_0dc3_9042_edaf,
    0x6608_1415_3af4_3185,
    0x48e7_4d16_cbfa_45e3,
    0x21e7_1a82_55a2_3fba,
    0xe3bc_c531_6b65_b7b0,
    0xa944_b2f7_3276_0372,
    0x1702_071f_810b_ed34,
    0x1cd9_bc63_4417_a981,
];
const REQUIRED: u32 = DEAD | FOLD | REUSE;

fn enabled(value: &str, passes: u32, amd: bool, rdna: bool) -> bool {
    value == "1"
        && passes & REQUIRED == REQUIRED
        && passes & (emit::OPT_PLAIN_LEGACY_MUL | emit::OPT_SCRUBBED_LEGACY_MUL) == 0
        && amd
        && rdna
}

fn selected(hash: u64) -> bool {
    if !cfg!(test) || !TARGETS.contains(&hash) {
        return false;
    }
    static ON: OnceLock<String> = OnceLock::new();
    enabled(
        ON.get_or_init(|| std::env::var("VINT_NATIVE_PRODUCTS").unwrap_or_default()),
        emit::shader_opt(),
        emit::host_is_amd_vendor(),
        lower::tiled_rdna(),
    )
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(17);
    f.list(
        blake3::hash(include_bytes!("products.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

// Each set bit is an independent guarantee. NONZERO also permits infinities
// and NaNs, neither of which can satisfy an ordered comparison with zero.
// POSITIVE_SIGN applies to the sign bit, including on a zero.
const NONZERO: u8 = 1;
const FINITE: u8 = 2;
const POSITIVE_SIGN: u8 = 4;
const NO_SUBNORMAL: u8 = 8;
const INTEGER32: u8 = 16;
const EXP: u32 = 0x7f80_0000;
const SIGN: u32 = 0x8000_0000;

fn literal(bits: u32) -> u8 {
    let mut facts = 0;
    if bits & EXP != 0 {
        facts |= NONZERO | NO_SUBNORMAL;
    } else if bits & !SIGN == 0 {
        facts |= NO_SUBNORMAL;
    }
    if bits & EXP != EXP {
        facts |= FINITE;
    }
    if bits & SIGN == 0 {
        facts |= POSITIVE_SIGN;
    }
    facts
}

fn op(m: &Module, v: V) -> Option<&Op> {
    let V::Inst(i) = v else { return None };
    Some(&m.insts[i as usize].op)
}

// Cross a bitcast only where the original integer itself constrains
// the f32 representation. A single known-set exponent bit suffices for
// NONZERO, even when the remaining bits are arbitrary.
fn bits(m: &Module, v: V, depth: u8) -> u8 {
    if let Some(k) = m.int_value(v) {
        return literal(k as u32);
    }
    if depth == 0 {
        return 0;
    }
    match op(m, v) {
        Some(&Op::Select(_, x, y)) => bits(m, x, depth - 1) & bits(m, y, depth - 1),
        Some(&Op::Bin(kind @ (Bin::Or | Bin::And), x, y)) => {
            let Some(k) = m.int_value(x).or_else(|| m.int_value(y)) else {
                return 0;
            };
            let k = k as u32;
            if kind == Bin::Or {
                if k & EXP != 0 {
                    NONZERO | NO_SUBNORMAL
                } else {
                    0
                }
            } else {
                let finite = if k & EXP != EXP { FINITE } else { 0 };
                finite | if k & SIGN == 0 { POSITIVE_SIGN } else { 0 }
            }
        }
        _ => 0,
    }
}

fn facts(m: &Module, v: V, memo: &mut [Option<u8>], depth: u8) -> u8 {
    if let Some(k) = m.float_bits(v) {
        return literal(k);
    }
    let V::Inst(i) = v else { return 0 };
    if depth == 0 {
        return 0;
    }
    if let Some(result) = memo[i as usize] {
        return result;
    }
    // A back edge can only weaken a proof. Never infer a fact about an
    // induction variable from its initial value alone.
    memo[i as usize] = Some(0);
    let mut next = |x| facts(m, x, memo, depth - 1);
    let result = match &m.insts[i as usize].op {
        Op::Cast(c @ (Cast::UiToFp | Cast::SiToFp), x)
            if matches!(m.types[m.type_of(*x).0 as usize], TypeDef::Int(1..=32)) =>
        {
            FINITE | NO_SUBNORMAL | INTEGER32 | if *c == Cast::UiToFp { POSITIVE_SIGN } else { 0 }
        }
        Op::Cast(Cast::Bitcast, x)
            if matches!(m.types[m.type_of(*x).0 as usize], TypeDef::Int(32)) =>
        {
            bits(m, *x, 5)
        }
        Op::Select(_, x, y) => next(*x) & next(*y),
        Op::Phi(edges) if !edges.is_empty() => edges.iter().fold(u8::MAX, |a, &(x, _)| a & next(x)),
        // A nonzero converted integer has magnitude in [1, 2^32].
        // Its reciprocal is normal and well away from underflow. A zero
        // denominator gives infinity, *not* a finite factor.
        Op::Bin(Bin::SDiv, x, y)
            if m.float_bits(*x) == Some(1f32.to_bits()) && next(*y) & INTEGER32 != 0 =>
        {
            NONZERO | NO_SUBNORMAL
        }
        Op::Call(f, args) => match (m.funcs[*f as usize].name.as_str(), args.as_slice()) {
            ("dx.op.unary.f32", [code, x]) if m.int_value(*code) == Some(6) => {
                next(*x) | POSITIVE_SIGN
            }
            ("dx.op.legacyF16ToF32", [code, _]) if m.int_value(*code) == Some(131) => NO_SUBNORMAL,
            ("dx.op.binary.f32", [code, x, y]) => {
                let clamps = |v| {
                    m.float_bits(v).is_some_and(|k| {
                        let c = f32::from_bits(k);
                        c.is_normal() && m.int_value(*code) == Some(if c > 0.0 { 35 } else { 36 })
                    })
                };
                // FMax with a positive normal or FMin with a negative
                // normal selects a nonzero number, including for NaN input.
                if clamps(*x) || clamps(*y) {
                    NONZERO | NO_SUBNORMAL
                } else {
                    0
                }
            }
            _ => 0,
        },
        _ => 0,
    };
    memo[i as usize] = Some(result);
    result
}

// The checked factor either cannot compare equal to zero, or it can
// only be +0 there and the other factor has a finite, clear sign.
// Exclude subnormals on the checked side rather than require identical
// flushing by comparison and multiplication.
fn redundant(checked: u8, other: u8) -> bool {
    checked & NONZERO != 0
        || (checked & (NO_SUBNORMAL | POSITIVE_SIGN) == NO_SUBNORMAL | POSITIVE_SIGN
            && other & (FINITE | POSITIVE_SIGN) == FINITE | POSITIVE_SIGN)
}

#[derive(Clone, Copy)]
enum Edit {
    Drop(V),
    Narrow(V),
}

fn edit(m: &Module, i: u32, memo: &mut [Option<u8>]) -> Option<Edit> {
    let Op::Select(test, zero, product) = m.insts[i as usize].op else {
        return None;
    };
    if m.float_bits(zero) != Some(0)
        || !matches!(m.types[m.type_of(product).0 as usize], TypeDef::Float)
    {
        return None;
    }
    let &Op::Bin(Bin::Mul, a, b) = op(m, product)? else {
        return None;
    };
    let checks = |p, x| {
        matches!(op(m, p), Some(&Op::Cmp(pred::OEQ, y, z))
        if (x == y && m.float_bits(z) == Some(0)) || (x == z && m.float_bits(y) == Some(0)))
    };
    if let Some(&Op::Bin(Bin::Or, l, r)) = op(m, test) {
        let (ta, tb) = if checks(l, a) && checks(r, b) {
            (l, r)
        } else if checks(r, a) && checks(l, b) {
            (r, l)
        } else {
            return None;
        };
        let x = facts(m, a, memo, 12);
        let y = facts(m, b, memo, 12);
        match (redundant(x, y), redundant(y, x)) {
            (true, true) => Some(Edit::Drop(product)),
            (true, false) => Some(Edit::Narrow(tb)),
            (false, true) => Some(Edit::Narrow(ta)),
            _ => None,
        }
    } else {
        for (x, y) in [(a, b), (b, a)] {
            if checks(test, x) && redundant(facts(m, x, memo, 12), facts(m, y, memo, 12)) {
                return Some(Edit::Drop(product));
            }
        }
        None
    }
}

impl Module {
    pub(in crate::emit) fn products(&mut self, passes: u32) {
        let hash = by_hash::current_hash();
        if passes & REQUIRED == REQUIRED && selected(hash) {
            let (dropped, narrowed) = self.simplify_products();
            if cfg!(test) && std::env::var_os("VINT_NATIVE_AUDIT").is_some_and(|v| v == "1") {
                eprintln!("products {hash:016x} dropped={dropped} narrowed={narrowed}");
            }
        }
    }

    fn simplify_products(&mut self) -> (usize, usize) {
        let mut memo = vec![None; self.insts.len()];
        let edits: Vec<_> = self
            .blocks
            .iter()
            .flat_map(|b| &b.body)
            .filter_map(|&i| edit(self, i, &mut memo).map(|e| (i, e)))
            .collect();
        if edits.is_empty() {
            return (0, 0);
        }
        let mut uses = vec![0usize; self.insts.len()];
        let mut count = |value| {
            if let V::Inst(i) = value {
                uses[i as usize] += 1;
            }
        };
        for block in &self.blocks {
            for &i in block.phis.iter().chain(&block.body) {
                for_each_operand(&self.insts[i as usize].op, &mut count);
            }
            if let Some(Term::CondBr(v, ..)) = block.term {
                count(v);
            }
        }
        let mut discarded = Vec::new();
        let mut replacements = vec![None; self.insts.len()];
        let mut dropped = 0;
        for &(i, change) in &edits {
            let Op::Select(ref mut predicate, ..) = self.insts[i as usize].op else {
                unreachable!()
            };
            discarded.push(*predicate);
            match change {
                Edit::Drop(to) => {
                    replacements[i as usize] = Some(to);
                    dropped += 1;
                }
                Edit::Narrow(to) => {
                    let V::Inst(j) = to else { unreachable!() };
                    uses[j as usize] += 1;
                    *predicate = to;
                }
            }
        }
        // Remove only the matched select, OR and zero comparisons. Do
        // not re-run the global pass over previously discarded functions.
        let mut dead = vec![false; self.insts.len()];
        while let Some(V::Inst(i)) = discarded.pop() {
            let n = &mut uses[i as usize];
            *n -= 1;
            if *n == 0 {
                dead[i as usize] = true;
                if let Op::Bin(Bin::Or, left, right) = self.insts[i as usize].op {
                    discarded.extend([left, right]);
                }
            }
        }
        for block in &mut self.blocks {
            block
                .body
                .retain(|&i| !dead[i as usize] && replacements[i as usize].is_none());
            if dropped != 0 {
                for &i in block.phis.iter().chain(&block.body) {
                    map_operands(&mut self.insts[i as usize].op, |v| {
                        resolve(&replacements, v)
                    });
                }
            }
        }
        (dropped, edits.len() - dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::shader::Shader;

    fn live(m: &Module, v: V) -> bool {
        m.blocks
            .iter()
            .flat_map(|b| &b.body)
            .any(|&i| v == V::Inst(i))
    }

    #[test]
    fn products_are_explicit_and_confined_to_eight_programs() {
        assert!(enabled("1", REQUIRED, true, true));
        for off in ["", "0", "2", "true", "all"] {
            assert!(!enabled(off, REQUIRED, true, true));
        }
        for option in [
            DEAD,
            FOLD,
            REUSE,
            emit::OPT_PLAIN_LEGACY_MUL,
            emit::OPT_SCRUBBED_LEGACY_MUL,
        ] {
            assert!(!enabled("1", REQUIRED ^ option, true, true));
        }
        assert!(!enabled("1", REQUIRED, false, true));
        assert!(!enabled("1", REQUIRED, true, false));
        for hash in TARGETS {
            assert!(!selected(hash ^ 1));
            assert_eq!(TARGETS.iter().filter(|&&h| h == hash).count(), 1);
        }
    }

    #[test]
    fn products_keep_clamp_direction_and_exponent_mask_distinct() {
        use crate::emit::bitcode::Attr;
        let mut s = Shader::new(false);
        let b = s.entry;
        let x = s.m.undef(s.t.f32);
        let raw = s.m.undef(s.t.i32);
        for (code, k, proven) in [
            (35, 0x0080_0000, true),
            (35, 0x007f_ffff, false),
            (35, 0xbf80_0000, false),
            (36, 0xbf80_0000, true),
            (36, 0x3f80_0000, false),
            (36, SIGN, false),
        ] {
            let k = s.m.f32(k);
            let v = s.op(b, "binary.f32", Attr::ReadNone, s.t.f32, code, &[x, k]);
            let fact = facts(&s.m, v, &mut vec![None; s.m.insts.len()], 12);
            assert_eq!(fact & NONZERO != 0, proven);
            assert_eq!(fact & FINITE, 0);
        }
        for (op, mask, expected) in [
            (Bin::Or, SIGN | 1, 0),
            (Bin::Or, 0x0080_0000, NONZERO | NO_SUBNORMAL),
            (Bin::And, 0x7fff_ffff, POSITIVE_SIGN),
            (Bin::And, 0x7f7f_ffff, POSITIVE_SIGN | FINITE),
        ] {
            let k = s.m.i32(mask);
            let masked = s.m.bin(b, op, k, raw);
            let v = s.m.cast(b, Cast::Bitcast, masked, s.t.f32);
            assert_eq!(
                facts(&s.m, v, &mut vec![None; s.m.insts.len()], 12),
                expected
            );
        }
    }

    #[test]
    fn products_proof_preserves_bits_even_when_only_the_compare_flushes() {
        // Include negative zero, smallest/largest subnormal, infinity,
        // signaling/quiet NaN and both signs of every normal exponent.
        for i in [
            0,
            1,
            0x7f_ffff,
            0x80_0000,
            0x3f80_0000,
            EXP,
            EXP | 1,
            EXP | 0x40_0000,
        ] {
            for a in [i, i | SIGN] {
                for exponent in 0..256 {
                    for mantissa in [0, 1, 0x7f_ffff] {
                        let k = (exponent << 23) | mantissa;
                        for b in [k, k | SIGN] {
                            if redundant(literal(a), literal(b)) && a & EXP == 0 {
                                // A compare that flushes will pick +0. A
                                // multiply that preserves denormals must too.
                                assert_eq!(a, 0);
                                assert_eq!(b & SIGN, 0);
                                assert_ne!(b & EXP, EXP);
                                assert_eq!((f32::from_bits(a) * f32::from_bits(b)).to_bits(), 0);
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn products_keep_unknown_sources_negative_scales_and_unordered_tests() {
        for (cast, scale, condition, replacement, dropped) in [
            (Cast::UiToFp, 0x3d04_2108, pred::OEQ, 0, true),
            (Cast::SiToFp, 0x3d04_2108, pred::OEQ, 0, false),
            (Cast::Bitcast, 0x3d04_2108, pred::OEQ, 0, false),
            (Cast::UiToFp, 0xbd04_2108, pred::OEQ, 0, false),
            (Cast::UiToFp, 0x3d04_2108, pred::UEQ, 0, false),
            (Cast::UiToFp, 0x3d04_2108, pred::OEQ, SIGN, false),
            (Cast::UiToFp, EXP, pred::OEQ, 0, false),
            (Cast::UiToFp, EXP | 1, pred::OEQ, 0, false),
        ] {
            let mut s = Shader::new(true);
            let b = s.entry;
            let m = &mut s.m;
            let word = m.undef(s.t.i32);
            let x = m.cast(b, cast, word, s.t.f32);
            let (k, zero, replace) = (m.f32(scale), m.f32(0), m.f32(replacement));
            let cmp = m.cmp(b, condition, zero, x);
            let p = m.bin(b, Bin::Mul, k, x);
            let g = m.select(b, cmp, replace, p);
            let raw = m.cast(b, Cast::Bitcast, g, s.t.i32);
            assert_eq!(m.simplify_products(), (usize::from(dropped), 0));
            assert_eq!(live(m, g), !dropped);
            assert_eq!(live(m, cmp), !dropped);
            let expected = if dropped { p } else { g };
            assert!(matches!(op(m, raw), Some(&Op::Cast(Cast::Bitcast, v)) if v == expected));
        }
    }

    #[test]
    fn products_narrow_integer_reciprocals_without_assuming_finite() {
        for (denominator, shared) in [
            (Cast::UiToFp, false),
            (Cast::SiToFp, true),
            (Cast::Bitcast, false),
        ] {
            let mut s = Shader::new(false);
            let b = s.entry;
            let m = &mut s.m;
            let word = m.undef(s.t.i32);
            let x = m.cast(b, denominator, word, s.t.f32);
            let y = m.cast(b, Cast::UiToFp, word, s.t.f32);
            let (one, zero) = (m.f32(1f32.to_bits()), m.f32(0));
            let rcp = m.bin(b, Bin::SDiv, one, x);
            let cx = m.cmp(b, pred::OEQ, rcp, zero);
            let cy = m.cmp(b, pred::OEQ, zero, y);
            let either = m.bin(b, Bin::Or, cy, cx);
            let product = m.bin(b, Bin::Mul, rcp, y);
            let g = m.select(b, either, zero, product);
            let end = m.new_block();
            let exit = m.new_block();
            m.terminate(b, Term::CondBr(if shared { either } else { cy }, end, exit));
            let phi = m.phi(end, s.t.f32);
            m.set_phi(phi, vec![(g, b)]);
            m.terminate(end, Term::Ret);
            m.terminate(exit, Term::Ret);
            let narrow = denominator != Cast::Bitcast;
            assert_eq!(m.simplify_products(), (0, usize::from(narrow)));
            let retained = if narrow { cy } else { either };
            assert!(
                matches!(op(m, g), Some(&Op::Select(c, _, p)) if c == retained && p == product)
            );
            assert!(live(m, cy) && live(m, product) && live(m, g));
            assert_eq!(live(m, either), !narrow || shared);
            assert_eq!(live(m, cx), !narrow || shared);
        }
    }

    #[test]
    fn products_require_nonzero_exponents_on_both_bitcast_arms() {
        for (alternative, dropped) in [
            (0xbf80_0000, true),
            (EXP, true),
            (EXP | 1, true),
            (SIGN, false),
            (1, false),
            (0x7f_ffff, false),
        ] {
            let mut s = Shader::new(false);
            let b = s.entry;
            let m = &mut s.m;
            let cond = m.undef(s.t.i1);
            let (one, alt) = (m.i32(1f32.to_bits()), m.i32(alternative));
            let choose = m.select(b, cond, one, alt);
            let a = m.cast(b, Cast::Bitcast, choose, s.t.f32);
            let (zero, k) = (m.f32(0), m.f32((-1.0f32).to_bits()));
            let test = m.cmp(b, pred::OEQ, a, zero);
            let product = m.bin(b, Bin::Mul, a, k);
            let g = m.select(b, test, zero, product);
            let exit = m.new_block();
            m.terminate(b, Term::Br(exit));
            let phi = m.phi(exit, s.t.f32);
            m.set_phi(phi, vec![(g, b)]);
            m.terminate(exit, Term::Ret);
            assert_eq!(m.simplify_products(), (usize::from(dropped), 0));
            let from = if dropped { product } else { g };
            assert!(matches!(op(m, phi), Some(Op::Phi(arms)) if arms == &[(from,b)]));
            assert_eq!(m.simplify_products(), (0, 0));
        }
    }
}
