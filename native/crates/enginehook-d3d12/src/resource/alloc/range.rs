//! A pure range allocator: two-level segregated fit (TLSF) over a byte range.
//!
//! Allocate and free are O(1): a size maps to a (first, second) level bucket,
//! two bitmaps find the first non-empty bucket that is guaranteed to fit, and
//! neighbouring free ranges merge on free through physical-order links. There
//! is no scan of the free ranges. Sizes are tracked in units of one granule
//! (a power of two), so a 64 MiB heap is a few thousand units and a constant
//! buffer chunk is counted in 256 B units.
//!
//! No D3D12 here: the allocator hands out offsets, nothing else.

use enginehook_contract::refusal::Refusal;

pub const RANGE_ZERO_SIZE: Refusal = Refusal::new("alloc-zero-size");
pub const RANGE_BAD_ALIGNMENT: Refusal = Refusal::new("alloc-bad-alignment");
pub const RANGE_FULL: Refusal = Refusal::new("alloc-range-full");
pub const RANGE_STALE: Refusal = Refusal::new("alloc-stale-handle");
pub const RANGE_TOO_LARGE: Refusal = Refusal::new("alloc-range-too-large");

const SL_BITS: u32 = 4;
const SL_COUNT: usize = 1 << SL_BITS;
const FL_COUNT: usize = 32;
const NIL: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Node {
    offset: u32,
    size: u32,
    prev_phys: u32,
    next_phys: u32,
    prev_free: u32,
    next_free: u32,
    free: bool,
    epoch: u32,
}

/// The allocation's identity: the node and the generation it was handed out at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RangeHandle {
    node: u32,
    epoch: u32,
}

/// One allocated range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub handle: RangeHandle,
    /// Byte offset, a multiple of the requested alignment.
    pub offset: u64,
    /// Bytes reserved (the request rounded up to the granule).
    pub size: u64,
}

pub struct RangeAllocator {
    shift: u32,
    capacity_units: u32,
    used_units: u32,
    nodes: Vec<Node>,
    spare_nodes: Vec<u32>,
    heads: [[u32; SL_COUNT]; FL_COUNT],
    sl_map: [u16; FL_COUNT],
    fl_map: u32,
}

/// Bucket a size falls into (round down): where a free range is filed.
#[inline]
fn map_floor(size: u32) -> (usize, usize) {
    if size < SL_COUNT as u32 {
        (0, size as usize)
    } else {
        let l = 31 - size.leading_zeros();
        let sl = (size >> (l - SL_BITS)) as usize - SL_COUNT;
        ((l - SL_BITS + 1) as usize, sl)
    }
}

/// Bucket to search for `size` (round up): every range in it fits.
#[inline]
fn map_ceil(size: u64) -> Option<(usize, usize)> {
    let size = if size >= SL_COUNT as u64 {
        let l = 63 - size.leading_zeros();
        size + (1u64 << (l - SL_BITS)) - 1
    } else {
        size
    };
    let size = u32::try_from(size).ok()?;
    let (fl, sl) = map_floor(size);
    (fl < FL_COUNT).then_some((fl, sl))
}

/// The buckets of [`bucket_index`]: one per (first, second) level pair.
pub const BUCKETS: usize = FL_COUNT * SL_COUNT;

/// The bucket of a size in units, as one index ordered as the buckets are
/// (`None` past `u32`). A bound of [`RangeAllocator::largest_free_bound`]
/// (in units) is the upper end of its own bucket, so it maps back to it; a
/// request of `units` fits the bounds of this bucket and every one above.
/// Free ranges never exceed `u32` units, so their buckets stop below the
/// saturating ones: the bounds of distinct buckets are distinct and ordered.
pub fn bucket_index(units: u64) -> Option<usize> {
    let units = u32::try_from(units).ok()?;
    let (fl, sl) = map_floor(units);
    Some(fl * SL_COUNT + sl)
}

/// Largest size a bucket can hold.
fn bucket_upper(fl: usize, sl: usize) -> u32 {
    if fl == 0 {
        sl as u32
    } else {
        let width = 1u64 << (fl - 1);
        let lower = (SL_COUNT as u64 + sl as u64) << (fl - 1);
        (lower + width - 1).min(u32::MAX as u64) as u32
    }
}

