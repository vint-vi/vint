//! The heap reserve's policy and the pool operations it drives, on a fake
//! block source: no device.

use std::cell::Cell;

use super::pool::{self, BlockSource, KEEP_EMPTY_DEFAULT, Pool};
use super::reserve::{
    self, HOLD_TICKS, LEAD, POOL_MAX_BYTES, PoolReserve, PoolView, Sample, Step, TICK_MS, allowance, boot_blocks, over_band,
    plan, pool_cap, slack, wake_under,
};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
const G: u64 = 64 * 1024;

struct Fake {
    created: Cell<u32>,
    destroyed: Cell<u32>,
    short: Cell<u32>,
}

impl BlockSource for Fake {
    type Block = u32;
    fn create(&self) -> Result<u32, enginehook_contract::refusal::Refusal> {
        self.created.set(self.created.get() + 1);
        Ok(1000 + self.created.get())
    }
    fn destroyed(&self, _: &u32) {
        self.destroyed.set(self.destroyed.get() + 1);
    }
    fn short(&self) {
        self.short.set(self.short.get() + 1);
    }
}

fn fake() -> Fake {
    Fake { created: Cell::new(0), destroyed: Cell::new(0), short: Cell::new(0) }
}

fn pool() -> crate::locks::NativeMutex<Pool<u32>> {
    crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 4))
}

fn view(block_bytes: u64, consumed: u64, empty: u32, blocks: u32) -> PoolView {
    PoolView { block_bytes, sample: Sample { consumed, empty, blocks } }
}

// ---- sizing ----------------------------------------------------------------

#[test]
fn the_allowance_is_a_share_of_the_budget_and_at_most_half_the_room_left() {
    // 20 GiB budget, 8 GiB used: the 1/16 share is the smaller.
    assert_eq!(allowance(20 * GIB, 8 * GIB), 20 * GIB / 16);
    // Near the budget: half of what is left.
    assert_eq!(allowance(20 * GIB, 19 * GIB), GIB / 2);
    // Spent or unknown budget: nothing beyond the floors.
    assert_eq!(allowance(20 * GIB, 21 * GIB), 0);
    assert_eq!(allowance(0, 0), 0);
}

#[test]
fn a_pool_reserve_is_capped_by_bytes() {
    assert_eq!(pool_cap(64 * MIB), (POOL_MAX_BYTES / (64 * MIB)) as u32);
    assert_eq!(pool_cap(8 * MIB), (POOL_MAX_BYTES / (8 * MIB)) as u32);
    assert_eq!(pool_cap(4 * GIB), 1, "a block past the cap still keeps one");
}

#[test]
fn the_boot_pre_reserve_splits_half_the_allowance_over_the_hot_pools() {
    let a = 20 * GIB / 16;
    // Seven hot pools: medium 64 MiB blocks get one, small 8 MiB a dozen.
    assert_eq!(boot_blocks(a, 7, 64 * MIB), 1);
    assert_eq!(boot_blocks(a, 7, 8 * MIB), (a / 2 / 7 / (8 * MIB)) as u32);
    assert_eq!(boot_blocks(0, 7, 8 * MIB), 0, "no budget yet: no pre-reserve");
    assert_eq!(boot_blocks(64 * GIB, 1, 8 * MIB), pool_cap(8 * MIB), "never past the pool cap");
}

#[test]
fn the_target_follows_peak_demand_times_the_lead() {
    let mut r = PoolReserve::default();
    assert_eq!(r.target(8 * MIB), 0, "an unused pool keeps nothing");
    r.observe(Sample { consumed: 5, empty: 0, blocks: 5 });
    assert_eq!(r.target(8 * MIB), 5 * LEAD);
    // A quiet tick: the peak decays slowly, the target barely moves.
    r.observe(Sample { consumed: 5, empty: 0, blocks: 5 });
    assert_eq!(r.target(8 * MIB), 5 * LEAD);
    // A burst bigger than the cap is held at the cap.
    r.observe(Sample { consumed: 5 + 10_000, empty: 0, blocks: 100 });
    assert_eq!(r.target(8 * MIB), pool_cap(8 * MIB));
}

#[test]
fn demand_decays_to_the_one_spare_floor() {
    let mut r = PoolReserve::default();
    r.observe(Sample { consumed: 8, empty: 0, blocks: 8 });
    let mut ticks = 0;
    while r.target(8 * MIB) > 1 {
        r.observe(Sample { consumed: 8, empty: 0, blocks: 8 });
        ticks += 1;
        assert!(ticks < 10_000, "the peak decays");
    }
    // Several seconds of quiet, not one tick.
    assert!(ticks > 100, "decayed after {ticks} ticks");
    assert_eq!(r.target(8 * MIB), 1, "a used pool keeps its one spare");
}

