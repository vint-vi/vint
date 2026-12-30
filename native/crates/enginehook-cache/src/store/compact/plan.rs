//! Where a compaction round puts what it moves (pure).
//!
//! The payloads past a cut go into the dead ranges before it; those before it
//! stay. No target overlaps a live byte of the layout the plan starts from:
//! the old manifest stays true until the new one replaces it.

/// A live range of the data file: a payload, or several that share bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Extent {
    pub(super) offset: u64,
    pub(super) len: u64,
}

impl Extent {
    pub(super) fn end(self) -> u64 {
        self.offset + self.len
    }
}

/// One round: the new offset of every extent, the file's length after it, and
/// the bytes past its cut that fit no dead range.
pub(super) struct Plan {
    pub(super) to: Vec<u64>,
    pub(super) len: u64,
    unplaced: u64,
}

impl Plan {
    /// `extents` where the plan puts them, sorted.
    pub(super) fn applied(&self, extents: &[Extent]) -> Vec<Extent> {
        let mut out: Vec<Extent> = extents.iter().zip(&self.to).map(|(e, &offset)| Extent { offset, len: e.len }).collect();
        out.sort_unstable_by_key(|e| e.offset);
        out
    }
}

/// Cuts looked at for one plan.
const TRIES: usize = 6;

/// Plans one round over `extents` (sorted, none overlapping another).
///
/// The best cut is the live length: the file without a dead byte. Payloads
/// that fit no dead range before it push the cut up by their length, which
/// also gives more room before it; the shortest file found is the plan.
pub(super) fn plan(extents: &[Extent]) -> Plan {
    let mut cut = live(extents);
    let mut best = fill(extents, cut);
    let mut unplaced = best.unplaced;
    for _ in 1..TRIES {
        if unplaced == 0 {
            break;
        }
        cut += unplaced;
        let found = fill(extents, cut);
        unplaced = found.unplaced;
        if found.len < best.len {
            best = found;
        }
    }
    best
}

/// The bytes of `extents`: the shortest file that holds them.
pub(super) fn live(extents: &[Extent]) -> u64 {
    extents.iter().map(|e| e.len).sum()
}

/// A round that makes the room the payloads `first` could not place need:
/// the others are packed before the place where these end up, and the round
/// after moves them there.
pub(super) fn make_room(extents: &[Extent], first: &Plan) -> Plan {
    fill(extents, live(extents) - first.unplaced)
}

/// The items of a list not taken yet: the nearest one at or before a place.
struct Left(Vec<u32>);

impl Left {
    fn new(count: usize) -> Self {
        // 0 is "none"; item `i` is `i + 1`.
        Self((0..=count as u32).collect())
    }

    /// The last item before `end` that is left.
    fn before(&mut self, end: usize) -> Option<usize> {
        let mut at = end;
        while self.0[at] as usize != at {
            // Halving the path keeps the next searches short.
            self.0[at] = self.0[self.0[at] as usize];
            at = self.0[at] as usize;
        }
        at.checked_sub(1)
    }

    fn take(&mut self, item: usize) {
        self.0[item + 1] = item as u32;
    }
}

/// Moves what ends past `cut` into the dead ranges before it.
///
/// Neighbours of one resource were written together, so a range takes a run
/// of neighbours from the end of the file, then the largest payloads that
/// still fit. The small ranges come first: only small payloads fit them.
fn fill(extents: &[Extent], cut: u64) -> Plan {
    let first = extents.partition_point(|e| e.end() <= cut);
    let (stay, tail) = extents.split_at(first);
    let mut holes: Vec<Extent> = Vec::new();
    let mut at = 0;
    for next in stay.iter().map(|e| (e.offset, e.end())).chain([(cut.min(tail.first().map_or(cut, |e| e.offset)), 0)]) {
        if next.0 > at {
            holes.push(Extent { offset: at, len: next.0 - at });
        }
        at = next.1;
    }
    holes.sort_unstable_by_key(|h| h.len);

    let mut to: Vec<u64> = extents.iter().map(|e| e.offset).collect();
    let mut by_len: Vec<u32> = (0..tail.len() as u32).collect();
    by_len.sort_unstable_by_key(|&i| (tail[i as usize].len, i));
    let mut rank = vec![0u32; tail.len()];
    for (at, &i) in by_len.iter().enumerate() {
        rank[i as usize] = at as u32;
    }
    let (mut in_order, mut in_size) = (Left::new(tail.len()), Left::new(tail.len()));
    let mut unplaced = live(tail);
    let mut run = Vec::new();
    for hole in holes {
        let mut room = hole.len;
        let mut next = in_order.before(tail.len());
        if next.is_none() {
            break;
        }
        loop {
            let pick = match next {
                Some(i) if tail[i].len <= room => i,
                _ => {
                    let fit = by_len.partition_point(|&i| tail[i as usize].len <= room);
                    match in_size.before(fit) {
                        Some(at) => by_len[at] as usize,
                        None => break,
                    }
                }
            };
            in_order.take(pick);
            in_size.take(rank[pick] as usize);
            room -= tail[pick].len;
            unplaced -= tail[pick].len;
            run.push(pick);
            next = in_order.before(pick);
        }
        run.sort_unstable();
        let mut at = hole.offset;
        for i in run.drain(..) {
            to[first + i] = at;
            at += tail[i].len;
        }
    }
    let len = to.iter().zip(extents).map(|(to, e)| to + e.len).max().unwrap_or(0);
    Plan { to, len, unplaced }
}
