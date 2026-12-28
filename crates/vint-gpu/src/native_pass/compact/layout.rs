//! Shared by the SDK build and the dispatch recorder. The first eight
//! words are the ordinary user block. Keep table 0 and table 1 separate,
//! even where they use the same numeric index.

pub(super) struct Layout {
    pub(super) tables: [&'static [u8]; 2],
    /// HLSL name, table, and descriptor whose raw byte bias follows the slots.
    pub(super) biases: &'static [(&'static str, u8, u8)],
}

pub(super) const USER: usize = 8;

impl Layout {
    pub(super) fn slots(&self) -> impl Iterator<Item = (u8, u8)> + '_ {
        self.tables
            .iter()
            .enumerate()
            .flat_map(|(table, entries)| entries.iter().map(move |&entry| (table as u8, entry)))
    }

    pub(super) fn words(&self) -> usize {
        (USER + self.tables[0].len() + self.tables[1].len() + self.biases.len()).next_multiple_of(4)
    }
}

pub(super) static TEMPORAL: Layout = Layout {
    tables: [
        &[23, 38, 56, 58, 65, 80, 86, 120, 123],
        &[
            0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23,
            24, 25, 26, 27, 28,
        ],
    ],
    biases: &[
        ("camBufEntry", 1, 0),
        ("expBufEntry", 0, 23),
        ("prevExpBufEntry", 0, 38),
    ],
};

pub(super) static MASKS: Layout = Layout {
    tables: [
        &[
            2, 13, 15, 22, 24, 31, 42, 46, 52, 54, 61, 73, 83, 94, 109, 110, 124, 125, 127, 146,
            158, 164, 172, 174, 177, 178,
        ],
        &[0, 1, 2, 3, 4, 5, 6, 7, 8],
    ],
    biases: &[
        ("camEntry", 1, 0),
        ("matEntry", 0, 22),
        ("envEntry", 0, 24),
        ("eyeEntry", 0, 31),
        ("b0Entry", 0, 42),
        ("b1Entry", 0, 2),
        ("b2Entry", 0, 15),
    ],
};

pub(super) static OPAQUE: Layout = Layout {
    tables: [
        &[
            23, 28, 31, 33, 35, 46, 48, 52, 56, 58, 79, 86, 92, 94, 100, 107, 123,
        ],
        &[0, 1, 3, 5, 8, 10, 11, 12, 13, 14, 15, 16, 17, 18],
    ],
    biases: &[
        ("camBufEntry", 1, 3),
        ("giBufEntry", 0, 28),
        ("envBufEntry", 0, 31),
        ("expBufEntry", 0, 23),
        ("probeBufEntry", 0, 35),
        ("shBufEntry", 0, 33),
    ],
};

pub(super) static TRANSLUCENT: Layout = Layout {
    tables: [
        &[
            23, 28, 31, 33, 35, 46, 48, 51, 52, 56, 58, 70, 78, 79, 86, 92, 94, 95, 100, 107, 113,
            123,
        ],
        &[0, 1, 3, 4, 5, 8, 10, 11, 12, 13, 14, 15, 16, 17, 18],
    ],
    biases: &[
        ("camBufEntry", 1, 3),
        ("giBufEntry", 0, 28),
        ("envBufEntry", 0, 31),
        ("expBufEntry", 0, 23),
        ("probeBufEntry", 0, 35),
        ("shBufEntry", 0, 33),
        ("sssBufEntry", 0, 51),
    ],
};
