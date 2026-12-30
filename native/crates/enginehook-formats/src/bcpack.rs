// VINT, 2026-12-30. AVX2 BCPack lane scheduler.
use std::fmt;

#[path = "bcpack_bc2_tables.rs"]
mod bc2_tables;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub &'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BCPack: {}", self.0)
    }
}

impl std::error::Error for Error {}

const MODELS: usize = 128;
const BUCKETS: usize = 9;
const HISTORY: usize = 256;
const DICTIONARY: usize = 255;
const STRIP: usize = 256;
const LOW: u32 = 1 << 24;
const ROUND_BYTES: usize = 8;
const NONE: i16 = -1;

pub const TABLES_SIZE: usize = MODELS * BUCKETS * 2
    + 256
    + 64
    + 256
    + 64
    + 64
    + 512 * 2
    + DICTIONARY * (6 + 16 + 8 + 32 + 2 + 16 + 4 + 32 + 25 + 33 + 50 + 66);

const SPREAD4: [u8; 16] = {
    let mut t = [0u8; 16];
    let mut v = 0usize;
    while v < 16 {
        let mut out = 0u8;
        let mut k = 0;
        while k < 4 {
            out |= (((v >> k) & 1) as u8) << (2 * k);
            k += 1;
        }
        t[v] = out;
        v += 1;
    }
    t
};

const SPREAD8: [u16; 256] = {
    let mut t = [0u16; 256];
    let mut v = 0usize;
    while v < 256 {
        let lo = SPREAD4[v & 15] as u16;
        let hi = SPREAD4[v >> 4] as u16;
        t[v] = lo | (hi << 8);
        v += 1;
    }
    t
};

const NIBBLES: [[i8; 2]; 256] = {
    let mut t = [[0i8; 2]; 256];
    let mut b = 0usize;
    while b < 256 {
        let mut even = 0u8;
        let mut odd = 0u8;
        let mut k = 0;
        while k < 4 {
            even |= (((b >> (2 * k)) & 1) as u8) << k;
            odd |= (((b >> (2 * k + 1)) & 1) as u8) << k;
            k += 1;
        }
        let ze = ((even >> 1) as i8) ^ -((even & 1) as i8);
        let zo = ((odd >> 1) as i8) ^ -((odd & 1) as i8);
        t[b] = [ze, zo];
        b += 1;
    }
    t
};

const M3_LO2: u64 = 0o3333_3333_3333_3333;
const M3_HI1: u64 = 0o4444_4444_4444_4444;
const M3_LSB: u64 = 0o1111_1111_1111_1111;

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct BucketEntry {
    recip: u64,
    eff_start: u16,
    eff_freq: u16,
    last_slot: u16,
    base_sym: u8,
    _pad: u8,
}

#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct ModelTable {
    buckets: [BucketEntry; 16],
    slot_hi: [u8; 256],
}

