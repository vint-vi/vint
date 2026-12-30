//! The measuring build's pool census (`pool_census.rs`): its stub and its
//! line.

use super::pool_census::{self, CLASSES};

/// `add rdx, 0FFh; shr rdx, 8; shl rdx, 4`: the product stub without `ret`.
const ROUNDING: [u8; 15] = [0x48, 0x81, 0xC2, 0xFF, 0x00, 0x00, 0x00, 0x48, 0xC1, 0xEA, 0x08, 0x48, 0xC1, 0xE2, 0x04];

#[test]
fn the_census_stub_saves_counts_rounds_and_jumps_back() {
    let stub = pool_census::stub_for(0x1122_3344_5566_7788, 0x1_400F_9F19, &ROUNDING);
    // push rax; push rcx; mov rax, stats.
    assert_eq!(&stub[..4], &[0x50, 0x51, 0x48, 0xB8]);
    assert_eq!(&stub[4..12], &0x1122_3344_5566_7788u64.to_le_bytes());
    // Three locked adds (requests, ours at +0x10, the title's at +8).
    let locked = stub.windows(2).filter(|pair| pair == &[0xF0, 0x48]).count();
    assert_eq!(locked, 3);
    // pop rcx; pop rax; the rounding; jmp [rip+0] back past the 8 bytes.
    let tail = stub.len() - 14 - ROUNDING.len();
    assert_eq!(&stub[tail - 2..tail], &[0x59, 0x58]);
    assert_eq!(&stub[tail..tail + ROUNDING.len()], &ROUNDING);
    assert_eq!(&stub[stub.len() - 14..stub.len() - 8], &[0xFF, 0x25, 0, 0, 0, 0]);
    assert_eq!(&stub[stub.len() - 8..], &0x1_400F_9F19u64.to_le_bytes());
    assert_eq!(stub.len(), 112);
}

#[test]
fn the_line_shows_the_seconds_mix_and_the_occupancy() {
    let before = vec![[0u64; 3]; CLASSES];
    let mut now = vec![[0u64; 3]; CLASSES];
    // 10 requests of 208 bytes (13 units -> 16), 4 of 32 bytes (2 -> 16),
    // 1 of 4 KiB + 1 (257 -> 272).
    now[0] = [14, 10 * 13 + 4 * 2, 14 * 16];
    now[8] = [1, 257, 272];
    let text = pool_census::line(&before, &now, Some((900, 1000)), 950);
    assert_eq!(
        text,
        "constants-pool requests=15 title_units=395 our_units=496 ratio=1.26 live=900/1000(90.0%) peak=950(95.0%) \
         classes=[1:14/138/224][9+:1/257/272]"
    );
    let empty = pool_census::line(&before, &before, None, 0);
    assert_eq!(empty, "constants-pool requests=0 title_units=0 our_units=0 ratio=0.00 live=none classes=");
}