#[test]
fn a_seed_is_the_first_target_and_decays_like_demand() {
    let r = PoolReserve::seeded(6);
    assert_eq!(r.target(8 * MIB), 6);
    assert_eq!(PoolReserve::seeded(0).target(8 * MIB), 0);
}

// ---- refill, hysteresis, budget -------------------------------------------

#[test]
fn a_pool_under_target_is_filled_within_the_room() {
    let mut r = PoolReserve::seeded(4);
    assert_eq!(r.step(1, 4, 10, false), Step::Fill(3));
    assert_eq!(r.step(1, 4, 2, false), Step::Fill(2), "no more than the budget lets");
    assert_eq!(r.step(1, 4, 0, false), Step::Hold);
    assert_eq!(r.step(4, 4, 10, false), Step::Hold);
}

#[test]
fn surplus_is_given_back_only_after_the_hold_one_block_a_tick() {
    let mut r = PoolReserve::seeded(4);
    let target = 4;
    // Within target plus slack: never trimmed.
    for _ in 0..HOLD_TICKS * 2 {
        assert_eq!(r.step(target + slack(target), target, 0, false), Step::Hold);
    }
    // Past the band: held for HOLD_TICKS, then one block per tick.
    let over = target + slack(target) + 3;
    for _ in 0..HOLD_TICKS - 1 {
        assert_eq!(r.step(over, target, 0, false), Step::Hold);
    }
    assert_eq!(r.step(over, target, 0, false), Step::Trim(1));
    assert_eq!(r.step(over - 1, target, 0, false), Step::Trim(1));
    // A burst that takes the surplus back resets the hold.
    assert_eq!(r.step(target, target, 0, false), Step::Hold);
    assert_eq!(r.step(over, target, 0, false), Step::Hold);
}

/// Runs `state` over a pool holding `empty` blocks nothing is taken from,
/// within the budget, until it holds what it keeps. Answers the empty blocks
/// left and the ticks to the first one given back.
fn settle(state: &mut PoolReserve, consumed: u64, mut empty: u32) -> (u32, u32) {
    let mut first = 0;
    for tick in 1..2_000 {
        state.observe(Sample { consumed, empty, blocks: empty + 1 });
        let target = state.target(64 * MIB);
        match state.step(empty, target, 100, false) {
            Step::Trim(n) => {
                first = if first == 0 { tick } else { first };
                empty -= n;
            }
            Step::Fill(n) => empty += n,
            Step::Hold => {}
        }
    }
    (empty, first)
}

#[test]
fn an_idle_pool_keeps_its_spare_and_no_second_empty_block() {
    let mut pool = PoolReserve::default();
    let (left, first) = settle(&mut pool, 1, 2);
    assert_eq!(left, 1, "one spare for the next request");
    // The slack stays while the demand is recent: more than ten seconds.
    assert!(u64::from(first) * TICK_MS > 10_000, "given back after {first} ticks");
    // Idle, the same two blocks go to one again and the one stays.
    assert_eq!(settle(&mut pool, 1, 2).0, 1);
    assert_eq!(settle(&mut pool, 1, 1), (1, 0), "no block made and given back in turns");
}

#[test]
fn an_idle_setup_pool_keeps_nothing() {
    let mut pool = PoolReserve::for_setup();
    pool.observe(Sample { consumed: 1, empty: 0, blocks: 1 });
    assert_eq!(pool.target(64 * MIB), LEAD, "the setup itself has its reserve");
    assert_eq!(settle(&mut pool, 1, 2).0, 0);
    assert_eq!(settle(&mut pool, 1, 0), (0, 0), "and none is made for it");
    // The end of a reset gives all of it back at once.
    pool.observe(Sample { consumed: 3, empty: 3, blocks: 4 });
    assert_eq!(pool.forget(Sample { consumed: 3, empty: 3, blocks: 4 }), 3);
}

#[test]
fn over_the_budget_band_every_pool_gives_back_to_its_floor() {
    let mut r = PoolReserve::seeded(4);
    assert_eq!(r.step(3, 4, 0, true), Step::Trim(1));
    assert_eq!(r.step(1, 4, 0, true), Step::Hold, "the floor stays");
    let mut unused = PoolReserve::default();
    assert_eq!(unused.step(0, 0, 0, true), Step::Hold);
}

