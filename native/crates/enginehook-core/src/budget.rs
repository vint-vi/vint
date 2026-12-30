//! The GPU memory gauge: the two numbers the engine's streaming admission
//! asks for (how many bytes it may keep resident, how many it holds now).
//!
//! Both numbers describe the whole process in local video memory, as the OS
//! counts it (`IDXGIAdapter3::QueryVideoMemoryInfo(LOCAL)`):
//!
//! - `budget` is the OS `Budget` less [`margin`]: the room the engine may fill
//!   while the process stays under the OS share.
//! - `used` is the OS `CurrentUsage` (every heap, committed resource,
//!   swap chain, PSO and driver allocation of the process). Between two OS
//!   queries it moves by the allocator's own heap growth since the last
//!   query ([`estimate_used`]), the estimate D3D12MA's `GetBudget` makes, so
//!   no allocation asks the OS.
//!
//! The title is told `used` less the room its next textures find in heaps the
//! process already holds ([`Gauge::title_used`]).
//!
//! The backend publishes them once per frame; the engine's getters read them
//! with one relaxed load each: no API call and no lock on the query path. A
//! value of 0 means "not published yet"; the reader decides whether that is
//! a refusal.

use std::sync::atomic::{AtomicU64, Ordering};

/// One process-wide gauge.
pub struct Gauge {
    budget: AtomicU64,
    used: AtomicU64,
    /// The OS `Budget` at the last query, margin included.
    os_budget: AtomicU64,
    /// The monotonic millisecond from which the OS budget is asked again.
    next_query_ms: AtomicU64,
    /// The OS `CurrentUsage` at the last query.
    usage_at_query: AtomicU64,
    /// The allocator's local heap bytes at the last query.
    heap_at_query: AtomicU64,
    /// Free bytes inside the sampled-texture heaps ([`Gauge::title_used`]).
    spare: AtomicU64,
    /// [`Gauge::used`] when they were read.
    used_at_spare: AtomicU64,
    /// Bytes held of what the title let go of ([`keep_bound`]).
    kept: AtomicU64,
}

/// How often the OS is asked again without news of the budget
/// ([`Gauge::budget_due`]). A changed budget is asked for in the frame that
/// hears of it; this look is for the process's own usage, of which no news
/// comes: its growth between two queries is tracked by the allocator
/// ([`estimate_used`]), what grows outside it (pipelines, driver) by nobody. One
/// `QueryVideoMemoryInfo` is a kernel thunk of a few microseconds: once a second
/// costs nothing measurable.
pub const BUDGET_QUERY_INTERVAL_MS: u64 = 1_000;

/// The smallest share of the OS budget kept free of engine content.
pub const MARGIN_MIN: u64 = 1536 << 20;

/// The most free heap room the title is told of ([`Gauge::title_used`]); less
/// beside much kept content ([`spare_beside`]).
pub const SPARE_MOST: u64 = MARGIN_MIN / 2;

/// What stays free under the OS budget when the title is over its limit and
/// loads into free heap room ([`reuse_room`]): two 64 MiB texture blocks, one
/// for a texture that fits no hole and one for a heap of another kind made
/// in the same moment.
pub const REUSE_KEEP: u64 = 128 << 20;

/// The room the title keeps past its limit, from the free bytes in the
/// texture heaps and what the process holds: half of the smaller of the free
/// room and what is left under the OS budget past [`REUSE_KEEP`].
///
/// The limit holds back content, but memory outside the title's check
/// (geometry, ray tracing, pipelines, a budget Windows lowers) can carry the
/// process past it. A texture evicted then gives back room inside a heap,
/// not a heap, so a figure of the process's memory alone would leave the
/// title without room however much it evicts. Half, because not every load
/// finds a hole of its size: what does not fit makes a new heap, that heap is
/// counted at once, and the next answer is smaller.
pub const fn reuse_room(os_budget: u64, used: u64, spare: u64) -> u64 {
    let left = os_budget.saturating_sub(used).saturating_sub(REUSE_KEEP);
    (if spare < left { spare } else { left }) / 2
}

