//! Share the signed major coordinate between a shadow sample's face ID,
//! projected coordinates and existing major-axis scale. Keep both ordered
//! major tests from the ordinary lowering, including their tie preference.

use super::{Bin, DEAD, FOLD, Module, REUSE, V, pred};
use crate::emit::{self, by_hash, lower};
use std::sync::OnceLock;

const CHECKERBOARD: u64 = 0x5cf0_0dc3_9042_edaf;

fn selected(hash: u64) -> bool {
    if hash != CHECKERBOARD {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    const REQUIRED: u32 = DEAD | FOLD | REUSE;
    *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_SHADOW_FACES").is_some_and(|v| v == "1"))
        && emit::shader_opt() & REQUIRED == REQUIRED
        && emit::host_is_amd_vendor()
        && lower::tiled_rdna()
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(16);
    f.list(
        blake3::hash(include_bytes!("shadow_faces.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

pub(in crate::emit) fn choose(
    m: &mut Module,
    b: usize,
    name: &str,
    xyz: [V; 3],
    tests: [V; 2],
) -> Option<V> {
    if !selected(by_hash::current_hash()) || name == "v_cubema_f32" {
        return None;
    }
    Some(project(m, b, name, xyz, tests))
}

fn project(m: &mut Module, b: usize, name: &str, [x, y, z]: [V; 3], [zm, ym]: [V; 2]) -> V {
    // Use precisely the expression already used by v_cubema. In particular
    // the sign of a doubled or absolute value is not our ordered comparison.
    let xy = m.select(b, ym, y, x);
    let major = m.select(b, zm, z, xy);
    let zero = m.f32(0);
    let negative = m.cmp(b, pred::OLT, major, zero);
    match name {
        "v_cubeid_f32" => {
            // All six results and both operands are small exact integers.
            let [one, two, four] = [1.0f32, 2.0, 4.0].map(|x| m.f32(x.to_bits()));
            let axis = m.select(b, ym, two, zero);
            let axis = m.select(b, zm, four, axis);
            let sign = m.select(b, negative, one, zero);
            m.bin(b, Bin::Add, axis, sign)
        }
        "v_cubesc_f32" => {
            // z uses signed x, y always x, x uses oppositely signed z.
            let minus = m.f32(0x8000_0000);
            let mx = m.bin(b, Bin::Sub, minus, x);
            let mz = m.bin(b, Bin::Sub, minus, z);
            let yz = m.bin(b, Bin::Or, zm, ym);
            let flip = m.bin(b, Bin::And, zm, negative);
            let left = m.select(b, flip, mx, x);
            let right = m.select(b, negative, z, mz);
            m.select(b, yz, left, right)
        }
        "v_cubetc_f32" => {
            // Only y uses the signed z coordinate. A tie with z belongs to z.
            let minus = m.f32(0x8000_0000);
            let my = m.bin(b, Bin::Sub, minus, y);
            let mz = m.bin(b, Bin::Sub, minus, z);
            let no = m.bool(false);
            let only_y = m.select(b, zm, no, ym);
            let t = m.select(b, negative, mz, z);
            m.select(b, only_y, t, my)
        }
        _ => unreachable!("cube scale retains the existing lowering"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::bitcode::Op;

    // Interpret the emitted operations, comparing the resulting bits to
    // independent face equations. Preserve the explicit -0 subtraction.
    fn eval(m: &Module, v: V) -> u32 {
        if let Some(bits) = m.float_bits(v) {
            return bits;
        }
        if let Some(flag) = m.int_value(v) {
            return u32::from(flag != 0);
        }
        let V::Inst(i) = v else {
            panic!("unexpected shader input")
        };
        let f = |v| f32::from_bits(eval(m, v));
        match m.insts[i as usize].op {
            Op::Bin(Bin::Add, a, b) => (f(a) + f(b)).to_bits(),
            Op::Bin(Bin::Sub, a, b) => {
                // Model the original unary negate as a bit operation on
                // both sides. Host arithmetic can choose either NaN sign.
                assert_eq!(eval(m, a), 0x8000_0000);
                eval(m, b) ^ 0x8000_0000
            }
            Op::Bin(Bin::Or, a, b) => eval(m, a) | eval(m, b),
            Op::Bin(Bin::And, a, b) => eval(m, a) & eval(m, b),
            Op::Cmp(pred::OLT, a, b) => u32::from(f(a) < f(b)),
            Op::Select(c, a, b) => eval(m, if eval(m, c) != 0 { a } else { b }),
            _ => panic!("unexpected projection instruction"),
        }
    }

    #[test]
    fn shadow_faces_keep_ties_signs_and_unordered_coordinates() {
        assert!(!selected(CHECKERBOARD ^ 1));
        let values = [
            -f32::INFINITY,
            -2.,
            -1.,
            -f32::from_bits(1),
            -0.,
            0.,
            f32::from_bits(1),
            1.,
            2.,
            f32::INFINITY,
            f32::from_bits(0x7fc0_1234),
            f32::from_bits(0xffc0_4321),
        ];
        for x in values {
            for y in values {
                for z in values {
                    let zm = z.abs() >= x.abs() && z.abs() >= y.abs();
                    let ym = y.abs() >= x.abs();
                    let expected = if zm {
                        if z < 0. {
                            [5., -x, -y]
                        } else {
                            [4., x, -y]
                        }
                    } else if ym {
                        if y < 0. { [3., x, -z] } else { [2., x, z] }
                    } else if x < 0. {
                        [1., z, -y]
                    } else {
                        [0., -z, -y]
                    };
                    let mut m = Module::default();
                    let b = m.new_block();
                    let xyz = [x, y, z].map(|v| m.f32(v.to_bits()));
                    let tests = [m.bool(zm), m.bool(ym)];
                    for (name, want) in ["v_cubeid_f32", "v_cubesc_f32", "v_cubetc_f32"]
                        .into_iter()
                        .zip(expected)
                    {
                        let result = project(&mut m, b, name, xyz, tests);
                        assert_eq!(eval(&m, result), want.to_bits(), "{name} {x} {y} {z}");
                    }
                }
            }
        }
    }
}
