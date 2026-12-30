//! Group neighbouring live scalar reads in selected mesh transforms.
//!
//! Choosing a vector width before dead-code removal can keep components the
//! program never uses. Match the surviving reads in order instead. Each
//! group is a subset of one straight-line run and retains exactly its byte
//! footprint, including holes and partial final rows. The original scalar
//! code handles any carry, cap or unexpected alignment.

use super::{
    Bin, Cast, DEAD, FIXED, FOLD, Module, Op, REUSE, ROOT_CBV_SPACE, SLOT_SHIFTS, V, pred,
    rows::{self, Arms, Check},
};
use crate::emit::{self, by_hash, lower, shader::RAW_BYTE_LIMIT};
use std::{ops::Range, sync::OnceLock};

// Eleven audited mesh transforms and six programs with identical DXIL.
// The host still verifies every individual read chain for each program.
const PROGRAMS: [u64; 17] = [
    0x3595_cb5d_0495_7f19,
    0x3c06_7b19_9b10_fea2,
    0x53a2_a19c_f91c_6088,
    0x5bd9_5fde_c765_c0d6,
    0x649a_a1b6_4998_a5f2,
    0x89a6_2261_7919_c92a,
    0xadc5_c689_b055_2cc2,
    0xb7a8_1f5b_96f4_ca93,
    0xb960_b305_bfb0_4b24,
    0xbb25_605b_faf6_2070,
    0xcf43_bdbf_c75c_9296,
    0xdf4b_2c77_98c1_4c90,
    0xea2e_adde_5509_0b27,
    0xecfe_2f83_17bd_a619,
    0xef54_0905_3e14_aa82,
    0xfd3e_0589_0994_5af2,
    0xff2a_fa5e_9a46_0ff0,
];
const REQUIRED: u32 = DEAD | FOLD | REUSE | FIXED;