/// The smallest [`RangeAllocator::largest_free_bound`] at which a request of
/// `size` bytes at `align` is certain to fit, in an allocator of `granule`
/// bytes: the upper end of the bucket the search for it starts at. Every
/// free range filed in that bucket or above holds the request with its
/// alignment pad, so a block whose bound reaches this value never answers
/// [`RANGE_FULL`]. `None`: no bucket is that large.
pub fn guaranteed_bound(size: u64, align: u64, granule: u64) -> Option<u64> {
    if size == 0 || !align.is_power_of_two() || !granule.is_power_of_two() {
        return None;
    }
    let shift = granule.trailing_zeros();
    let units = size.div_ceil(granule);
    let a_units = (align >> shift).max(1);
    let (fl, sl) = map_ceil(units + a_units - 1)?;
    Some((bucket_upper(fl, sl) as u64) << shift)
}

impl RangeAllocator {
    /// `capacity` bytes in units of `granule` bytes (a power of two). The
    /// capacity is rounded down to whole granules.
    pub fn new(capacity: u64, granule: u64) -> Result<Self, Refusal> {
        if capacity == 0 {
            return Err(RANGE_ZERO_SIZE);
        }
        if !granule.is_power_of_two() {
            return Err(RANGE_BAD_ALIGNMENT);
        }
        let shift = granule.trailing_zeros();
        let units = capacity >> shift;
        if units == 0 {
            return Err(RANGE_ZERO_SIZE);
        }
        // Headroom so a rounded-up search size never overflows u32.
        let capacity_units = u32::try_from(units).ok().filter(|u| *u < (1 << 31)).ok_or(RANGE_TOO_LARGE)?;
        let mut a = Self {
            shift,
            capacity_units,
            used_units: 0,
            nodes: Vec::with_capacity(16),
            spare_nodes: Vec::new(),
            heads: [[NIL; SL_COUNT]; FL_COUNT],
            sl_map: [0; FL_COUNT],
            fl_map: 0,
        };
        let root = a.new_node(Node {
            offset: 0,
            size: capacity_units,
            prev_phys: NIL,
            next_phys: NIL,
            prev_free: NIL,
            next_free: NIL,
            free: true,
            epoch: 0,
        });
        a.insert_free(root);
        Ok(a)
    }

    pub fn capacity(&self) -> u64 {
        (self.capacity_units as u64) << self.shift
    }

    pub fn used(&self) -> u64 {
        (self.used_units as u64) << self.shift
    }

    pub fn is_empty(&self) -> bool {
        self.used_units == 0
    }

    /// An upper bound, in bytes, of the largest free range (bucket-exact: a
    /// range of this size may still not be there). O(1) from the bitmaps.
    pub fn largest_free_bound(&self) -> u64 {
        if self.fl_map == 0 {
            return 0;
        }
        let fl = 31 - self.fl_map.leading_zeros() as usize;
        let sl = 15 - self.sl_map[fl].leading_zeros() as usize;
        (bucket_upper(fl, sl) as u64) << self.shift
    }

    fn new_node(&mut self, n: Node) -> u32 {
        if let Some(i) = self.spare_nodes.pop() {
            let epoch = self.nodes[i as usize].epoch;
            self.nodes[i as usize] = Node { epoch, ..n };
            i
        } else {
            self.nodes.push(n);
            (self.nodes.len() - 1) as u32
        }
    }

    fn release_node(&mut self, i: u32) {
        self.nodes[i as usize].epoch = self.nodes[i as usize].epoch.wrapping_add(1);
        self.spare_nodes.push(i);
    }

    fn insert_free(&mut self, i: u32) {
        let (fl, sl) = map_floor(self.nodes[i as usize].size);
        let head = self.heads[fl][sl];
        {
            let n = &mut self.nodes[i as usize];
            n.free = true;
            n.prev_free = NIL;
            n.next_free = head;
        }
        if head != NIL {
            self.nodes[head as usize].prev_free = i;
        }
        self.heads[fl][sl] = i;
        self.sl_map[fl] |= 1 << sl;
        self.fl_map |= 1 << fl;
    }

    fn remove_free(&mut self, i: u32) {
        let n = self.nodes[i as usize];
        let (fl, sl) = map_floor(n.size);
        if n.prev_free != NIL {
            self.nodes[n.prev_free as usize].next_free = n.next_free;
        } else {
            self.heads[fl][sl] = n.next_free;
        }
        if n.next_free != NIL {
            self.nodes[n.next_free as usize].prev_free = n.prev_free;
        }
        if self.heads[fl][sl] == NIL {
            self.sl_map[fl] &= !(1 << sl);
            if self.sl_map[fl] == 0 {
                self.fl_map &= !(1 << fl);
            }
        }
        self.nodes[i as usize].free = false;
    }