/// The most dropped content that stays on any card ([`keep_bound`]). Replay
/// of a recorded city flight: the first GiB saves 58 MiB/s of reads, 2.5 GiB
/// more only 32, and their blocks keep twice the free room.
///
/// It is also a safety limit: the title is told this room is free, and before
/// any of it comes back a burst of loads may take it all. It must stay under
/// [`MARGIN_MIN`]: a larger one needs a larger margin first.
pub const KEEP_MOST: u64 = 1 << 30;

/// The most bytes of shorter textures made in place of longer ones and not
/// exchanged yet: for that time both are on the card.
pub const SHRINK_IN_FLIGHT: u64 = 64 << 20;

const _: () = assert!(KEEP_MOST + SHRINK_IN_FLIGHT < MARGIN_MIN);

/// The free heap room the title is told of beside `kept` bytes it is told are
/// free as well. Either may fail it for a moment: the free room is too broken
/// up, the kept bytes take some frames to come back. If both do, new heaps are
/// made for all of it, the shorter textures in flight on top: together they stay
/// inside [`MARGIN_MIN`], so under the OS budget.
const fn spare_beside(kept: u64, spare: u64) -> u64 {
    let left = (MARGIN_MIN - SHRINK_IN_FLIGHT).saturating_sub(kept);
    let most = if left < SPARE_MOST { left } else { SPARE_MOST };
    if spare < most { spare } else { most }
}

/// The most bytes of what the title let go of that stay for its next ask, dropped
/// content and the levels of a lowered texture together:
/// [`KEEP_MOST`], a sixth of the title's limit when that is less, and never
/// more than half of what is free under it. `used` is without the retained
/// bytes.
///
/// The title is told the retained bytes as free ([`Gauge::title_used`]), so
/// what it loads may need them: half stays free for the frame in which it
/// does, and the bound that follows gives back the rest. At the limit nothing
/// is retained.
pub const fn keep_bound(budget: u64, used: u64) -> u64 {
    let share = if budget / 6 < KEEP_MOST { budget / 6 } else { KEEP_MOST };
    let free = budget.saturating_sub(used) / 2;
    if share < free { share } else { free }
}

/// What the engine may not fill: a tenth of the OS budget, at least
/// [`MARGIN_MIN`]. `used` already counts everything the process holds, so
/// the margin is not for the driver's or the swap chain's bytes: it covers
/// what moves between two queries outside the allocator (acceleration
/// structures, PSOs, view-word buffers, driver growth), the OS budget
/// shrinking when another process asks (the compositor, a browser), and the
/// transient peaks of a streaming burst. Going over the OS budget makes the
/// video memory manager demote whole heaps to system memory (the GPU then
/// reads them over PCIe): a 10% band is the usual PC-title line, and 1.5 GiB
/// keeps a small card from running at the edge.
pub const fn margin(os_budget: u64) -> u64 {
    let tenth = os_budget / 10;
    if tenth > MARGIN_MIN { tenth } else { MARGIN_MIN }
}

/// The budget the engine sees: the OS budget less [`margin`], 0 when the OS
/// budget does not even cover the margin (the reader refuses 0 by name).
pub const fn engine_budget(os_budget: u64) -> u64 {
    os_budget.saturating_sub(margin(os_budget))
}

/// The process's local usage now: the OS usage at the last query moved by
/// the allocator's heap bytes since then (up or down). Never below 0.
pub const fn estimate_used(usage_at_query: u64, heap_now: u64, heap_at_query: u64) -> u64 {
    if heap_now >= heap_at_query {
        usage_at_query.saturating_add(heap_now - heap_at_query)
    } else {
        usage_at_query.saturating_sub(heap_at_query - heap_now)
    }
}