#[test]
fn past_the_band_an_idle_pool_gives_its_last_spare_back() {
    // Nothing was ever taken: the spare serves nobody.
    let mut idle = PoolReserve::default();
    assert_eq!(idle.step(1, 0, 0, true), Step::Trim(1));
    assert_eq!(idle.step(0, 0, 0, true), Step::Hold);
    // The same pool within the budget keeps its floor.
    let mut roomy = PoolReserve::seeded(1);
    assert_eq!(roomy.step(1, 1, 0, false), Step::Hold);
}

#[test]
fn the_budget_band_keeps_fill_and_trim_apart() {
    assert!(!over_band(100, 100));
    assert!(!over_band(125, 100));
    assert!(over_band(126, 100));
    assert!(over_band(1, 0), "no allowance: anything over the floors goes back");
}

#[test]
fn a_plan_shares_the_allowance_in_pool_order() {
    let mut states = [PoolReserve::seeded(4), PoolReserve::seeded(4)];
    let views = [view(64 * MIB, 0, 0, 0), view(64 * MIB, 0, 0, 0)];
    let mut out = Vec::new();
    // Room for five 64 MiB blocks: the first pool takes four, the second one.
    plan(&mut states, &views, 5 * 64 * MIB, &mut out);
    assert_eq!(out, [Step::Fill(4), Step::Fill(1)]);
    // Nothing left of the allowance: no fill.
    plan(&mut states, &[view(64 * MIB, 0, 4, 4), view(64 * MIB, 0, 1, 1)], 5 * 64 * MIB, &mut out);
    assert_eq!(out, [Step::Hold, Step::Hold]);
}

#[test]
fn a_plan_past_the_band_trims_and_never_fills() {
    let mut states = [PoolReserve::seeded(8), PoolReserve::default()];
    let views = [view(8 * MIB, 0, 8, 8), view(8 * MIB, 0, 0, 0)];
    let mut out = Vec::new();
    plan(&mut states, &views, 8 * MIB, &mut out);
    assert_eq!(out, [Step::Trim(1), Step::Hold]);
}

// ---- the pool side ---------------------------------------------------------

#[test]
fn a_reserve_block_serves_the_next_request_without_a_create() {
    let src = fake();
    let p = pool();
    p.lock().unwrap().insert_empty(7).unwrap();
    assert_eq!(p.lock().unwrap().empty_blocks(), 1);
    let (_, block) = pool::alloc(&p, &src, MIB / 4, G).unwrap();
    assert_eq!(block, 7, "the reserve block is used");
    assert_eq!(src.created.get(), 0, "no block made on the requesting thread");
    assert_eq!(p.lock().unwrap().consumed(), 1);
}

#[test]
fn taking_the_last_reserve_block_wakes_the_reserve() {
    let src = fake();
    let p = pool();
    {
        let mut g = p.lock().unwrap();
        g.insert_empty(7).unwrap();
        g.insert_empty(8).unwrap();
        g.set_reserve(2, 4);
    }
    pool::alloc(&p, &src, MIB / 4, G).unwrap();
    assert_eq!(src.short.get(), 1, "under target after taking a reserve block");
    // A miss makes the block here (counted) and wakes the reserve too.
    for _ in 0..7 {
        pool::alloc(&p, &src, MIB / 4, G).unwrap();
    }
    assert_eq!(src.created.get(), 0, "two blocks, eight quarter requests");
    pool::alloc(&p, &src, MIB / 4, G).unwrap();
    assert_eq!(src.created.get(), 1);
    assert!(src.short.get() >= 2);
}

/// A pool the budget keeps under its target: allocations in used blocks do
/// not wake the thread; one that takes a block it still had does.
#[test]
fn a_pool_that_cannot_be_filled_is_asked_for_only_when_it_loses_a_block() {
    assert_eq!(wake_under(4, 1, Step::Hold), 1, "no room");
    assert_eq!(wake_under(4, 1, Step::Fill(2)), 3, "room for some");
    assert_eq!(wake_under(4, 1, Step::Fill(3)), 4);
    assert_eq!(wake_under(4, 3, Step::Trim(1)), 2, "past the budget band");
    assert_eq!(wake_under(4, 9, Step::Hold), 4, "a surplus keeps the target");
    let src = fake();
    let p = pool();
    {
        let mut g = p.lock().unwrap();
        g.insert_empty(7).unwrap();
        g.insert_empty(8).unwrap();
    }
    pool::alloc(&p, &src, MIB / 4, G).unwrap();
    p.lock().unwrap().set_reserve(wake_under(4, 1, Step::Hold), 4);
    for _ in 0..3 {
        pool::alloc(&p, &src, MIB / 4, G).unwrap();
    }
    assert_eq!(src.short.get(), 0, "the first block's three other quarters");
    pool::alloc(&p, &src, MIB / 4, G).unwrap();
    assert_eq!(src.short.get(), 1, "the last empty block was taken");
}

