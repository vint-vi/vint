//! Pack the classified marches' dynamic light constants. Each group comes
//! from one scalar-buffer instruction in its original block. Preserve the
//! distinction between these table constants (wrapping byte offset) and
//! raw SRVs with a view shift (carry handling in Lower::shifted).

use super::{Attr, Bin, Cast, DEAD, FIXED, FOLD, Module, Op, REUSE, V, pred};
use crate::emit::{
    self, by_hash, lower,
    shader::{RAW_BYTE_LIMIT, Shader},
};
use std::sync::OnceLock;

const CLASS_3: u64 = 0x915e_d81e_a580_a276;
const CLASS_19: u64 = 0x87df_9971_1607_dd60;
const REQUIRED: u32 = DEAD | FOLD | REUSE | FIXED;

fn enabled(value: &str, passes: u32, amd: bool, rdna: bool) -> bool {
    value == "4" && passes & REQUIRED == REQUIRED && amd && rdna
}

fn selected(hash: u64) -> bool {
    if !cfg!(test) || !matches!(hash, CLASS_3 | CLASS_19) {
        return false;
    }
    static ASKED: OnceLock<String> = OnceLock::new();
    enabled(
        ASKED.get_or_init(|| std::env::var("VINT_NATIVE_MARCH").unwrap_or_default()),
        emit::shader_opt(),
        emit::host_is_amd_vendor(),
        lower::tiled_rdna(),
    )
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(13);
    f.u8(4);
    f.list(
        blake3::hash(include_bytes!("march_constants.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

pub(in crate::emit) fn active() -> bool {
    selected(by_hash::current_hash())
}

// Lower::table_constants selects either an inline offset (entry << 4)
// or zero. Check both arms independently in case the encoding changes.
fn aligned_bias(m: &Module, bias: V, width: u32) -> bool {
    if let V::Inst(i) = bias
        && let Op::Select(_, yes, no) = m.insts[i as usize].op
    {
        return m.record_aligned(yes, width, 8) && m.record_aligned(no, width, 8);
    }
    m.record_aligned(bias, width, 8)
}

pub(in crate::emit) fn pack(
    s: &mut Shader,
    b: usize,
    h: V,
    bias: V,
    addr: V,
    count: u32,
) -> Option<Vec<V>> {
    if s.threads != Some([8, 4, 1]) || s.mesh.is_some() || !matches!(count, 2 | 4 | 8 | 16) {
        return None;
    }
    let width = count.min(4);
    if !s.m.record_aligned(addr, 4 * width, 8) || !aligned_bias(&s.m, bias, 4 * width) {
        return None;
    }

    // Alignment makes the scalar's low-bit clear a no-op. Both additions
    // wrap, including the add of the inline bias. The start of each group
    // must be calculated anew, but a wrap within one group is impossible.
    // RAW_BYTE_LIMIT is also aligned. Every group either fits below it
    // or all its scalar addresses clamp to the same first component.
    const _: () = assert!(RAW_BYTE_LIMIT & 15 == 0 && RAW_BYTE_LIMIT <= 0x7fff_fff0);
    let cap = s.m.i32(RAW_BYTE_LIMIT);
    let undef = s.m.undef(s.t.i32);
    let mask = s.m.i8((1u8 << width) - 1);
    let alignment = s.m.i32(4);
    let start = s.m.bin(b, Bin::Add, bias, addr);
    let mut words = Vec::with_capacity(count as usize);
    for k in (0..count).step_by(width as usize) {
        let offset = s.m.i32(4 * k);
        let byte = s.m.bin(b, Bin::Add, start, offset);
        let capped = s.m.cmp(b, pred::IUGE, byte, cap);
        // Shader::op caps the base as for the scalar read. A short SRV
        // gives zero for each component outside it, even mid-group.
        let load = s.op(
            b,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &[h, byte, undef, mask, alignment],
        );
        let first = s.m.extract(b, load, 0);
        let first = s.m.cast(b, Cast::Bitcast, first, s.t.i32);
        words.push(first);
        for i in 1..width {
            let x = s.m.extract(b, load, i);
            let x = s.m.cast(b, Cast::Bitcast, x, s.t.i32);
            words.push(s.m.select(b, capped, first, x));
        }
    }
    Some(words)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::bitcode::opt::rows::Check;

    #[test]
    fn march_constants_have_an_independent_opt_in() {
        assert!(enabled("4", REQUIRED, true, true));
        for other in ["", "0", "1", "2", "3", "04", "true"] {
            assert!(!enabled(other, REQUIRED, true, true));
        }
        for flag in [DEAD, FOLD, REUSE, FIXED] {
            assert!(!enabled("4", REQUIRED ^ flag, true, true));
        }
        assert!(!enabled("4", REQUIRED, false, true));
        assert!(!enabled("4", REQUIRED, true, false));
        assert!(!selected(CLASS_19 ^ 1));
        assert!(!selected(CLASS_3 ^ 1));
    }

    #[test]
    fn march_constants_reject_unknown_alignment_and_other_groups() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let h = s.root_srv_handle(0);
        let ptr = s.m.global("index", s.t.i32, 3);
        let index = s.m.load(b, ptr);
        let [zero, four, eight] = [0, 4, 8].map(|x| s.m.i32(x));
        let at = s.m.bin(b, Bin::Shl, index, four);
        let flag = s.m.cmp(b, pred::NE, index, zero);
        let bad = s.m.select(b, flag, at, four);
        assert!(pack(&mut s, b, h, zero, at, 4).is_none());
        s.threads = Some([8, 4, 1]);
        for (bias, addr) in [(bad, at), (at, index), (index, at), (zero, eight)] {
            assert!(pack(&mut s, b, h, bias, addr, 4).is_none());
        }
        for count in [0, 1, 3, 6, 12, 32] {
            assert!(pack(&mut s, b, h, zero, at, count).is_none());
        }
        assert!(pack(&mut s, b, h, zero, eight, 2).is_some());
    }

    // Evaluate the actual generated expressions, including the DXIL cap,
    // unsigned wrapping additions and conditional component selection.
    fn eval(m: &Module, v: V, index: u32, entry: u32, end: u32) -> u32 {
        let check = Check(m);
        let read = |x| eval(m, x, index, entry, end);
        if let Some(k) = check.k(v) {
            return k;
        }
        match *check.op(v).unwrap() {
            Op::Load(V::Global(0)) => index,
            Op::Load(V::Global(1)) => entry,
            Op::Cast(Cast::Bitcast, x) => read(x),
            Op::Bin(Bin::Add, x, y) => read(x).wrapping_add(read(y)),
            Op::Bin(Bin::Shl, x, y) => read(x) << read(y),
            Op::Cmp(pred::IUGE, x, y) => u32::from(read(x) >= read(y)),
            Op::Select(flag, a, b) => read(if read(flag) != 0 { a } else { b }),
            Op::Call(..) => {
                let (x, limit) = check.min(v).unwrap();
                assert_eq!(limit, RAW_BYTE_LIMIT);
                read(x).min(limit)
            }
            Op::Extract(raw, component) => {
                let (_, byte) = check.raw(raw, 15).or_else(|| check.raw(raw, 3)).unwrap();
                let addr = read(byte) + component * 4;
                if addr < end { addr + 1 } else { 0 }
            }
            ref op => panic!("unexpected operation {op:?}"),
        }
    }

    #[test]
    fn march_constants_preserve_guest_and_bias_wrap_cap_and_partial_views() {
        let cap = RAW_BYTE_LIMIT;
        for count in [2u32, 4, 8, 16] {
            let shift = if count == 2 { 3 } else { 4 };
            let mut s = Shader::new(false);
            s.threads = Some([8, 4, 1]);
            let b = s.entry;
            let h = s.root_srv_handle(0);
            let [index, entry] = ["index", "entry"].map(|name| {
                let ptr = s.m.global(name, s.t.i32, 3);
                s.m.load(b, ptr)
            });
            let [zero, four, top] = [0, 4, 0x8000_0000].map(|n| s.m.i32(n));
            let flag = s.m.cmp(b, pred::IUGE, entry, top);
            let inline = s.m.bin(b, Bin::Shl, entry, four);
            let bias = s.m.select(b, flag, inline, zero);
            let amount = s.m.i32(shift);
            let addr = s.m.bin(b, Bin::Shl, index, amount);
            let words = pack(&mut s, b, h, bias, addr, count).unwrap();
            let check = Check(&s.m);
            let mask = if count == 2 { 3 } else { 15 };
            let loads = s.m.blocks[b]
                .body
                .iter()
                .filter(|&&i| {
                    check
                        .raw(V::Inst(i), mask)
                        .is_some_and(|(handle, _)| handle == h)
                })
                .count();
            assert_eq!(loads, count.div_ceil(4) as usize);
            assert_eq!(words.len(), count as usize);
            for entry in [
                0u32,
                37,
                0x7fff_ffff,
                0x8000_0000,
                0x8000_0001,
                0x87ff_fffc,
                u32::MAX,
            ] {
                let bias = if entry >> 31 != 0 { entry << 4 } else { 0 };
                for edge in [0, cap, 0x8000_0000, 0xffff_fff0] {
                    for delta in [0, 1 << shift, 32, 48] {
                        let addr = edge.wrapping_sub(delta).wrapping_sub(bias);
                        let base = addr.wrapping_add(bias).min(cap);
                        for end in [0, 4, base, base + 4, base + 8, base + 12, cap, cap + 16] {
                            for (k, &x) in words.iter().enumerate() {
                                let a = addr.wrapping_add(4 * k as u32) & !3;
                                let byte = bias.wrapping_add(a).min(cap);
                                let expected = if byte < end { byte + 1 } else { 0 };
                                assert_eq!(eval(&s.m, x, addr >> shift, entry, end), expected);
                            }
                        }
                    }
                }
            }
        }
    }
}