impl Gauge {
    pub const fn new() -> Self {
        Self {
            budget: AtomicU64::new(0),
            used: AtomicU64::new(0),
            os_budget: AtomicU64::new(0),
            next_query_ms: AtomicU64::new(0),
            usage_at_query: AtomicU64::new(0),
            heap_at_query: AtomicU64::new(0),
            spare: AtomicU64::new(0),
            used_at_spare: AtomicU64::new(0),
            kept: AtomicU64::new(0),
        }
    }

    /// Whether the OS budget is due at the monotonic time `now_ms`: true on the
    /// first call, on `news` that it changed, and once per
    /// [`BUDGET_QUERY_INTERVAL_MS`]. A due answer arms the next interval, so the
    /// caller must query when it gets true.
    pub fn budget_due(&self, now_ms: u64, news: bool) -> bool {
        let next = self.next_query_ms.load(Ordering::Relaxed);
        if !news && self.budget() != 0 && now_ms < next {
            return false;
        }
        self.next_query_ms.store(now_ms.saturating_add(BUDGET_QUERY_INTERVAL_MS), Ordering::Relaxed);
        true
    }

    /// Publish one OS reading: `os_budget` and `os_usage` from
    /// `QueryVideoMemoryInfo(LOCAL)`, `heap_now` the allocator's local heap
    /// bytes at the same moment (the base of the next estimates).
    pub fn publish_query(&self, os_budget: u64, os_usage: u64, heap_now: u64) {
        self.usage_at_query.store(os_usage, Ordering::Relaxed);
        self.heap_at_query.store(heap_now, Ordering::Relaxed);
        self.used.store(os_usage, Ordering::Relaxed);
        self.os_budget.store(os_budget, Ordering::Relaxed);
        self.budget.store(engine_budget(os_budget), Ordering::Relaxed);
    }

    /// Publish the frames between two OS readings: `used` moves with the
    /// allocator's heap bytes ([`estimate_used`]).
    pub fn publish_heap(&self, heap_now: u64) {
        let used = estimate_used(
            self.usage_at_query.load(Ordering::Relaxed),
            heap_now,
            self.heap_at_query.load(Ordering::Relaxed),
        );
        self.used.store(used, Ordering::Relaxed);
    }

    /// Publish the free bytes inside the sampled-texture heaps (once a second).
    pub fn publish_spare(&self, bytes: u64) {
        self.used_at_spare.store(self.used(), Ordering::Relaxed);
        self.spare.store(bytes, Ordering::Relaxed);
    }

    /// The free bytes inside the sampled-texture heaps, as last published.
    pub fn spare(&self) -> u64 {
        self.spare.load(Ordering::Relaxed)
    }

    /// Publish the bytes held of what the title let go of: dropped content and
    /// the levels a lowering left in its texture.
    pub fn publish_kept(&self, bytes: u64) {
        self.kept.store(bytes, Ordering::Relaxed);
    }

    /// The most of those bytes to hold now ([`keep_bound`]).
    pub fn keep_bound(&self) -> u64 {
        keep_bound(self.budget(), self.used().saturating_sub(self.kept.load(Ordering::Relaxed)))
    }

    /// Publish both numbers as they are (tests and the engine-side tests of
    /// the getters).
    pub fn publish(&self, budget: u64, used: u64) {
        self.os_budget.store(budget, Ordering::Relaxed);
        self.budget.store(budget, Ordering::Relaxed);
        self.used.store(used, Ordering::Relaxed);
    }

    /// Bytes the engine may keep resident in local video memory.
    #[inline]
    pub fn budget(&self) -> u64 {
        self.budget.load(Ordering::Relaxed)
    }