    /// First non-empty bucket at or above (fl, sl).
    fn find_bucket(&self, fl: usize, sl: usize) -> Option<(usize, usize)> {
        let m = self.sl_map[fl] & (!0u16 << sl);
        if m != 0 {
            return Some((fl, m.trailing_zeros() as usize));
        }
        let fm = if fl + 1 >= FL_COUNT { 0 } else { self.fl_map & (!0u32 << (fl + 1)) };
        if fm == 0 {
            return None;
        }
        let f = fm.trailing_zeros() as usize;
        Some((f, self.sl_map[f].trailing_zeros() as usize))
    }

    /// Splits `i` so it keeps `first` units; returns the new tail node.
    fn split(&mut self, i: u32, first: u32) -> u32 {
        let n = self.nodes[i as usize];
        let tail = self.new_node(Node {
            offset: n.offset + first,
            size: n.size - first,
            prev_phys: i,
            next_phys: n.next_phys,
            prev_free: NIL,
            next_free: NIL,
            free: false,
            epoch: 0,
        });
        if n.next_phys != NIL {
            self.nodes[n.next_phys as usize].prev_phys = tail;
        }
        let h = &mut self.nodes[i as usize];
        h.size = first;
        h.next_phys = tail;
        tail
    }

    /// Reserves `size` bytes at a multiple of `align` bytes.
    pub fn alloc(&mut self, size: u64, align: u64) -> Result<Range, Refusal> {
        if size == 0 {
            return Err(RANGE_ZERO_SIZE);
        }
        if !align.is_power_of_two() {
            return Err(RANGE_BAD_ALIGNMENT);
        }
        let g = 1u64 << self.shift;
        let units = size.div_ceil(g);
        if units > self.capacity_units as u64 {
            return Err(RANGE_FULL);
        }
        let a_units = (align >> self.shift).max(1);
        let units32 = units as u32;
        let aligned_pad = |off: u32| -> u32 { (off as u64).next_multiple_of(a_units).wrapping_sub(off as u64) as u32 };

        // Exact bucket first: the head often fits already aligned.
        let mut picked = None;
        let (fl, sl) = map_floor(units32);
        let head = self.heads[fl][sl];
        if head != NIL {
            let n = self.nodes[head as usize];
            if n.size as u64 >= units && n.size as u64 - units >= aligned_pad(n.offset) as u64 {
                picked = Some(head);
            }
        }
        if picked.is_none() {
            let need = units + a_units - 1;
            let (cf, cs) = map_ceil(need).ok_or(RANGE_FULL)?;
            let (bf, bs) = self.find_bucket(cf, cs).ok_or(RANGE_FULL)?;
            picked = Some(self.heads[bf][bs]);
        }
        let i = picked.ok_or(RANGE_FULL)?;
        self.remove_free(i);
        let pad = aligned_pad(self.nodes[i as usize].offset);
        let mut cur = i;
        if pad > 0 {
            cur = self.split(i, pad);
            self.insert_free(i);
        }
        if self.nodes[cur as usize].size > units32 {
            let rest = self.split(cur, units32);
            self.insert_free(rest);
        }
        self.used_units += units32;
        let n = &self.nodes[cur as usize];
        Ok(Range {
            handle: RangeHandle { node: cur, epoch: n.epoch },
            offset: (n.offset as u64) << self.shift,
            size: units << self.shift,
        })
    }

    /// Returns a range. A stale or already freed handle is refused.
    pub fn free(&mut self, h: RangeHandle) -> Result<(), Refusal> {
        let n = *self.nodes.get(h.node as usize).ok_or(RANGE_STALE)?;
        if n.epoch != h.epoch || n.free {
            return Err(RANGE_STALE);
        }
        // A node on the spare list was released: its generation moved on, so
        // the check above already refused it.
        self.used_units -= n.size;
        let mut i = h.node;
        self.nodes[i as usize].epoch = self.nodes[i as usize].epoch.wrapping_add(1);
        let prev = self.nodes[i as usize].prev_phys;
        if prev != NIL && self.nodes[prev as usize].free {
            self.remove_free(prev);
            self.merge_into(prev, i);
            i = prev;
        }
        let next = self.nodes[i as usize].next_phys;
        if next != NIL && self.nodes[next as usize].free {
            self.remove_free(next);
            self.merge_into(i, next);
        }
        self.insert_free(i);
        Ok(())
    }

    /// Absorbs `b` (physically after `a`) into `a`.
    fn merge_into(&mut self, a: u32, b: u32) {
        let nb = self.nodes[b as usize];
        let na = &mut self.nodes[a as usize];
        na.size += nb.size;
        na.next_phys = nb.next_phys;
        if nb.next_phys != NIL {
            self.nodes[nb.next_phys as usize].prev_phys = a;
        }
        self.release_node(b);
    }
}