#[test]
fn frees_keep_empty_blocks_up_to_the_keep_limit() {
    let src = fake();
    let p = pool();
    p.lock().unwrap().set_reserve(2, 3);
    let live: Vec<_> = (0..20).map(|_| pool::alloc(&p, &src, MIB / 4, G).unwrap()).collect();
    assert_eq!(src.created.get(), 5);
    for (a, _) in &live {
        pool::free(&p, &src, a).unwrap();
    }
    assert_eq!(p.lock().unwrap().empty_blocks(), 3, "the keep limit stays for the thread to trim");
    assert_eq!(src.destroyed.get(), 2);
}

#[test]
fn the_keep_limit_never_falls_under_the_default_spare_or_the_target() {
    let mut p = Pool::<u32>::new(MIB, G, MIB / 4);
    p.set_reserve(0, 0);
    let src = fake();
    let m = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, p);
    let (a, _) = pool::alloc(&m, &src, MIB / 4, G).unwrap();
    pool::free(&m, &src, &a).unwrap();
    assert_eq!(m.lock().unwrap().empty_blocks(), KEEP_EMPTY_DEFAULT);
}

#[test]
fn a_trim_takes_only_empty_blocks() {
    let src = fake();
    let p = pool();
    p.lock().unwrap().set_reserve(0, 8);
    let (used, used_block) = pool::alloc(&p, &src, MIB / 4, G).unwrap();
    p.lock().unwrap().insert_empty(50).unwrap();
    p.lock().unwrap().insert_empty(51).unwrap();
    let mut g = p.lock().unwrap();
    let mut taken = vec![g.take_empty().unwrap(), g.take_empty().unwrap()];
    taken.sort_unstable();
    assert_eq!(taken, [50, 51]);
    assert_eq!(g.take_empty(), None, "the used block stays");
    assert_eq!(g.blocks(), 1);
    drop(g);
    // The used block still frees cleanly; its slot was not reused.
    pool::free(&p, &src, &used).unwrap();
    assert_eq!(used_block, 1001);
}

#[test]
fn a_taken_slot_is_reused_by_a_later_block_with_a_new_generation() {
    let src = fake();
    let p = pool();
    p.lock().unwrap().insert_empty(9).unwrap();
    assert_eq!(p.lock().unwrap().take_empty(), Some(9));
    let (a, block) = pool::alloc(&p, &src, MIB / 4, G).unwrap();
    assert_eq!(block, 1001, "the empty pool made a block");
    assert_eq!(a.block, 0, "in the vacated slot");
    assert_eq!(a.block_epoch, 2, "with the next generation");
    let _ = reserve::TICK_MS;
}

#[test]
fn the_reserve_thread_names_each_pool_by_its_index() {
    use super::heaps::{HeapCategory, SizeClass, pool_index, pool_key};
    use crate::heap::HeapKind;
    let mut seen = std::collections::HashSet::new();
    for class in [HeapKind::Default, HeapKind::Upload, HeapKind::GpuUpload, HeapKind::Readback] {
        for category in [
            HeapCategory::Buffers,
            HeapCategory::Textures,
            HeapCategory::Written,
            HeapCategory::RtDs,
            HeapCategory::Msaa,
            HeapCategory::Accel,
            HeapCategory::Build,
        ] {
            for size in [SizeClass::Small, SizeClass::Medium] {
                let i = pool_index(class, category, size);
                assert_eq!(pool_key(i), (class, category, size));
                assert!(seen.insert(i));
            }
        }
    }
    assert_eq!(seen.len(), 56);
}

#[test]
fn a_reset_that_is_over_leaves_no_reserve_but_the_floor() {
    let mut state = PoolReserve::default();
    state.observe(Sample { consumed: 40, empty: 0, blocks: 40 });
    assert!(state.target(64 * MIB) > 1, "the burst asks for a reserve");
    let now = Sample { consumed: 52, empty: 9, blocks: 30 };
    assert_eq!(state.forget(now), 8, "all but the spare go back at once");
    state.observe(Sample { empty: 1, ..now });
    assert_eq!(state.target(64 * MIB), 1, "what the reset took is no demand");
    assert_eq!(PoolReserve::default().forget(Sample::default()), 0);
}