fn selected(hash: u64) -> bool {
    if !cfg!(test) || PROGRAMS.binary_search(&hash).is_err() {
        return false;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_MESH_ROWS").is_some_and(|v| v == "1"))
        && emit::shader_opt() & REQUIRED == REQUIRED
        && emit::host_is_amd_vendor()
        && lower::tiled_rdna()
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(14);
    f.u8(1);
    rows::feed(f);
    f.list(
        blake3::hash(include_bytes!("mesh_rows.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

#[derive(PartialEq, Eq, Clone, Copy)]
struct Source {
    handle: V,
    bias: V,
}

struct Read {
    offset: u32,
    raw: u32,
    extract: u32,
}

struct Run {
    block: usize,
    region: Range<usize>,
    source: Source,
    reads: Vec<Read>,
}

// DXIL raw loads use contiguous lane masks from x. Stop on the first
// missing or out-of-order word even if the original source was a quad.
fn width(reads: &[Read]) -> usize {
    let mut n = 1;
    while n < 4 && n < reads.len() && reads[n].offset == reads[n - 1].offset + 4 {
        n += 1;
    }
    n
}

impl Check<'_> {
    fn mesh_source(&self, source: Source) -> Option<()> {
        let (word, ordinary) = self.descriptor(source.bias, source.handle)?;
        let &Op::Cast(Cast::Bitcast, value) = self.op(word)? else {
            return None;
        };
        if !matches!(
            self.table_word(value, 2, 64)?,
            (0, 544 | 896) | (1, 128 | 160 | 224)
        ) {
            return None;
        }
        let &Op::Cast(Cast::Bitcast, data) = self.op(ordinary)? else {
            return None;
        };
        let &Op::Extract(load, 0) = self.op(data)? else {
            return None;
        };
        let (shifts, byte) = self.raw(load, 1)?;
        self.root(shifts, &[11, 0], u32::from(SLOT_SHIFTS), ROOT_CBV_SPACE, 0)?;
        let index = self.bin(self.unclamped(byte)?, Bin::Shl, 2)?;
        (self.min(index)? == (word, 2_097_151)).then_some(())
    }

    // Input must be exactly one fixed dword and its private bounds
    // arithmetic. The extract alone may escape to other consumers.
    fn mesh_word(&self, body: &[u32], uses: &[u8]) -> Option<(Source, Read, usize)> {
        let &[a, b, c, ..] = body else { return None };
        let (offset, bias, skip) = if let Op::Bin(Bin::Add, k, bias) = self.0.insts[a as usize].op {
            let offset = self.k(k)?;
            if offset == 0
                || offset > 65_472
                || offset % 4 != 0
                || uses[a as usize] != 2
                || uses[b as usize] != 1
                || uses[c as usize] != 1
            {
                return None;
            }
            let Op::Cmp(pred::IULT, sum, rhs) = self.0.insts[b as usize].op else {
                return None;
            };
            let Op::Select(carry, fallback, valid) = self.0.insts[c as usize].op else {
                return None;
            };
            if (sum, rhs, carry, fallback, valid) != (V::Inst(a), bias, V::Inst(b), k, V::Inst(a)) {
                return None;
            }
            (offset, bias, 3)
        } else {
            let (bias, RAW_BYTE_LIMIT) = self.min(V::Inst(a))? else {
                return None;
            };
            (0, bias, 0)
        };
        let &[cap, raw, extract, ..] = &body[skip..] else {
            return None;
        };
        let (input, RAW_BYTE_LIMIT) = self.min(V::Inst(cap))? else {
            return None;
        };
        let (handle, byte) = self.raw(V::Inst(raw), 1)?;
        if (skip != 0 && input != V::Inst(c))
            || byte != V::Inst(cap)
            || uses[cap as usize] != 1
            || uses[raw as usize] != 1
            || !matches!(self.0.insts[extract as usize].op,Op::Extract(V::Inst(id),0) if id==raw)
        {
            return None;
        }
        Some((
            Source { handle, bias },
            Read {
                offset,
                raw,
                extract,
            },
            skip + 3,
        ))
    }

    fn mesh_runs(&self) -> Vec<Run> {
        let mut runs = Vec::new();
        // A raw SRV can alias another view of title memory. Reject buffer
        // writes and atomics throughout; mesh exports and LDS operations
        // outside the region are preserved in place.
        if self.0.stores_to_buffers() {
            return runs;
        }
        let uses = self.uses();
        for (block, b) in self.0.blocks.iter().enumerate() {
            let mut i = 0;
            while i < b.body.len() {
                let Some((source, read, n)) = self.mesh_word(&b.body[i..], &uses) else {
                    i += 1;
                    continue;
                };
                let start = i;
                i += n;
                let mut reads = vec![read];
                while let Some((other, read, n)) = self.mesh_word(&b.body[i..], &uses) {
                    if source != other {
                        break;
                    }
                    reads.push(read);
                    i += n;
                }
                // Amortise the uniform branch over several vector reads.
                if reads.len() < 6 || self.mesh_source(source).is_none() {
                    continue;
                }
                let mut words = &reads[..];
                let mut loads = 0;
                while !words.is_empty() {
                    words = &words[width(words)..];
                    loads += 1;
                }
                if loads * 10 <= reads.len() * 7 {
                    runs.push(Run {
                        block,
                        region: start..i,
                        source,
                        reads,
                    });
                }
            }
        }
        runs
    }
}

impl Module {
    pub(in crate::emit) fn mesh_rows(&mut self, passes: u32) {
        if passes & REQUIRED == REQUIRED && selected(by_hash::current_hash()) {
            self.group_mesh_rows();
        }
    }

    fn group_mesh_rows(&mut self) -> usize {
        let runs = Check(self).mesh_runs();
        let count = runs.len();
        // A block may contain independent runs. Split back-to-front to
        // preserve the original indices of every earlier region.
        for run in runs.into_iter().rev() {
            let max = run.reads.iter().map(|r| r.offset).max().unwrap();
            let bias = run.source.bias;
            let Arms {
                fast,
                cold,
                join,
                body,
            } = self.row_arms(run.block, run.region, bias, max, true);
            let mut words = &run.reads[..];
            let mut original = body.into_iter();
            while !words.is_empty() {
                let n = width(words);
                let start = words[0].offset;
                let addr = if start == 0 {
                    bias
                } else {
                    let k = self.i32(start);
                    self.bin(fast, Bin::Add, bias, k)
                };
                // Preserve the original raw SRV, undefined structure offset
                // and four-byte alignment. Raw SRV bounds remain per dword.
                let load = self.insts[words[0].raw as usize].clone();
                let Op::Call(f, mut args) = load.op else {
                    unreachable!()
                };
                args[2] = addr;
                args[4] = self.i8((1u8 << n) - 1);
                let packed = self.push(fast, load.ty, Op::Call(f, args));
                for (lane, word) in words[..n].iter().enumerate() {
                    // Move the scalar bounds arithmetic and original load
                    // to the fallback verbatim. Keep the extract's SSA id
                    // for the scalar join so existing consumers stay valid.
                    for i in original.by_ref() {
                        if i == word.extract {
                            break;
                        }
                        self.blocks[cold].body.push(i);
                    }
                    let a = self.extract(fast, packed, lane as u32);
                    let b = self.extract(cold, V::Inst(word.raw), 0);
                    self.insts[word.extract as usize].op = Op::Phi(vec![(a, fast), (b, cold)]);
                    self.blocks[join].phis.push(word.extract);
                }
                words = &words[n..];
            }
            debug_assert_eq!(original.len(), 0);
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{
        bitcode::{Attr, Term},
        shader::{SLOT_TABLES, Shader},
    };

    const OFFSETS: [u32; 10] = [0, 4, 8, 12, 24, 28, 32, 72, 76, 116];

    fn raw(s: &mut Shader, h: V, a: V, mask: u8) -> V {
        let args = [h, a, s.m.undef(s.t.i32), s.m.i8(mask), s.m.i32(4)];
        s.op(
            s.entry,
            "rawBufferLoad.f32",
            Attr::ReadOnly,
            s.t.res_ret,
            139,
            &args,
        )
    }

    fn fixture(change: &str, runs: usize) -> (Shader, V) {
        let mut s = Shader::new(false);
        let b = s.entry;
        let (zero, no, two) = (s.m.i32(0), s.m.bool(false), s.m.i32(2));
        let kind = s.m.i8(2);
        let binding = s.m.aggregate(s.t.bind, &[zero, zero, zero, kind]);
        let id = s.op(
            b,
            "createHandleFromBinding",
            Attr::ReadNone,
            s.t.handle,
            217,
            &[binding, zero, no],
        );
        let user = s.annotate(b, id, 13, 64);
        let data = s.op(
            b,
            "cbufferLoadLegacy.i32",
            Attr::ReadOnly,
            s.t.cbuf_ret,
            59,
            &[user, two],
        );
        let ptr = s.m.extract(b, data, 1);
        let offset = s.m.i32(if change == "slot" { 256 } else { 128 });
        let addr = s.m.bin(b, Bin::Add, ptr, offset);
        let five = s.m.i32(5);
        let idx = s.m.bin(b, Bin::LShr, addr, five);
        let idx = s.m.bin(b, Bin::Shl, idx, two);
        let table = s.root_srv_handle(SLOT_TABLES);
        let load = raw(&mut s, table, idx, 1);
        let x = s.m.extract(b, load, 0);
        let word = s.m.cast(b, Cast::Bitcast, x, s.t.i32);
        let high = s.m.i32(31);
        let inline = s.m.bin(b, Bin::LShr, word, high);
        let shared = s.m.cmp(b, pred::NE, inline, zero);
        let direct = s.m.i32(606783);
        let index = s.m.select(b, shared, direct, word);
        let four = s.m.i32(4);
        let shifted = s.m.bin(b, Bin::Shl, word, four);
        let cap = s.m.i32(999999);
        let index = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[index, cap]);
        let varying = s.m.bool(change == "varying");
        let id = s.op(
            b,
            "createHandleFromHeap",
            Attr::ReadNone,
            s.t.handle,
            218,
            &[index, no, varying],
        );
        let h = s.annotate(b, id, 11, 0);
        let last = s.m.i32(2_097_151);
        let idx = s.op(b, "binary.i32", Attr::ReadNone, s.t.i32, 40, &[word, last]);
        let addr = s.m.bin(b, Bin::Shl, idx, two);
        let shifts = s.root_srv_handle(if change == "shifts" {
            SLOT_TABLES
        } else {
            SLOT_SHIFTS
        });
        let load = raw(&mut s, shifts, addr, 1);
        let x = s.m.extract(b, load, 0);
        let shift = s.m.cast(b, Cast::Bitcast, x, s.t.i32);
        let bias = s.m.select(b, shared, shifted, shift);
        let mut values = Vec::new();
        let mut addresses = Vec::new();
        for run in 0..runs {
            if run > 0 {
                let mask = s.m.i32(9);
                s.op(b, "barrier", Attr::NoDuplicate, s.t.void, 80, &[mask]);
            }
            for (i, offset) in OFFSETS.into_iter().enumerate() {
                if i == 5 && change == "barrier" {
                    let mask = s.m.i32(9);
                    s.op(b, "barrier", Attr::NoDuplicate, s.t.void, 80, &[mask]);
                }
                let offset = offset + run as u32 * 256;
                let byte = if offset == 0 {
                    bias
                } else {
                    let lit = s.m.i32(offset);
                    let sum = s.m.bin(b, Bin::Add, lit, bias);
                    let overflow = s.m.cmp(b, pred::IULT, sum, bias);
                    let fallback = if i == 4 && change == "carry" {
                        zero
                    } else {
                        lit
                    };
                    s.m.select(b, overflow, fallback, sum)
                };
                addresses.push(byte);
                let mask = if i == 4 && change == "mask" { 3 } else { 1 };
                let data = raw(&mut s, h, byte, mask);
                values.push(s.m.extract(b, data, 0));
            }
        }
        if change == "alias" {
            let undef = s.m.undef(s.t.i32);
            let one = s.m.i8(1);
            s.op(
                b,
                "rawBufferStore.i32",
                Attr::NoUnwind,
                s.t.void,
                140,
                &[h, zero, undef, zero, undef, undef, undef, one, four],
            );
        }
        if change == "cross" {
            s.m.bin(b, Bin::Or, addresses[4], zero);
        }
        let mut acc = values[0];
        for &v in &values[1..] {
            acc = s.m.bin(b, Bin::Add, acc, v);
        }
        let bits = s.m.cast(b, Cast::Bitcast, acc, s.t.i32);
        let cond = s.m.cmp(b, pred::NE, bits, zero);
        let a = s.m.new_block();
        let other = s.m.new_block();
        s.m.terminate(b, Term::CondBr(cond, a, other));
        s.m.terminate(a, Term::Ret);
        s.m.terminate(other, Term::Ret);
        (s, bias)
    }

    #[test]
    fn only_pinned_mesh_producers_are_candidates() {
        assert!(PROGRAMS.windows(2).all(|p| p[0] < p[1]));
        assert!(!selected(0x3a08_7a87_f2a2_ad3c));
        assert!(!selected(0x87df_9971_1607_dd60));
    }

    #[test]
    fn surviving_words_keep_holes_partial_vectors_and_independent_bounds() {
        let (mut s, bias) = fixture("", 2);
        let m = &mut s.m;
        m.optimise(REQUIRED);
        assert_eq!(m.group_mesh_rows(), 2);
        let mut b = s.entry;
        for run in 0..2 {
            let Some(Term::CondBr(guard, fast, cold)) = m.term(b) else {
                panic!()
            };
            let check = Check(m);
            let &Op::Bin(Bin::And, bound, align) = check.op(guard).unwrap() else {
                panic!()
            };
            let &Op::Cmp(pred::IULE, source, limit) = check.op(bound).unwrap() else {
                panic!()
            };
            let &Op::Cmp(pred::EQ, low, zero) = check.op(align).unwrap() else {
                panic!()
            };
            assert_eq!(check.k(zero), Some(0));
            assert_eq!(check.bin(low, Bin::And, 3), Some(bias));
            assert_eq!(source, bias);
            let limit = check.k(limit).unwrap();
            let offsets = OFFSETS.map(|x| x + run * 256);
            assert_eq!(limit, RAW_BYTE_LIMIT - offsets[9]);
            let mut hot = Vec::new();
            let mut masks = Vec::new();
            for &i in &m.blocks[fast].body {
                let Some(args) = check.call(V::Inst(i), "dx.op.rawBufferLoad.f32", 139) else {
                    continue;
                };
                let mut off = 0;
                if args[1] != bias {
                    let &Op::Bin(Bin::Add, src, k) = check.op(args[1]).unwrap() else {
                        panic!()
                    };
                    assert_eq!(src, bias);
                    off = check.k(k).unwrap();
                }
                let mask = m.int_k(args[3]).unwrap().1;
                masks.push(mask);
                hot.extend((0..mask.count_ones()).map(|i| off + i * 4));
            }
            assert_eq!(masks, [15, 7, 3, 1]);
            assert_eq!(hot, offsets);
            let mut body = &m.blocks[cold].body[..];
            let uses = check.uses();
            let mut fallback = Vec::new();
            while !body.is_empty() {
                let (src, read, n) = check.mesh_word(body, &uses).unwrap();
                assert_eq!(src.bias, bias);
                fallback.push(read.offset);
                body = &body[n..];
            }
            assert_eq!(fallback, offsets);
            for shift in [
                0,
                1,
                4,
                12,
                128,
                limit - 4,
                limit,
                limit + 4,
                RAW_BYTE_LIMIT,
                0xffff_fff0,
            ] {
                let fast = shift & 3 == 0 && shift <= limit;
                for end in [
                    shift,
                    shift.saturating_add(4),
                    shift.saturating_add(28),
                    RAW_BYTE_LIMIT + 4,
                ] {
                    let read = |addr: u32| (addr < end).then_some(addr);
                    for (i, k) in offsets.into_iter().enumerate() {
                        let expected = k.checked_add(shift).unwrap_or(k).min(RAW_BYTE_LIMIT);
                        let word = if fast {
                            hot[i] + shift
                        } else {
                            let k = fallback[i];
                            let sum = k.wrapping_add(shift);
                            (if sum < shift { k } else { sum }).min(RAW_BYTE_LIMIT)
                        };
                        assert_eq!(read(word), read(expected));
                    }
                }
            }
            let Some(Term::Br(join)) = m.term(fast) else {
                panic!()
            };
            assert!(matches!(m.term(cold),Some(Term::Br(to)) if to==join));
            assert_eq!(m.blocks[join].phis.len(), OFFSETS.len());
            b = join;
        }
        assert!(matches!(m.term(b), Some(Term::CondBr(..))));
        assert!(!m.write().is_empty());
    }

    #[test]
    fn incompatible_or_escaping_reads_stay_scalar() {
        for change in [
            "alias", "cross", "carry", "mask", "shifts", "slot", "varying", "barrier",
        ] {
            let (mut s, _) = fixture(change, 1);
            let before = s.m.write();
            assert_eq!(s.m.group_mesh_rows(), 0, "{change}");
            assert_eq!(s.m.write(), before, "{change}");
        }
    }
}
