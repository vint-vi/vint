//! Checkerboard shadow masks. Keep the opt-in scoped to this compute
//! program's rule digest so an unrelated translation retains its identity.
use super::{DEAD, FOLD, Module, REUSE, V};
use crate::emit::{self, by_hash, lower};
use std::sync::OnceLock;

const CHECKERBOARD: u64 = 0x5cf0_0dc3_9042_edaf;
const REQUIRED: u32 = DEAD | FOLD | REUSE;

fn enabled(request: &str, passes: u32, amd: bool, recent_rdna: bool) -> bool {
    request == "1" && passes & REQUIRED == REQUIRED && amd && recent_rdna
}

fn selected(hash: u64) -> bool {
    if !cfg!(test) || hash != CHECKERBOARD {
        return false;
    }
    static ASKED: OnceLock<String> = OnceLock::new();
    enabled(
        ASKED.get_or_init(|| std::env::var("VINT_NATIVE_SHADOWS").unwrap_or_default()),
        emit::shader_opt(),
        emit::host_is_amd_vendor(),
        lower::tiled_rdna(),
    )
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(12);
    f.u8(1);
    f.list(
        blake3::hash(include_bytes!("shadows.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

// A 512-byte light stride often proves 16-byte alignment. The shadow
// records are 136 bytes apart, so a pair may be the widest group we
// can prove does not wrap. The next pair computes its own guest offset.
fn aligned_width(m: &Module, addr: V, count: u32) -> Option<u32> {
    if !matches!(count, 2 | 4 | 8 | 16) {
        return None;
    }
    if count >= 4 && m.record_aligned(addr, 16, 8) {
        Some(4)
    } else if m.record_aligned(addr, 8, 8) {
        Some(2)
    } else {
        None
    }
}

// The caller has a dynamic address and a slot bias. Use its bounded
// record lowering so words beyond RAW_BYTE_LIMIT repeat the last word.
pub(in crate::emit) fn width(m: &Module, addr: V, count: u32) -> Option<u32> {
    if selected(by_hash::current_hash()) {
        aligned_width(m, addr, count)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{
        bitcode::Bin,
        shader::{CONSTANTS_REACH, RAW_BYTE_LIMIT, Shader},
    };

    #[test]
    fn shadow_opt_in_is_program_and_adapter_specific() {
        assert!(enabled("1", REQUIRED, true, true));
        for unsupported in ["", "0", "2", "true", "all"] {
            assert!(!enabled(unsupported, REQUIRED, true, true));
        }
        assert!(!enabled("1", REQUIRED, false, true));
        assert!(!enabled("1", REQUIRED, true, false));
        for bit in [FOLD, DEAD, REUSE] {
            assert!(!enabled("1", REQUIRED ^ bit, true, true));
        }
        assert!(!selected(CHECKERBOARD ^ 1));
        assert!(!selected(0));
    }

    #[test]
    fn shadow_record_width_never_crosses_a_possible_guest_wrap() {
        let mut s = Shader::new(false);
        let b = s.entry;
        let m = &mut s.m;
        let ptr = m.global("lane", s.t.i32, 3);
        let index = m.load(b, ptr);
        let [four, eight, nine, stride, last_pair, last_word] =
            [4, 8, 9, 136, u32::MAX - 7, u32::MAX - 3].map(|x| m.i32(x));
        let light = m.bin(b, Bin::Shl, index, nine);
        let field = m.bin(b, Bin::Or, light, eight);
        let shadow = m.bin(b, Bin::Mul, index, stride);
        let unaligned = m.bin(b, Bin::Add, shadow, four);
        for count in [2, 4, 8, 16] {
            assert_eq!(aligned_width(m, light, count), Some(count.min(4)));
            for pair in [field, shadow, last_pair] {
                assert_eq!(aligned_width(m, pair, count), Some(2));
            }
            for scalar in [index, unaligned, last_word] {
                assert_eq!(aligned_width(m, scalar, count), None);
            }
        }
        for count in [0, 1, 3, 6, 12, 32] {
            assert_eq!(aligned_width(m, light, count), None);
        }
        let _other = by_hash::enter_hash(CHECKERBOARD ^ 1);
        assert_eq!(width(m, light, 8), None);
    }

    #[test]
    fn shadow_record_pairs_and_quads_preserve_wrap_cap_and_raw_bounds() {
        // Exercise a 16-word guest instruction. Each pair or quad gets
        // its own offset and bias, including a group restarting at zero.
        let cap = RAW_BYTE_LIMIT;
        for words in [2u32, 4] {
            for shift in [0, 4, 8, 12, 16, CONSTANTS_REACH as u32] {
                let scalar = |v: u32| v.checked_add(shift).unwrap_or(v).min(cap);
                for edge in [0, cap - shift, cap, u32::MAX - shift, u32::MAX] {
                    for prior in 0..16 {
                        let addr = edge.wrapping_sub(4 * prior) & !(words * 4 - 1);
                        for k in (0..16).step_by(words as usize) {
                            let start = addr.wrapping_add(4 * k);
                            let base = scalar(start);
                            // A raw view may end halfway through a group.
                            for end in [base, base + 4, base + 8, cap, cap + 4] {
                                let read = |x: u32| (x < end).then_some(x);
                                let mut value = None;
                                for i in 0..words {
                                    let component = read(base + 4 * i);
                                    if base <= cap - 4 * i {
                                        value = component;
                                    }
                                    let guest = addr.wrapping_add(4 * (k + i));
                                    assert_eq!(value, read(scalar(guest)));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
