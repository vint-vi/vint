//! Tiny private D3D12 test fixture built by the actual emitter. The SRV
//! contains four raw words per lane. The UAV receives sixteen raw results,
//! including unguarded and reassociated products as negative controls.

use super::{Bin, Cast, Module, Term, V, by_hash, pred};
use crate::emit::{bitcode::Attr, shader::Shader};

fn legacy(m: &mut Module, b: usize, a: V, y: V) -> V {
    let zero = m.f32(0);
    let product = m.bin(b, Bin::Mul, a, y);
    let mut cmp = m.cmp(b, pred::OEQ, a, zero);
    // The ordinary folder has already removed compares of literals.
    if m.float_bits(y).is_none() {
        let other = m.cmp(b, pred::OEQ, y, zero);
        cmp = m.bin(b, Bin::Or, other, cmp);
    }
    m.select(b, cmp, zero, product)
}

fn kernel(simplify: bool, mode: u8) -> Vec<u8> {
    let _hash = by_hash::enter_hash(0);
    let mut s = Shader::new(false);
    s.threads = Some([64, 1, 1]);
    let b = s.entry;
    let input = s.root_srv_handle(0);
    let output = s.root_uav_handle(1);
    let (i, f) = (s.t.i32, s.t.f32);
    let (zero, four, mask, undef) = (s.m.i32(0), s.m.i32(4), s.m.i8(15), s.m.undef(i));
    let lane = s.op(b, "threadId.i32", Attr::ReadNone, i, 93, &[zero]);
    let at = s.m.bin(b, Bin::Shl, lane, four);
    let loaded = s.op(
        b,
        "rawBufferLoad.f32",
        Attr::ReadOnly,
        s.t.res_ret,
        139,
        &[input, at, undef, mask, four],
    );
    let [word, x, y, last] = [0, 1, 2, 3].map(|j| s.m.extract(b, loaded, j));
    let integer = s.m.cast(b, Cast::Bitcast, word, i);
    let flag = s.m.cast(b, Cast::Bitcast, last, i);
    let u = s.m.cast(b, Cast::UiToFp, integer, f);
    let k = s.m.f32(0x3d04_2108);
    let negative = s.m.f32((-1.5f32).to_bits());
    let one = s.m.f32(1f32.to_bits());
    let rcp = s.m.bin(b, Bin::SDiv, one, u);
    let nonzero = s.m.cmp(b, pred::NE, flag, zero);
    let [plus, minus] = [1f32, -1f32].map(|v| s.m.i32(v.to_bits()));
    let sign = s.m.select(b, nonzero, plus, minus);
    let sign = s.m.cast(b, Cast::Bitcast, sign, f);
    let minimum = s.op(b, "binary.f32", Attr::ReadNone, f, 35, &[x, k]);
    let exponent = s.m.i32(0x0080_0000);
    let bits = s.m.cast(b, Cast::Bitcast, x, i);
    let forced = s.m.bin(b, Bin::Or, bits, exponent);
    let forced = s.m.cast(b, Cast::Bitcast, forced, f);
    let abs = s.op(b, "unary.f32", Attr::ReadNone, f, 6, &[x]);
    // Exercise both factor positions across two consecutive links.
    let p = legacy(&mut s.m, b, word, last);
    let q = legacy(&mut s.m, b, p, x);
    let chain = legacy(&mut s.m, b, y, q);
    let reversed = s.m.bin(b, Bin::Mul, last, x);
    // Give the negative control a data-dependent rounding boundary.
    // Its four witness inputs all have nonzero last words. The driver
    // otherwise reassociates this deliberately different product tree.
    let reversed = s.m.select(b, nonzero, reversed, last);
    let reversed = s.m.bin(b, Bin::Mul, word, reversed);
    let reversed = s.m.bin(b, Bin::Mul, y, reversed);
    let rows = [
        // Converted uint times a literal, both narrowed predicates,
        // and a nonzero clamp. The control uses all original checks.
        [
            legacy(&mut s.m, b, u, k),
            legacy(&mut s.m, b, rcp, x),
            legacy(&mut s.m, b, sign, x),
            legacy(&mut s.m, b, minimum, negative),
        ],
        // Keep the checks on each unknown factor. Expose the raw
        // unguarded result to prove the stimulus includes counterexamples.
        [
            legacy(&mut s.m, b, x, negative),
            legacy(&mut s.m, b, x, y),
            s.m.bin(b, Bin::Mul, x, y),
            x,
        ],
        [
            legacy(&mut s.m, b, forced, negative),
            legacy(&mut s.m, b, rcp, k),
            legacy(&mut s.m, b, sign, negative),
            legacy(&mut s.m, b, abs, k),
        ],
        [chain, reversed, word, last],
    ];
    let stride = s.m.i32(64);
    let base = s.m.bin(b, Bin::Mul, lane, stride);
    for (index, row) in rows.into_iter().enumerate() {
        let [a, b0, c, d] = row.map(|v| s.m.cast(b, Cast::Bitcast, v, i));
        let offset = s.m.i32(index as u32 * 16);
        let target = s.m.bin(b, Bin::Add, base, offset);
        s.op(
            b,
            "rawBufferStore.i32",
            Attr::NoUnwind,
            s.t.void,
            140,
            &[output, target, undef, a, b0, c, d, mask, four],
        );
    }
    s.m.terminate(b, Term::Ret);
    s.m.optimise(super::REQUIRED);
    if simplify {
        assert_eq!(s.m.simplify_products(), (5, 2));
    }
    if mode != 0 {
        // x is shared by x * y and x * -1.5. Keep the latter predicate.
        let (shared, total) = s.m.combine_shared_zero_pairs();
        assert!(shared >= 1 && total >= shared);
        if mode == 2 {
            assert_eq!(s.m.combine_zero_chains(), 2);
        }
    }
    s.finish()
}

/// Cross the product, pair and chain passes in generated CS 6.6 kernels.
pub fn products_probe() -> [Vec<u8>; 6] {
    [
        kernel(false, 0),
        kernel(true, 0),
        kernel(false, 1),
        kernel(true, 1),
        kernel(false, 2),
        kernel(true, 2),
    ]
}

#[test]
fn products_fixture_changes_the_emitted_code() {
    let kernels = products_probe();
    for (i, kernel) in kernels.iter().enumerate() {
        assert!(kernel.starts_with(b"DXBC"));
        assert!(!kernels[..i].contains(kernel));
    }
}
