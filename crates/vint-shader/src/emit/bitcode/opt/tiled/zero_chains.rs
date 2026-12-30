//! Keep a legacy multiply's ordered zero test as a magnitude when its
//! only consumer is the next, itself fully guarded, multiply. Reuse the
//! pair pass's existing f32 abs and minimum declarations.

use super::{Bin, Check, Module, OnceLock, Op, TypeDef, V, pred};
use crate::emit::bitcode::MdDef;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Off,
    Pairs,
    Chains,
}

fn parse(value: &str) -> Mode {
    match value {
        "1" => Mode::Pairs,
        "2" => Mode::Chains,
        _ => Mode::Off,
    }
}

fn requested() -> Mode {
    if !cfg!(test) {
        return Mode::Off;
    }
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| parse(&std::env::var("VINT_NATIVE_ZERO_TESTS").unwrap_or_default()))
}

pub(super) fn enabled() -> bool {
    requested() != Mode::Off
}

// Preserve pair-only lowering for checkerboard and the remaining materials.
fn chained(mode: Mode, hash: u64) -> bool {
    mode == Mode::Chains
        && matches!(
            hash,
            0x48e7_4d16_cbfa_45e3
                | 0x21e7_1a82_55a2_3fba
                | 0x1702_071f_810b_ed34
                | 0x6608_1415_3af4_3185
        )
}

// Remove only the four exact additions to the original pair-only pass,
// just like key_sources. Any edit to its implementation still changes
// the translation key. Cache the normalized hash once per process.
fn pair_source(text: &str) -> String {
    text.replacen("#[path = \"zero_chains.rs\"]\nmod chains;\n\n", "", 1)
        .replacen(
            "*ON.get_or_init(chains::enabled)",
            "*ON.get_or_init(|| std::env::var_os(\"VINT_NATIVE_ZERO_TESTS\").is_some_and(|v| v == \"1\"))",
            1,
        )
        .replacen(
            "chains::digest(hash, include_str!(\"zero_tests.rs\"))",
            "blake3::hash(include_bytes!(\"zero_tests.rs\"))",
            1,
        )
        .replacen("            chains::run(self, hash);\n", "", 1)
}

pub(super) fn digest(hash: u64, pairs: &'static str) -> blake3::Hash {
    static BASE: OnceLock<blake3::Hash> = OnceLock::new();
    static EXTENDED: OnceLock<blake3::Hash> = OnceLock::new();
    if chained(requested(), hash) {
        *EXTENDED.get_or_init(|| {
            let mut h = blake3::Hasher::new();
            h.update(blake3::hash(pairs.as_bytes()).as_bytes());
            h.update(include_bytes!("zero_chains.rs"));
            h.finalize()
        })
    } else {
        *BASE.get_or_init(|| blake3::hash(pair_source(pairs).as_bytes()))
    }
}

pub(super) fn run(m: &mut Module, hash: u64) {
    if chained(requested(), hash) {
        let links = m.combine_zero_chains();
        if cfg!(test) && std::env::var_os("VINT_NATIVE_AUDIT").is_some_and(|v| v == "1") {
            eprintln!("zero chains {hash:016x} links={links}");
        }
    }
}

struct Guard {
    comparison: u32,
    magnitude: u32,
    product: u32,
    terms: [(u32, V); 2],
}

// Require the exact pair form, including the correspondence between the
// factors being multiplied and the two sources being checked. Only the
// result of this select may have other uses. Every internal value stays
// inside the block and is consumed once.
fn guard(m: &Module, owner: &[usize], uses: &[u8], b: usize, i: u32) -> Option<Guard> {
    let check = Check(m);
    let local = |v| {
        let V::Inst(id) = v else { return None };
        (owner[id as usize] == b && uses[id as usize] == 1).then_some(id)
    };
    let &Op::Select(c, yes, no) = check.op(V::Inst(i))? else {
        return None;
    };
    let &Op::Cmp(pred::OEQ, least, zero) = check.op(c)? else {
        return None;
    };
    let &Op::Bin(Bin::Mul, x, y) = check.op(no)? else {
        return None;
    };
    if m.float_bits(yes) != Some(0)
        || m.float_bits(zero) != Some(0)
        || !matches!(m.types[m.type_of(no).0 as usize], TypeDef::Float)
        || x == y
    {
        return None;
    }
    let &[a, d] = check.call(least, "dx.op.binary.f32", 36)? else {
        return None;
    };
    let &[left] = check.call(a, "dx.op.unary.f32", 6)? else {
        return None;
    };
    let &[right] = check.call(d, "dx.op.unary.f32", 6)? else {
        return None;
    };
    if !((left == x && right == y) || (left == y && right == x)) {
        return None;
    }
    Some(Guard {
        comparison: local(c)?,
        magnitude: local(least)?,
        product: local(no)?,
        terms: [(local(a)?, left), (local(d)?, right)],
    })
}