    /// Bytes the process holds in local video memory.
    #[inline]
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    /// What the title's streaming is told it holds: [`Gauge::used`] less the
    /// free room in the sampled-texture heaps, which its next textures fill
    /// without another byte of card memory. Without this an eviction inside a
    /// shared heap gives the title nothing back, and at the limit it can
    /// admit nothing although there is room.
    ///
    /// At most half of the smallest margin counts, less beside much kept
    /// content ([`spare_beside`]): when the room turns out too broken up and new
    /// heaps are made instead, the process still stays under the OS budget it was
    /// read against.
    ///
    /// Past the limit by more than that the title still keeps
    /// [`reuse_room`], so an eviction always gives something back. Up to the
    /// limit that room is the smaller of the two and changes nothing.
    ///
    /// What the title let go of and is still held does not count: it is given
    /// back when the title needs the room. That takes some frames for the levels
    /// of a lowered texture, so never more than [`keep_bound`] is left out, also
    /// while more than that is on its way back.
    #[inline]
    pub fn title_used(&self) -> u64 {
        let kept = self.kept.load(Ordering::Relaxed).min(self.keep_bound());
        let (all, spare) = (self.used(), spare_beside(kept, self.spare()));
        let held = all.saturating_sub(kept).saturating_sub(spare);
        // Heaps made since the room was read took what no hole could.
        let grown = all.saturating_sub(self.used_at_spare.load(Ordering::Relaxed));
        let room = reuse_room(self.os_budget.load(Ordering::Relaxed), all, spare.saturating_sub(grown));
        held.min(self.budget().saturating_sub(room))
    }
}

impl Default for Gauge {
    fn default() -> Self {
        Self::new()
    }
}

/// The gauge the backend writes and the adapter's getters read.
pub static GAUGE: Gauge = Gauge::new();

/// What an allocator reports to the backend's per-frame publish.
pub trait MemoryUsage {
    /// Bytes currently held in local (device) memory heaps.
    fn local_bytes(&self) -> u64;
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn publish_then_read() {
        let g = Gauge::new();
        assert_eq!((g.budget(), g.used()), (0, 0));
        g.publish(8 << 30, 1 << 30);
        assert_eq!((g.budget(), g.used()), (8 << 30, 1 << 30));
    }

    #[test]
    fn budget_is_due_once_per_interval() {
        let g = Gauge::new();
        assert!(g.budget_due(10, false), "first call is due");
        g.publish(8 << 30, 0);
        assert!(!g.budget_due(11, false));
        assert!(!g.budget_due(10 + BUDGET_QUERY_INTERVAL_MS - 1, false));
        assert!(g.budget_due(10 + BUDGET_QUERY_INTERVAL_MS, false));
        assert!(!g.budget_due(11 + BUDGET_QUERY_INTERVAL_MS, false));
    }

    #[test]
    fn news_makes_the_budget_due_at_once() {
        let g = Gauge::new();
        assert!(g.budget_due(10, false));
        g.publish(8 << 30, 0);
        assert!(g.budget_due(20, true));
        assert!(!g.budget_due(21, false));
        assert!(!g.budget_due(19 + BUDGET_QUERY_INTERVAL_MS, false), "the interval starts at the news");
    }

    #[test]
    fn unpublished_budget_is_always_due() {
        let g = Gauge::new();
        assert!(g.budget_due(5, false));
        assert!(g.budget_due(6, false), "a failed query is retried at once");
    }

    #[test]
    fn the_margin_is_a_tenth_of_the_budget_or_one_and_a_half_gib() {
        // A 24 GiB card: the OS gives ~22.5 GiB, the engine ~20.2 GiB.
        let os = 22 * GIB + GIB / 2;
        assert_eq!(margin(os), os / 10);
        assert_eq!(engine_budget(os), os - os / 10);
        // An 8 GiB card: a tenth is under the floor.
        assert_eq!(margin(7 * GIB), MARGIN_MIN);
        assert_eq!(engine_budget(7 * GIB), 7 * GIB - MARGIN_MIN);
        // A budget that does not cover the margin is 0 (refused by the reader).
        assert_eq!(engine_budget(MARGIN_MIN), 0);
        assert_eq!(engine_budget(0), 0);
    }

