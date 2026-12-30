//! Which interface programs the title's own code can select, and under which
//! blends.
//!
//! A program has a number, made of bits. The title's code reaches a number in
//! five ways, repeated here with the title's own arithmetic: the normal draw,
//! the draws of one effect, the numbers written in the code, the seven fill
//! handlers and the filters. A number none of them makes is never drawn.

use std::collections::HashMap;

/// With which blends a program is drawn. The title sets the multiply bit of the
/// normal draw exactly for the two multiply blends, so a number only that draw
/// makes tells its blends; any other source tells nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// No code makes the number.
    Never,
    /// Only the normal draw, without the multiply bit.
    Plain,
    /// Only the normal draw, with it.
    Multiply,
    /// Every blend.
    Any,
}

impl Use {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Never, one) | (one, Self::Never) => one,
            (one, same) if one == same => one,
            _ => Self::Any,
        }
    }
}

/// The renderer's flag word (HAL `+0x214`) as the draw completes it.
mod flag {
    pub const MULTIPLY: u32 = 1;
    pub const ALPHA_WRITE: u32 = 4;
    pub const TEXTURED: u32 = 8;
    pub const EDGE: u32 = 0x40;
    pub const DISTANCE: u32 = 0x100;
}

/// The number's bits of the flag word `flags`.
const fn bits(flags: u32) -> u32 {
    flags << 1 & 2 | flags << 9 & 0x400 | flags << 3 & 0x80 | flags >> 3 & 0x10 | flags << 10 & 0x4_0000
}

/// The flag words the renderer can hold: two bits are never written, and the
/// two lowest never stand together.
fn words(end: u32) -> impl Iterator<Item = u32> {
    (0..end).filter(|e| e & (flag::ALPHA_WRITE | flag::EDGE) == 0 && e & 3 != 3)
}

/// The base number of each fill of the normal draw: fill, number.
const FILLS: [(u32, u32); 11] = [
    (0, 0x80_0000),
    (3, 0x1001),
    (4, 0x1005),
    (5, 1),
    (6, 5),
    (7, 0x2001),
    (8, 0x2005),
    (9, 0x101),
    (10, 0x105),
    (11, 0x90_0000),
    (12, 0x88_0000),
];
/// The number's part for one shape, a batch, and instances.
const BATCHES: [u32; 3] = [0, 8, 0x40];

/// The numbers the title's code writes itself (the clears, the plain
/// rectangle and its batch, the text layer) and the one of filter type 11.
const DIRECT: [u32; 7] = [0x80_0000, 0x80_0008, 0xC0_0000, 1, 9, 0xA, 4];

/// The fill handlers' tables: a pair each, the second with the texture bit.
const HANDLERS: [u32; 13] = [
    0x340_4000, 0x340_4004, 0x340_4100, 0x340_4104, 0x340_0020, 0x340_0024, 0x340_0120, 0x340_0124, 0x340_0000,
    0x340_0004, 0x340_0100, 0x340_0104, 0x3C0_0000,
];
/// The live picture's one number.
const LIVE: u32 = 0x400_0000;
/// The depth-tested fills' table: with and without texture, single or batch.
const DEPTH_TESTED: [u32; 12] = [
    0x40_5000, 0x40_5004, 0x40_4000, 0x40_4004, 0x40_4100, 0x40_4104, 0x40_1020, 0x40_1024, 0x40_0020, 0x40_0024,
    0x40_0120, 0x40_0124,
];
/// The two of them an effect draws with both texture bits, in one batch.
const DEPTH_TESTED_EFFECT: [u32; 2] = [0x40_4000 | 0x200 | 8, 0x40_0020 | 0x200 | 8];

/// The shadow filters' base numbers, in the title's order.
const SHADOWS: [u32; 5] = [0x1C0_0000, 0x1C0_0000, 0x1C6_0000, 0x1C1_0000, 0x1C4_8000];

/// Every number the title's code makes, with its blends.
pub fn selectable() -> HashMap<u32, Use> {
    let mut found = HashMap::new();
    let mut add = |number: u32, how: Use| {
        let slot = found.entry(number).or_insert(Use::Never);
        *slot = slot.and(how);
    };
    for flags in words(0x200) {
        for batch in BATCHES {
            let distance = flags & flag::DISTANCE != 0;
            if distance && (flags & 0x93 != 0 || batch != 0) {
                continue;
            }
            for (fill, base) in FILLS {
                // The draw adds the distance bit for one fill only.
                if distance && fill != 6 {
                    continue;
                }
                let flags = match fill {
                    12 => flags | flag::TEXTURED,
                    0 => flags & !(flag::TEXTURED | flag::EDGE),
                    _ => flags,
                };
                let texture = u32::from(fill != 12 && flags & flag::TEXTURED != 0);
                let how = if flags & flag::MULTIPLY != 0 { Use::Multiply } else { Use::Plain };
                add(base + texture + batch + bits(flags), how);
            }
        }
    }
    for flags in words(0x100) {
        add(1 + 0x208 + bits(flags), Use::Any);
    }
    for number in DIRECT.into_iter().chain([LIVE]).chain(DEPTH_TESTED_EFFECT) {
        add(number, Use::Any);
    }
    for number in HANDLERS {
        add(number, Use::Any);
        add(number | 1, Use::Any);
    }
    for number in DEPTH_TESTED {
        for texture in [0, 1] {
            add(number | texture, Use::Any);
            add((number | texture) + 8, Use::Any);
        }
    }
    // The filters: multiply and alpha of the source, then their own bits.
    for source in [0, 2, 0x20, 0x22] {
        add(0x140_0000 + source, Use::Any);
        for size in [0, 0x200, 0x400] {
            add(0x200_0000 + size + (source & 0x20), Use::Any);
        }
        for inner in [0, 0x8_0000] {
            add(0x180_0000 + inner + source, Use::Any);
        }
        for (kind, base) in SHADOWS.into_iter().enumerate() {
            for state in 0..0x100u32 {
                let shape = if state & 0x20 != 0 {
                    if kind >= 2 { 0x2000 } else { 0x1000 }
                } else if state & 0x80 != 0 || (kind == 0 && state & 0x50 == 0x40) {
                    0x800
                } else {
                    0
                };
                let knock = if state & 0x50 != 0 { 0x4000 } else { 0 };
                add((base | shape) + knock + source, Use::Any);
            }
        }
    }
    found
}
