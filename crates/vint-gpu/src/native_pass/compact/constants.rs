//! Shared ABI of the HLSL build and the per-command bounds check.
//! Rows are literal uint4 indices. Preserve duplicates so the builder
//! can also check how many loads use the same entry.
pub(super) struct Reads {
    pub(super) name: &'static str,
    pub(super) table: u8,
    pub(super) entry: u8,
    pub(super) rows: &'static [u16],
}

impl Reads {
    pub(super) fn end(&self) -> u32 {
        (u32::from(*self.rows.last().unwrap()) + 1) * 16
    }
}

pub(super) const FIRST_SRV: u32 = 225;
pub(super) const SPACE: u32 = 1;

pub(super) const TEMPORAL: &[Reads] = &[
    Reads {
        name: "cbMain",
        table: 1,
        entry: 28,
        rows: &[1, 2, 7, 8, 11, 13, 16, 21, 22, 23, 25, 30, 32],
    },
    Reads {
        name: "cbPrevVP",
        table: 1,
        entry: 27,
        rows: &[26, 27, 28, 29],
    },
    Reads {
        name: "cbTile",
        table: 0,
        entry: 123,
        rows: &[157],
    },
    Reads {
        name: "cbTonemap",
        table: 0,
        entry: 120,
        rows: &[9, 42],
    },
];

pub(super) const MASKS: &[Reads] = &[
    Reads {
        name: "cb5504",
        table: 0,
        entry: 172,
        rows: &[12, 16, 19, 24, 26, 31, 43, 46],
    },
    Reads {
        name: "cbTile",
        table: 0,
        entry: 177,
        rows: &[116, 147, 157],
    },
    Reads {
        name: "cb5568",
        table: 0,
        entry: 174,
        rows: &[1, 2, 3, 3, 4, 5],
    },
    Reads {
        name: "cb5696",
        table: 0,
        entry: 178,
        rows: &[3],
    },
    Reads {
        name: "cbCam",
        table: 1,
        entry: 8,
        rows: &[12],
    },
];
