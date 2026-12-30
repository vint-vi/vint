//! The title's loop that writes a top-level build's instance descriptors, as
//! our own.

use std::arch::x86_64::{
    _mm_loadu_ps, _mm_movehl_ps, _mm_movelh_ps, _mm_set_epi64x, _mm_storeu_ps, _mm_storeu_si128, _mm_unpackhi_ps,
    _mm_unpacklo_ps,
};
use std::mem::offset_of;
use std::ptr::addr_of;

use enginehook_contract::refusal::Refusal;

use super::instances::{Layout, SOURCES_NULL};
use crate::xdxr::decode::pc_instance_flags;

/// One source record of the title.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Source {
    /// Four columns of four.
    pub transform: [[f32; 4]; 4],
    /// Instance number and mask, as the descriptor has them.
    pub id: u32,
    pub unused: u32,
    /// The hit group's offset (24 bits), the top-level structures it goes in
    /// (35 bits), the title's flags (5 bits).
    pub word: u64,
    /// The bottom-level structure.
    pub address: u64,
    pub rest: u64,
}

const MEMBER_SHIFT: u32 = 24;
const MEMBER_BITS: u32 = 35;
const FLAGS_SHIFT: u32 = MEMBER_SHIFT + MEMBER_BITS;
const OFFSET_MASK: u32 = (1 << MEMBER_SHIFT) - 1;

/// Bytes of one descriptor (`D3D12_RAYTRACING_INSTANCE_DESC`).
pub const ROW: usize = 64;

/// The descriptor's flags, in their place in its word, for each value of the
/// title's flags.
const FLAGS: [u32; 1 << (u64::BITS - FLAGS_SHIFT)] = {
    let mut all = [0; 1 << (u64::BITS - FLAGS_SHIFT)];
    let mut word = 0;
    while word < all.len() {
        all[word] = match pc_instance_flags(word as u32) {
            Ok(flags) => (flags as u32) << 24,
            Err(_) => panic!("every value of five bits has its flags"),
        };
        word += 1;
    }
    all
};

/// Whether the site row places a source as [`Source`] does.
pub fn is_the_layout(layout: &Layout) -> bool {
    layout.stride == size_of::<Source>()
        && layout.member == offset_of!(Source, word)
        && layout.address == offset_of!(Source, address)
        && (layout.member_shift, layout.member_bits) == (MEMBER_SHIFT, MEMBER_BITS)
}

/// Writes at `to`, one after the other, the descriptor of every source of
/// `request` that goes in the structure it asks for, and puts their
/// structures' addresses in `named`, in the same order. The answer is how many.
///
/// # Safety
/// `request` is laid out as `layout` says, its sources are readable, and `to`
/// has room for a descriptor of each of them.
pub unsafe fn write(request: *const u8, to: *mut u8, layout: &Layout, named: &mut Vec<u64>) -> Result<u32, Refusal> {
    // SAFETY: fields of the request, by this function's contract.
    let (sources, entries, select) = unsafe {
        (
            request.add(layout.sources).cast::<*const Source>().read_unaligned(),
            request.add(layout.entries).cast::<u32>().read_unaligned() & layout.entries_mask,
            request.add(layout.select).cast::<u64>().read_unaligned() & (u64::MAX >> (u64::BITS - MEMBER_BITS)),
        )
    };
    named.clear();
    if entries == 0 {
        return Ok(0);
    }
    if sources.is_null() {
        return Err(SOURCES_NULL);
    }
    named.reserve(entries as usize);
    let mut to = to.cast::<f32>();
    for index in 0..entries as usize {
        // SAFETY: one of the `entries` sources; unaligned reads. `to` has room
        // for one descriptor for each of them. The vector instructions are in
        // every processor the program is built for.
        unsafe {
            let source = sources.add(index);
            let word = addr_of!((*source).word).read_unaligned();
            if (word >> MEMBER_SHIFT) & select == 0 {
                continue;
            }
            let from = addr_of!((*source).transform).cast::<f32>();
            let (x, y) = (_mm_loadu_ps(from), _mm_loadu_ps(from.add(4)));
            let (z, w) = (_mm_loadu_ps(from.add(8)), _mm_loadu_ps(from.add(12)));
            let (xy, zw) = (_mm_unpacklo_ps(x, y), _mm_unpacklo_ps(z, w));
            let last = _mm_movelh_ps(_mm_unpackhi_ps(x, y), _mm_unpackhi_ps(z, w));
            let id = addr_of!((*source).id).read_unaligned();
            let flags = word as u32 & OFFSET_MASK | FLAGS[(word >> FLAGS_SHIFT) as usize];
            let address = addr_of!((*source).address).read_unaligned();
            _mm_storeu_ps(to, _mm_movelh_ps(xy, zw));
            _mm_storeu_ps(to.add(4), _mm_movehl_ps(zw, xy));
            _mm_storeu_ps(to.add(8), last);
            _mm_storeu_si128(to.add(12).cast(), _mm_set_epi64x(address as i64, (u64::from(flags) << 32 | u64::from(id)) as i64));
            to = to.add(ROW / size_of::<f32>());
            named.push(address);
        }
    }
    // As many as the entries at most, which are 26 bits.
    Ok(named.len() as u32)
}

/// Bytes written over the start of the title's loop.
pub const SPAN: usize = 23;

/// `rcx` = the request, `rdx` = the first descriptor, our function by its near
/// jump at `stub`, `ebx` = the descriptors written, then the code after the
/// loop at `exit`; the rest is never executed. `at`: the address these bytes
/// are written at. The title keeps the request in `rsi`, the destination in
/// `r12` and the count in `ebx`, and reads none of `r13`, `r15`, `rbp` and the
/// loop's stack after it.
pub fn call_over_the_loop(at: usize, stub: usize, exit: usize) -> Option<[u8; SPAN]> {
    let mut code = [0xCC; SPAN];
    code[..6].copy_from_slice(&[0x48, 0x89, 0xF1, 0x4C, 0x89, 0xE2]);
    let distance = |end: usize, to: usize| i32::try_from(to as i64 - (at + end) as i64).ok().map(i32::to_le_bytes);
    code[6] = 0xE8;
    code[7..11].copy_from_slice(&distance(11, stub)?);
    code[11..13].copy_from_slice(&[0x89, 0xC3]);
    code[13] = 0xE9;
    code[14..18].copy_from_slice(&distance(18, exit)?);
    Some(code)
}

/// `jmp [rip]` and the address: our function within reach of the title's code.
pub fn near_jump(to: usize) -> [u8; 14] {
    let mut code = [0; 14];
    code[..2].copy_from_slice(&[0xFF, 0x25]);
    code[6..].copy_from_slice(&(to as u64).to_le_bytes());
    code
}

#[cfg(test)]
#[path = "tests/rows.rs"]
mod tests_rows;
