//! What a copy record touches of a resource, and what the open value's copy
//! records touched of it so far.
//!
//! A [`Region`] is stated by the caller from the arguments of its own copy
//! calls: a byte range of a buffer, whole subresources of a texture. Two
//! copy records need an order only where their regions meet and one writes.

/// A part of a resource: a buffer's bytes, or a texture's mips and slices.
/// Exact, except for a run of subresources that starts or ends inside a
/// slice and crosses into another: that one covers every mip of its slices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    /// Bytes or mips, half open.
    along: [u64; 2],
    /// Slices, half open (a buffer has one).
    slices: [u32; 2],
}

impl Region {
    /// The whole resource.
    pub const WHOLE: Region = Region { along: [0, u64::MAX], slices: [0, u32::MAX] };

    /// `len` bytes of a buffer from `offset`.
    pub const fn bytes(offset: u64, len: u64) -> Self {
        Self { along: [offset, offset.saturating_add(len)], slices: [0, 1] }
    }

    /// Mips `mip..mip + mips` of every slice below `slices`.
    pub const fn mips(mip: u32, mips: u32, slices: u32) -> Self {
        Self { along: [mip as u64, mip as u64 + mips as u64], slices: [0, slices] }
    }

    /// Subresources `first..first + count` of a texture with `mips` mips.
    pub fn subresources(mips: u32, first: u32, count: u32) -> Self {
        let mips = mips.max(1);
        let last = first.saturating_add(count.max(1) - 1);
        let (from, to) = (first / mips, last / mips);
        let along = if from == to { [u64::from(first % mips), u64::from(last % mips) + 1] } else { [0, u64::from(mips)] };
        Self { along, slices: [from, to.saturating_add(1)] }
    }

    /// Whether the two share a byte or a texel.
    pub const fn meets(&self, other: &Self) -> bool {
        self.along[0] < other.along[1]
            && other.along[0] < self.along[1]
            && self.slices[0] < other.slices[1]
            && other.slices[0] < self.slices[1]
    }

    /// The smallest region that covers both.
    pub(super) fn cover(&self, other: &Self) -> Self {
        Self {
            along: [self.along[0].min(other.along[0]), self.along[1].max(other.along[1])],
            slices: [self.slices[0].min(other.slices[0]), self.slices[1].max(other.slices[1])],
        }
    }

    /// The two as one region, if that covers nothing more than they do.
    fn joined(&self, other: &Self) -> Option<Self> {
        let touch = self.along[0] <= other.along[1]
            && other.along[0] <= self.along[1]
            && self.slices[0] <= other.slices[1]
            && other.slices[0] <= self.slices[1];
        (touch && (self.slices == other.slices || self.along == other.along)).then(|| self.cover(other))
    }
}

/// How many separate regions of one resource the open value remembers.
/// Neighbours of one kind (the mips of a chain written one by one) are one.
pub(super) const REGIONS: usize = 4;

/// One region and the last segment that touched it.
#[derive(Clone, Copy, Debug)]
struct Touch {
    region: Region,
    /// The largest ticket of a copy segment that touched it.
    ticket: u64,
    wrote: bool,
}

/// The regions of one resource the open value's copy records touched and no
/// cut they know of separates from the next record. In place, bounded.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Touched {
    kept: [Option<Touch>; REGIONS],
}

/// The segment a copy record must run in a later execute call than.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum After {
    /// None: it meets nothing it needs an order with.
    Nothing,
    /// The last one that touched the same bytes or texels, one writing.
    Conflict(u64),
    /// The last one of all: there is no room to remember the record beside
    /// them. A call later nothing of them needs remembering.
    Full(u64),
}

impl Touched {
    fn iter(&self) -> impl Iterator<Item = &Touch> {
        self.kept.iter().flatten()
    }

    /// The place that takes `region`: one it joins, else a free one.
    fn place(&self, region: &Region, read: bool) -> Option<usize> {
        let joins = |t: &Option<Touch>| t.is_some_and(|t| t.wrote != read && t.region.joined(region).is_some());
        self.kept.iter().position(joins).or_else(|| self.kept.iter().position(Option::is_none))
    }

    /// What a record of `region` must run after.
    pub fn after(&self, region: &Region, read: bool) -> After {
        let conflict = self.iter().filter(|t| (t.wrote || !read) && t.region.meets(region)).map(|t| t.ticket).max();
        match conflict {
            Some(ticket) => After::Conflict(ticket),
            None if self.place(region, read).is_none() => After::Full(self.iter().map(|t| t.ticket).max().unwrap_or(0)),
            None => After::Nothing,
        }
    }

    /// Books a record of `region` on the segment `ticket`. A cut separates
    /// it from every segment up to `apart` (0: none does): those are
    /// forgotten, since every later record of the resource runs no earlier
    /// than this one.
    pub fn add(&mut self, region: Region, read: bool, ticket: u64, apart: u64) {
        for kept in &mut self.kept {
            if kept.is_some_and(|t| t.ticket <= apart) {
                *kept = None;
            }
        }
        // Never full here: `after` answered `Full` with the newest ticket,
        // so everything was just forgotten. If the two ever disagree, the
        // first place covers both: a cut too many later, never one missed.
        let at = self.place(&region, read).unwrap_or(0);
        self.kept[at] = Some(match self.kept[at] {
            None => Touch { region, ticket, wrote: !read },
            Some(t) => Touch { region: t.region.cover(&region), ticket: t.ticket.max(ticket), wrote: t.wrote || !read },
        });
    }
}

#[cfg(test)]
#[path = "tests_upload_region.rs"]
mod tests;