    #[test]
    fn used_follows_the_os_reading_and_the_heap_growth_between_readings() {
        let g = Gauge::new();
        g.publish_query(20 * GIB, 9 * GIB, 6 * GIB);
        assert_eq!(g.used(), 9 * GIB, "the OS usage counts every byte of the process");
        assert_eq!(g.budget(), engine_budget(20 * GIB));
        g.publish_heap(6 * GIB + (512 << 20));
        assert_eq!(g.used(), 9 * GIB + (512 << 20), "a new heap adds its bytes at once");
        g.publish_heap(5 * GIB);
        assert_eq!(g.used(), 8 * GIB, "a released heap takes its bytes off");
        g.publish_query(20 * GIB, 10 * GIB, 5 * GIB);
        assert_eq!(g.used(), 10 * GIB, "the next reading replaces the estimate");
    }

    #[test]
    fn free_room_in_the_texture_heaps_is_not_used_memory_to_the_title() {
        let g = Gauge::new();
        let os = 15 * GIB;
        // At the title's limit, 200 MiB of it free inside texture heaps.
        g.publish_query(os, engine_budget(os), 9 * GIB);
        assert_eq!(g.title_used(), g.budget());
        g.publish_spare(200 << 20);
        assert_eq!(g.budget() - g.title_used(), 200 << 20);
        assert_eq!(g.used(), g.budget(), "the reserve still sees what is held");
        // The room is gone and heaps were made: no room, from any stale figure.
        g.publish_heap(9 * GIB + (200 << 20));
        assert_eq!(g.title_used(), g.budget());
        // However much is free, the process stays under the OS budget.
        g.publish_spare(8 * GIB);
        assert!(g.budget() + SPARE_MOST <= os - MARGIN_MIN / 2);
        assert_eq!(g.title_used(), g.used() - SPARE_MOST);
        g.publish(GIB, 0);
        assert_eq!(g.title_used(), 0, "never wraps");
    }

    /// The figure before [`reuse_room`]: all the title was told.
    fn room_before(g: &Gauge) -> u64 {
        g.budget().saturating_sub(g.used().saturating_sub(g.spare().min(SPARE_MOST)))
    }

    fn room(g: &Gauge) -> u64 {
        g.budget().saturating_sub(g.title_used())
    }

    const MIB: u64 = 1 << 20;

    #[test]
    fn up_to_the_limit_every_card_is_told_what_it_was_told() {
        // What Windows gives on cards of 8, 12, 16 and 24 GiB.
        for os in [7 * GIB, 11 * GIB, 12 * GIB + 700 * MIB, 15 * GIB, 22 * GIB + 512 * MIB] {
            for spare in [0, 5 * MIB, 200 * MIB, SPARE_MOST, 3 * GIB] {
                let g = Gauge::new();
                g.publish_spare(spare);
                let mut used = 0;
                while used <= engine_budget(os) {
                    g.publish_query(os, used, used);
                    assert_eq!(room(&g), room_before(&g), "os {os} used {used} spare {spare}");
                    used += 100 * MIB;
                }
            }
        }
    }

    #[test]
    fn past_the_limit_an_eviction_gives_room_and_the_room_stays_under_the_os_budget() {
        for os in [7 * GIB, 11 * GIB, 12 * GIB + 700 * MIB, 15 * GIB, 22 * GIB + 512 * MIB] {
            let mut over = 0;
            while engine_budget(os) + over <= os + GIB {
                let used = engine_budget(os) + over;
                let g = Gauge::new();
                g.publish_query(os, used, used);
                let mut last = 0;
                for spare in [0, 5 * MIB, 200 * MIB, SPARE_MOST, 3 * GIB] {
                    g.publish_spare(spare);
                    let now = room(&g);
                    assert!(now >= room_before(&g).max(last), "never less than before, nor less for more free room");
                    if used + REUSE_KEEP < os && spare > 0 {
                        assert!(now > 0, "os {os} used {used} spare {spare}");
                    }
                    if now > room_before(&g) {
                        assert!(used + now + REUSE_KEEP <= os, "a load that fits no hole stays under the OS budget");
                    }
                    if used >= os {
                        assert_eq!(now, 0, "past the OS budget nothing is added");
                    }
                    last = now;
                }
                over += 50 * MIB;
            }
        }
    }

