//! The search for an object in the table of the frame's draw data ends when
//! the object is not there (`fix_draw_search`).
//!
//! The table has groups of 144 bytes: 16 control bytes, then 16 entries of 8. A
//! search goes from group to group until an entry matches; the walk of the
//! recorded draws is the one of the table's searches that never looks for the
//! control byte 0x80, "never used", after which the object cannot come. For an
//! object that left the table it goes round for ever. Our stub stands where
//! that search moves on to the next group and makes the test its siblings make
//! (`vpsignb` of the bytes with themselves leaves only 0x80 negative): with
//! such a byte in the group the function leaves by its own epilogue, as it does
//! for an entry without data; the draw's data is not set for that frame.

/// The stub: `rax` the group, `rdx` the table's groups; `r11`, `xmm1` and the
/// flags are rewritten by the next round before they are read. It ends with
/// the displaced `inc eax` and the jump back to `round`, or goes to `leave`.
pub(super) fn stub(round: usize, leave: usize) -> Vec<u8> {
    let mut code = vec![
        0x4C, 0x8D, 0x1C, 0xC0, // lea r11, [rax+rax*8]
        0x49, 0xC1, 0xE3, 0x04, // shl r11, 4
        0xC4, 0xA1, 0x7A, 0x6F, 0x0C, 0x1A, // vmovdqu xmm1, [rdx+r11]
        0xC4, 0xE2, 0x71, 0x08, 0xC9, // vpsignb xmm1, xmm1, xmm1
        0xC5, 0x79, 0xD7, 0xD9, // vpmovmskb r11d, xmm1
        0x45, 0x85, 0xDB, // test r11d, r11d
        0x75, 0x08, // jne +8
        0xFF, 0xC0, // inc eax
        0xFF, 0x25, 8, 0, 0, 0, // jmp [44]
        0xFF, 0x25, 10, 0, 0, 0, // jmp [52]
        0xCC, 0xCC,
    ];
    for to in [round, leave] {
        code.extend_from_slice(&(to as u64).to_le_bytes());
    }
    code
}