impl Default for ModelTable {
    fn default() -> Self {
        Self {
            buckets: [BucketEntry::default(); 16],
            slot_hi: [0; 256],
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Ctrl7Meta {
    ctrl: u16,
    header_bits: u16,
    anchor_mask: u16,
    header_len: u8,
    mode: u8,
    subsets: u8,
    columns: u8,
    has_pbits: bool,
    idx_bits: [u8; 2],
    prec: [u8; 4],
    order: [u8; 4],
}

#[derive(Clone, Copy, Default)]
struct Bc1Entry {
    ep: [u8; 6],
    ix: u32,
}

#[derive(Clone, Copy, Default)]
struct Bc3Entry {
    ep: [u8; 8],
    ix_a: u64,
    ix_c: u32,
}

#[derive(Clone, Copy, Default)]
struct Bc4Entry {
    ep: [u8; 2],
    ix: u64,
}

#[derive(Clone, Copy, Default)]
struct Bc5Entry {
    ep: [u8; 4],
    ix0: u64,
    ix1: u64,
}

#[derive(Clone, Copy, Default)]
struct Bc6Ep {
    e: [[u16; 3]; 4],
}

#[derive(Clone, Copy, Default)]
struct Bc6Ix {
    mode: u8,
    ix: [i16; 16],
}

#[derive(Clone, Copy, Default)]
struct Bc7Ep {
    ctrl: u16,
    rows: [[u16; 8]; 3],
}

#[derive(Clone, Copy, Default)]
struct Bc7Ix {
    bits: [u8; 2],
    ix: [[i16; 16]; 2],
}

fn alloc_boxed_array<T: Default, const N: usize>() -> Box<[T; N]> {
    let mut v = Vec::with_capacity(N);
    v.resize_with(N, T::default);
    match v.into_boxed_slice().try_into() {
        Ok(boxed) => boxed,
        Err(_) => unreachable!(),
    }
}

pub struct Tables {
    models: Box<[ModelTable; MODELS]>,
    rank1_quad: [u16; 256],
    rank3a_pair: [u8; 64],
    rank3c_quad: [u16; 256],
    rank4_pair: [u8; 64],
    rank5_pair: [u8; 64],
    ctrl7_meta: Box<[Ctrl7Meta; 512]>,
    bc1: Vec<Bc1Entry>,
    bc3: Vec<Bc3Entry>,
    bc4: Vec<Bc4Entry>,
    bc5: Vec<Bc5Entry>,
    bc6: Vec<(Bc6Ep, Bc6Ix)>,
    bc7: Vec<(Bc7Ep, Bc7Ix)>,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.0.split_at(N);
        self.0 = rest;
        head.try_into().unwrap_or([0; N])
    }
    fn u8(&mut self) -> u8 {
        self.bytes::<1>()[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.bytes())
    }
}

#[inline]
fn pack_quad_table(rank: &[u8; 256]) -> [u16; 256] {
    let mut out = [0u16; 256];
    for i in 0..256 {
        let v = rank[i];
        out[i] = u16::from(v & 0x0f) | (u16::from(v & 0xf0) << 4);
    }
    out
}

#[inline]
fn pack_pair_table(rank: &[u8; 64]) -> [u8; 64] {
    let mut out = [0u8; 64];
    for i in 0..64 {
        let v = rank[i];
        out[i] = (v & 7) | ((v >> 4 & 7) << 3);
    }
    out
}

#[inline]
fn pack_ix2(ix: &[u8]) -> u32 {
    let mut out = 0u32;
    for (p, &v) in ix.iter().take(16).enumerate() {
        out |= u32::from(v & 3) << (2 * p);
    }
    out
}

#[inline]
fn pack_ix3(ix: &[u8]) -> u64 {
    let mut out = 0u64;
    for (p, &v) in ix.iter().take(16).enumerate() {
        out |= u64::from(v & 7) << (3 * p);
    }
    out
}

fn build_ctrl7_meta(ctrl: u16) -> Ctrl7Meta {
    if ctrl == 0 {
        return Ctrl7Meta::default();
    }
    let mode = ctrl & 7;
    let subsets = (ctrl & 0xff) >> 6;
    let part = usize::from((ctrl >> 8) & 63);
    let rot = rotation(ctrl);
    let prec = bc7_precision(ctrl);
    let columns = if prec[3] > 0 { 8 } else { 6 };
    let mut order = [0u8, 1, 2, 3];
    if rot != 0 {
        order.swap(3, rot - 1);
    }
    let anchor_mask = match subsets {
        2 => 1u16 | (1u16 << ANCHOR2[part]),
        3 => 1u16 | (1u16 << ANCHOR3A[part]) | (1u16 << ANCHOR3B[part]),
        _ => 1u16,
    };
    let mut header_bits = 1u16 << mode;
    let mut header_len = (mode + 1) as u8;
    match mode {
        0 => {
            header_bits |= ((part as u16) & 0xf) << header_len;
            header_len += 4;
        }
        1 | 2 | 3 | 7 => {
            header_bits |= ((part as u16) & 0x3f) << header_len;
            header_len += 6;
        }
        4 => {
            header_bits |= ((rot as u16) & 3) << header_len;
            header_len += 2;
            header_bits |= ((ctrl >> 5) & 1) << header_len;
            header_len += 1;
        }
        5 => {
            header_bits |= ((rot as u16) & 3) << header_len;
            header_len += 2;
        }
        _ => {}
    }
    Ctrl7Meta {
        ctrl,
        header_bits,
        anchor_mask,
        header_len,
        mode: mode as u8,
        subsets: subsets as u8,
        columns,
        has_pbits: pbits(mode),
        idx_bits: BC7_INDEX[usize::from(mode)],
        prec,
        order,
    }
}

impl Tables {
    pub fn builtin() -> Result<Tables, Error> {
        Tables::parse(include_bytes!("bcpack-tables.bin"))
    }

    pub fn parse(bytes: &[u8]) -> Result<Tables, Error> {
        if bytes.len() != TABLES_SIZE {
            return Err(Error("table file has the wrong size"));
        }
        let mut r = Reader(bytes);
        let mut models = alloc_boxed_array::<ModelTable, MODELS>();

        for m in 0..MODELS {
            let mut f = [0u32; BUCKETS];
            for v in &mut f {
                *v = u32::from(r.u16());
            }
            let used = m / 16 + 2;
            let mut st = [0u32; BUCKETS + 1];
            let mut rec = [0u64; BUCKETS];
            let mut at = 0u32;
            for b in 0..used {
                if f[b] == 0 {
                    return Err(Error("a model has an empty bucket"));
                }
                st[b] = at;
                rec[b] = (1u64 << 32).div_ceil(u64::from(f[b]));
                at += f[b] << b.saturating_sub(1);
            }
            if at != 1 << 16 {
                return Err(Error("a model does not tile 65536"));
            }
            st[used..].fill(1 << 16);

            let mt = &mut models[m];
            mt.buckets[0] = BucketEntry {
                recip: 0,
                eff_start: 1,
                eff_freq: (f[0] - 1) as u16,
                last_slot: (st[1] - 1) as u16,
                base_sym: 0,
                _pad: 0,
            };
            for b in 1..used {
                mt.buckets[b] = BucketEntry {
                    recip: rec[b],
                    eff_start: st[b] as u16,
                    eff_freq: f[b] as u16,
                    last_slot: (st[b + 1] - 1) as u16,
                    base_sym: (1u32 << (b - 1)) as u8,
                    _pad: 0,
                };
            }
            for b in used..16 {
                mt.buckets[b].last_slot = u16::MAX;
            }
            for (hi, b) in mt.slot_hi.iter_mut().enumerate() {
                let first = (hi as u32) << 8;
                *b = st[1..].iter().filter(|&&s| s <= first).count() as u8;
            }
        }

        let rank1_quad = pack_quad_table(&r.bytes());
        let rank3a_pair = pack_pair_table(&r.bytes());
        let rank3c_quad = pack_quad_table(&r.bytes());
        let rank4_pair = pack_pair_table(&r.bytes());
        let rank5_pair = pack_pair_table(&r.bytes());

        let mut ctrl7_meta = alloc_boxed_array::<Ctrl7Meta, 512>();
        for meta in ctrl7_meta.iter_mut() {
            *meta = build_ctrl7_meta(r.u16());
        }

        let mut bc1 = Vec::with_capacity(DICTIONARY);
        for _ in 0..DICTIONARY {
            let ep: [u8; 6] = r.bytes();
            let ix: [u8; 16] = r.bytes();
            bc1.push(Bc1Entry {
                ep,
                ix: pack_ix2(&ix),
            });
        }

        let mut bc3 = Vec::with_capacity(DICTIONARY);
        for _ in 0..DICTIONARY {
            let ep: [u8; 8] = r.bytes();
            let ix: [u8; 32] = r.bytes();
            bc3.push(Bc3Entry {
                ep,
                ix_a: pack_ix3(&ix[..16]),
                ix_c: pack_ix2(&ix[16..]),
            });
        }

        let mut bc4 = Vec::with_capacity(DICTIONARY);
        for _ in 0..DICTIONARY {
            let ep: [u8; 2] = r.bytes();
            let ix: [u8; 16] = r.bytes();
            bc4.push(Bc4Entry {
                ep,
                ix: pack_ix3(&ix),
            });
        }

        let mut bc5 = Vec::with_capacity(DICTIONARY);
        for _ in 0..DICTIONARY {
            let ep: [u8; 4] = r.bytes();
            let ix: [u8; 32] = r.bytes();
            bc5.push(Bc5Entry {
                ep,
                ix0: pack_ix3(&ix[..16]),
                ix1: pack_ix3(&ix[16..]),
            });
        }

        let bc6 = (0..DICTIONARY)
            .map(|_| {
                r.u8();
                let mut ep = Bc6Ep::default();
                for v in ep.e.as_flattened_mut() {
                    *v = r.u16();
                }
                let mut ix = Bc6Ix {
                    mode: r.u8(),
                    ..Default::default()
                };
                for v in &mut ix.ix {
                    *v = r.u16() as i16;
                }
                (ep, ix)
            })
            .collect();

        let bc7 = (0..DICTIONARY)
            .map(|_| {
                let mut ep = Bc7Ep {
                    ctrl: r.u16(),
                    ..Default::default()
                };
                for v in ep.rows.as_flattened_mut() {
                    *v = r.u16();
                }
                let mut ix = Bc7Ix {
                    bits: [r.u8(), r.u8()],
                    ..Default::default()
                };
                for v in ix.ix.as_flattened_mut() {
                    *v = r.u16() as i16;
                }
                (ep, ix)
            })
            .collect();

        Ok(Tables {
            models,
            rank1_quad,
            rank3a_pair,
            rank3c_quad,
            rank4_pair,
            rank5_pair,
            ctrl7_meta,
            bc1,
            bc3,
            bc4,
            bc5,
            bc6,
            bc7,
        })
    }
}

pub fn decode(bc: u8, src: &[u8], dst: &mut [u8], tables: &Tables) -> Result<(), Error> {
    let block = match bc {
        1 | 4 => 8,
        2 | 3 | 5 | 6 | 7 => 16,
        _ => return Err(Error("unsupported BC format")),
    };
    if dst.is_empty() || !dst.len().is_multiple_of(block) {
        return Err(Error("destination is not a whole number of blocks"));
    }
    match bc {
        1 => decode_bc1(src, dst, tables),
        2 => decode_bc2(src, dst, tables),
        3 => decode_bc3(src, dst, tables),
        4 => decode_bc4(src, dst, tables),
        5 => decode_bc5(src, dst, tables),
        6 => decode_bc6(src, dst, tables),
        _ => decode_bc7(src, dst, tables),
    }
}

#[cfg(target_arch = "x86_64")]
mod avx2;
mod lanes;
mod bc1_5;
mod bc7;
mod bc6;
use self::lanes::*;
use self::bc1_5::*;
use self::bc7::*;
use self::bc6::*;

#[cfg(test)]
mod tests;