    #[test]
    fn a_budget_windows_lowers_in_play_leaves_room_only_under_it() {
        let g = Gauge::new();
        g.publish_query(14 * GIB + 600 * MIB, 12 * GIB + 300 * MIB, 0);
        g.publish_spare(700 * MIB);
        assert_eq!(room(&g), room_before(&g));
        // Another program takes 1.9 GiB: over the limit, under the budget.
        g.publish_query(12 * GIB + 700 * MIB, 12 * GIB + 300 * MIB, 0);
        assert_eq!((room_before(&g), room(&g)), (0, 136 * MIB));
        // Then more than the process holds.
        g.publish_query(12 * GIB, 12 * GIB + 300 * MIB, 0);
        assert_eq!(room(&g), 0);
    }

    #[test]
    fn the_room_for_dropped_content_is_a_share_and_half_of_what_is_free() {
        assert_eq!(keep_bound(20 * GIB, 0), KEEP_MOST);
        assert_eq!(keep_bound(3 * GIB, 0), GIB / 2, "a sixth of the limit");
        assert_eq!(keep_bound(12 * GIB, 11 * GIB), GIB / 2, "half of what is free");
        assert_eq!(keep_bound(12 * GIB, 12 * GIB), 0);
        assert_eq!(keep_bound(12 * GIB, 13 * GIB), 0, "past the limit");
        // What is held already does not count against itself.
        let g = Gauge::new();
        g.publish(12 * GIB, 11 * GIB + GIB / 2);
        g.publish_kept(GIB);
        assert_eq!(g.keep_bound(), 3 * GIB / 4);
    }

    #[test]
    fn what_the_title_let_go_of_is_free_to_it_up_to_the_bound() {
        let g = Gauge::new();
        g.publish_query(15 * GIB, 10 * GIB, 10 * GIB);
        g.publish_kept(GIB / 2);
        assert_eq!(g.title_used(), 9 * GIB + GIB / 2);
        assert_eq!(g.used(), 10 * GIB, "the reserve still sees what is held");
        // More than the bound is on its way back and not there yet.
        for kept in [GIB, 2 * GIB, 11 * GIB] {
            g.publish_kept(kept);
            assert_eq!(g.title_used(), 9 * GIB, "kept {kept}");
        }
        g.publish_query(15 * GIB, 0, 0);
        assert_eq!(g.title_used(), 0, "never wraps");
    }

    /// The title fills all it is told of before anything came back, no load
    /// finds a hole, and the shorter textures in flight are held twice.
    #[test]
    fn all_the_room_told_at_once_stays_under_the_os_budget() {
        for os in [7 * GIB, 11 * GIB, 12 * GIB + 700 * MIB, 15 * GIB, 22 * GIB + 512 * MIB] {
            for kept in [0, 100 * MIB, GIB / 2, GIB, 3 * GIB] {
                for spare in [0, 200 * MIB, 500 * MIB, SPARE_MOST, 3 * GIB] {
                    let mut used = kept;
                    while used + SHRINK_IN_FLIGHT <= os {
                        let g = Gauge::new();
                        g.publish_query(os, used, used);
                        g.publish_spare(spare);
                        g.publish_kept(kept);
                        assert!(used + room(&g) + SHRINK_IN_FLIGHT <= os, "os {os} used {used} kept {kept} spare {spare}");
                        used += 100 * MIB;
                    }
                }
            }
        }
    }

    #[test]
    fn a_frame_that_loads_half_the_free_room_stays_inside_the_limit() {
        let budget = engine_budget(15 * GIB);
        let mut used = 0;
        while used <= budget {
            let after = used + keep_bound(budget, used) + (budget - used) / 2;
            assert!(after <= budget, "used {used}");
            used += 100 * MIB;
        }
    }

    #[test]
    fn the_estimate_never_wraps() {
        assert_eq!(estimate_used(GIB, 0, 4 * GIB), 0);
        assert_eq!(estimate_used(u64::MAX - 1, 10, 0), u64::MAX);
    }
}