struct Link {
    selected: u32,
    inner: Guard,
    outer_abs: u32,
    outer_product: u32,
}

impl Module {
    pub(in crate::emit::bitcode::opt) fn combine_zero_chains(&mut self) -> usize {
        let mut uses = Check(self).uses();
        for md in &self.mds {
            if let MdDef::Value(_, V::Inst(i)) = *md {
                let n = &mut uses[i as usize];
                *n = n.saturating_add(1);
            }
        }
        let mut owner = vec![usize::MAX; self.insts.len()];
        let mut links = Vec::new();
        // Plan before replacing anything. The same product can have an
        // eligible input on each side and itself feed the next product.
        for (b, block) in self.blocks.iter().enumerate() {
            for &i in &block.body {
                owner[i as usize] = b;
                let Some(outer) = guard(self, &owner, &uses, b, i) else {
                    continue;
                };
                for (outer_abs, term) in outer.terms {
                    if let V::Inst(selected) = term
                        && owner[selected as usize] == b
                        // Exactly the outer multiplication and its abs.
                        && uses[selected as usize] == 2
                        && let Some(inner) = guard(self, &owner, &uses, b, selected)
                    {
                        links.push(Link {
                            selected,
                            inner,
                            outer_abs,
                            outer_product: outer.product,
                        });
                    }
                }
            }
        }
        if links.is_empty() {
            return 0;
        }
        let mut remove = vec![false; self.insts.len()];
        for link in &links {
            let Link {
                selected,
                inner,
                outer_abs,
                outer_product,
            } = link;
            let raw = V::Inst(inner.product);
            let source = V::Inst(*selected);
            // Old: s = inner_min == 0 ? +0 : p.  Outer checks abs(s).
            // New: use p directly and check min(inner_min, abs(p)).
            // Retain abs(p) even if x and y are nonzero: their rounded
            // product can underflow. Retain inner_min even when p is NaN:
            // an input zero paired with infinity must still give +0.
            let Op::Call(abs, abs_args) = &self.insts[*outer_abs as usize].op else {
                unreachable!()
            };
            let Op::Call(min, min_args) = &self.insts[inner.magnitude as usize].op else {
                unreachable!()
            };
            let absolute = Op::Call(*abs, vec![abs_args[0], raw]);
            let least = Op::Call(*min, vec![min_args[0], V::Inst(inner.magnitude), source]);
            self.insts[*selected as usize].op = absolute;
            self.insts[*outer_abs as usize].op = least;
            // Keep both multiplications at their original positions. No
            // reassociation, contraction or assumption of finite inputs.
            let Op::Bin(Bin::Mul, x, y) = &mut self.insts[*outer_product as usize].op else {
                unreachable!()
            };
            if *x == source {
                *x = raw;
            } else {
                debug_assert_eq!(*y, source);
                *y = raw;
            }
            remove[inner.comparison as usize] = true;
        }
        // Do not compact DXIL function IDs again after the ordinary DEAD pass.
        for block in &mut self.blocks {
            block.body.retain(|&i| !remove[i as usize]);
        }
        links.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{bitcode::Term, shader::Shader};

    #[derive(Clone, Copy)]
    struct Product {
        raw: V,
        either: V,
        guarded: V,
        left: V,
    }

    fn product(m: &mut Module, b: usize, x: V, y: V) -> Product {
        let zero = m.f32(0);
        let raw = m.bin(b, Bin::Mul, x, y);
        let left = m.cmp(b, pred::OEQ, x, zero);
        let right = m.cmp(b, pred::OEQ, y, zero);
        // Deliberately swap the order of the comparisons.
        let either = m.bin(b, Bin::Or, right, left);
        let guarded = m.select(b, either, zero, raw);
        Product {
            raw,
            either,
            guarded,
            left,
        }
    }

    fn id(v: V) -> usize {
        let V::Inst(i) = v else { panic!() };
        i as usize
    }

    #[test]
    fn zero_chains_have_a_distinct_opt_in_and_preserve_the_pair_source() {
        let ids = super::super::TARGETS;
        for value in ["", "0", "1", "01", "3", "all"] {
            assert!(ids.iter().all(|&h| !chained(parse(value), h)));
        }
        assert!(parse("0") == Mode::Off);
        assert!(parse("1") == Mode::Pairs && parse("2") == Mode::Chains);
        assert_eq!(
            ids.map(|h| chained(parse("2"), h)),
            [false, true, true, true, false, false, true, false]
        );
        assert!(!chained(parse("2"), 0));
        let source = include_str!("zero_tests.rs");
        let base = pair_source(source);
        assert!(base.contains("blake3::hash(include_bytes!(\"zero_tests.rs\"))"));
        assert!(!base.contains("chains::") && !base.contains("zero_chains"));
        let edited = source.replacen("self.combine_zero_pairs()", "0", 1);
        assert_ne!(pair_source(&edited), base);
    }

    #[test]
    fn zero_chains_preserve_a_tree_of_rounded_products_and_input_order() {
        let mut s = Shader::new(false);
        let m = &mut s.m;
        let b = s.entry;
        let [a, c, d, e, f] = [1, 2, 3, 4, 5].map(|v| m.f32(v));
        let l = product(m, b, a, c);
        let r = product(m, b, d, e);
        let mid = product(m, b, r.guarded, l.guarded);
        let end = product(m, b, f, mid.guarded);
        m.terminate(b, Term::Ret);
        assert_eq!(m.combine_shared_zero_pairs(), (0, 4));
        let before = m.blocks[b].body.len();
        assert_eq!(m.combine_zero_chains(), 3);
        assert_eq!(m.blocks[b].body.len(), before - 3);
        for (p, x, y) in [(l, a, c), (r, d, e), (mid, r.raw, l.raw), (end, f, mid.raw)] {
            assert!(matches!(Check(m).op(p.raw), Some(Op::Bin(Bin::Mul, u, v)) if (*u,*v)==(x,y)));
        }
        // Verify the entire final magnitude expression, not just its opcode.
        let Some(&Op::Cmp(pred::OEQ, least, _)) = Check(m).op(end.either) else {
            panic!()
        };
        let mut terms = vec![least];
        let mut factors = Vec::new();
        while let Some(v) = terms.pop() {
            if let Some(&[a, b]) = Check(m).call(v, "dx.op.binary.f32", 36) {
                terms.extend([a, b]);
            } else {
                let Some(&[x]) = Check(m).call(v, "dx.op.unary.f32", 6) else {
                    panic!()
                };
                factors.push(x);
            }
        }
        let mut wanted = vec![a, c, d, e, f, l.raw, r.raw, mid.raw];
        factors.sort_unstable();
        wanted.sort_unstable();
        assert_eq!(factors, wanted);
        assert_eq!(m.combine_zero_chains(), 0);
    }

    #[test]
    fn zero_chains_reject_shared_tests_and_unproven_product_shapes() {
        for case in [
            "branch",
            "branch-outer",
            "phi",
            "metadata",
            "other-use",
            "input",
            "cross",
            "wrong-factor",
            "negative-zero",
            "non-product",
            "shared-magnitude",
            "unordered",
        ] {
            let mut s = Shader::new(false);
            let m = &mut s.m;
            let (b, middle, last) = (s.entry, m.new_block(), m.new_block());
            let [x, y, z] = [1, 2, 3].map(|n| m.f32(n));
            let a = product(m, b, x, y);
            let at = if case == "cross" { middle } else { b };
            let d = product(m, at, a.guarded, z);
            let cond = match case {
                "branch" => a.either,
                "branch-outer" => d.either,
                _ => m.bool(true),
            };
            m.terminate(b, Term::CondBr(cond, middle, last));
            m.terminate(middle, Term::Br(last));
            m.terminate(last, Term::Ret);
            m.combine_shared_zero_pairs();
            match case {
                "phi" => {
                    let p = m.phi(last, m.type_of(a.guarded));
                    m.set_phi(p, vec![(a.guarded, b), (z, middle)]);
                }
                "metadata" => {
                    m.md_value(a.guarded);
                }
                "input" => {
                    m.bin(b, Bin::Add, d.raw, z);
                }
                "other-use" => {
                    m.bin(b, Bin::Add, a.guarded, z);
                }
                "shared-magnitude" => {
                    m.bin(b, Bin::Add, d.left, z);
                }
                "wrong-factor" => m.insts[id(a.raw)].op = Op::Bin(Bin::Mul, x, z),
                "non-product" => m.insts[id(d.raw)].op = Op::Bin(Bin::Add, a.guarded, z),
                "negative-zero" => {
                    let minus = m.f32(0x8000_0000);
                    m.insts[id(a.guarded)].op = Op::Select(a.either, minus, a.raw);
                }
                "unordered" => {
                    let Op::Cmp(pred, _, _) = &mut m.insts[id(a.either)].op else {
                        panic!()
                    };
                    *pred = pred::UEQ;
                }
                _ => {}
            }
            assert_eq!(m.combine_zero_chains(), 0, "{case}");
            assert!(matches!(Check(m).op(a.guarded), Some(Op::Select(..))));
        }
    }

    #[test]
    fn zero_chains_keep_external_users_of_a_shared_factor_test() {
        let mut s = Shader::new(false);
        let m = &mut s.m;
        let (b, mid, exit) = (s.entry, m.new_block(), m.new_block());
        let [x, y, z] = [1, 2, 3].map(|n| m.f32(n));
        let a = product(m, b, x, y);
        let d = product(m, b, z, a.guarded);
        m.terminate(b, Term::CondBr(a.left, mid, exit));
        m.terminate(mid, Term::Br(exit));
        m.terminate(exit, Term::Ret);
        assert_eq!(m.combine_shared_zero_pairs(), (1, 2));
        assert_eq!(m.combine_zero_chains(), 1);
        assert!(matches!(m.term(b),Some(Term::CondBr(c,..)) if c == a.left));
        assert!(matches!(Check(m).op(a.left),Some(Op::Cmp(pred::OEQ, v, _)) if *v == x));
        assert!(
            matches!(Check(m).op(d.raw),Some(Op::Bin(Bin::Mul, a0, b0)) if (*a0,*b0)==(z,a.raw))
        );
    }

    #[test]
    fn zero_chains_keep_both_the_rounded_intermediate_and_the_first_zero_rule() {
        let values = [
            0,
            0x8000_0000,
            1,
            0x8000_0001,
            0x007f_ffff,
            0x0080_0000,
            0x8080_0000,
            0x3f80_0000,
            0xbf80_0000,
            0x7f7f_ffff,
            0x7f80_0000,
            0xff80_0000,
            0x7fc0_0042,
            0x7f80_0001,
        ]
        .map(f32::from_bits);
        for flush in [false, true] {
            let zero = |x: f32| x == 0.0 || (flush && x.is_subnormal());
            let mut lost = [false; 2];
            for x in values {
                for y in values {
                    let p = x * y;
                    let s = if zero(x) || zero(y) { 0.0 } else { p };
                    let first = x.abs().min(y.abs());
                    for z in values {
                        let reference = if zero(s) || zero(z) { 0.0 } else { s * z };
                        let raw = p * z;
                        let apply = |v: f32| if zero(v.min(z.abs())) { 0.0f32 } else { raw };
                        let expected = reference.to_bits();
                        assert_eq!(apply(first.min(p.abs())).to_bits(), expected);
                        lost[0] |= apply(first).to_bits() != expected;
                        lost[1] |= apply(p.abs()).to_bits() != expected;
                    }
                }
            }
            assert_eq!(lost, [true, true]);
        }
    }
}
